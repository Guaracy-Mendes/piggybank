//! Backend-for-frontend (ADR 0003, P4) for one browser channel, selected by `BANK_BFF_TRUST` (`customer` or
//! `workforce`). The BFF owns the channel's sign-in endpoints (`/auth/<trust>/...`, served by the identity crate) and
//! the server-side session: the HttpOnly session cookie, CSRF and origin checks, and the sealed issuer tokens. API
//! requests (`/api/v1/...` for customers, `/api/v1/staff/...` for the workforce) are forwarded to bank-api with the
//! session's current access token as a bearer token, refreshed when it expires. Cookies, CSRF tokens and origins never
//! reach the API, and tokens never reach the browser. A request that already carries a bearer token (the native app)
//! is verified and forwarded unchanged.
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use bank_identity::{IdentityService, Trust};
use bank_platform::{init_tracing, shutdown_signal};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

/// Request bodies above this are refused here; bank-api applies its own, smaller limits.
const MAX_BODY: usize = 1024 * 1024;

/// API first (ADR 0003): the implemented OpenAPI contract, embedded at build time, decides which paths and methods
/// exist before any session work, so an unknown route is 404 and an undeclared method is 405, exactly as bank-api's
/// router answers them.
const CONTRACT: &str = include_str!("../../../contracts/openapi/implemented.json");

struct Contract {
    routes: Vec<(Vec<String>, Vec<Method>)>,
}

impl Contract {
    fn load() -> anyhow::Result<Self> {
        let spec: serde_json::Value = serde_json::from_str(CONTRACT)?;
        let paths = spec["paths"]
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("contract has no paths"))?;
        let routes = paths
            .iter()
            .map(|(template, operations)| {
                let segments = template
                    .trim_matches('/')
                    .split('/')
                    .map(str::to_owned)
                    .collect();
                let methods = operations
                    .as_object()
                    .map(|o| {
                        o.keys()
                            .filter_map(|m| m.to_ascii_uppercase().parse().ok())
                            .collect()
                    })
                    .unwrap_or_default();
                (segments, methods)
            })
            .collect();
        Ok(Contract { routes })
    }

    /// None: no such route. Some(false): the route exists but not with this method.
    fn allows(&self, path: &str, method: &Method) -> Option<bool> {
        // Exact like axum: only the leading slash is ignored, so a trailing slash is a different (unknown) path.
        let parts: Vec<&str> = path.strip_prefix('/').unwrap_or(path).split('/').collect();
        let mut found = None;
        for (template, methods) in &self.routes {
            let matches = template.len() == parts.len()
                && template.iter().zip(&parts).all(|(t, p)| {
                    (t.starts_with('{') && t.ends_with('}') && !p.is_empty()) || t == p
                });
            if matches {
                let allowed = methods.contains(method)
                    || (method == Method::HEAD && methods.contains(&Method::GET));
                if allowed {
                    return Some(true);
                }
                found = Some(false);
            }
        }
        found
    }
}

struct Bff {
    contract: Contract,
    identity: IdentityService,
    controls: bank_controls::entitlements::Entitlements,
    trust: Trust,
    upstream: String,
    renderer: String,
    client: reqwest::Client,
}

fn trust_from_env() -> anyhow::Result<Trust> {
    match std::env::var("BANK_BFF_TRUST").as_deref() {
        Ok("customer") => Ok(Trust::Customer),
        Ok("workforce") => Ok(Trust::Workforce),
        _ => anyhow::bail!("BANK_BFF_TRUST must be customer or workforce"),
    }
}

/// The API paths this channel may reach.
fn owns(trust: Trust, path: &str) -> bool {
    let staff = path == "/api/v1/staff" || path.starts_with("/api/v1/staff/");
    match trust {
        // Provider callbacks are signed and customer-issued scoped read tokens are not issuer tokens: both go straight
        // to bank-api through the gateway, never through a browser session.
        Trust::Customer => {
            path.starts_with("/api/v1/")
                && !staff
                && !path.starts_with("/api/v1/providers/")
                && !path.starts_with("/api/v1/consumer/integrations/")
        }
        Trust::Workforce => staff,
        _ => false,
    }
}

/// Headers the browser sends that must not reach the API (session and anti-forgery material, hop-by-hop headers).
fn forwardable(name: &HeaderName) -> bool {
    !matches!(
        name.as_str(),
        "cookie"
            | "authorization"
            | "origin"
            | "referer"
            | "x-csrf-token"
            | "host"
            | "content-length"
            | "connection"
            | "keep-alive"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "proxy-authorization"
            | "proxy-authenticate"
            | "x-forwarded-for"
    )
}

/// The same safe error envelope as bank-api's ingress boundary.
fn error(status: StatusCode) -> Response {
    let (code, message) = match status {
        StatusCode::UNAUTHORIZED => ("UNAUTHENTICATED", "Authentication is required."),
        StatusCode::FORBIDDEN => ("FORBIDDEN", "This action is not permitted."),
        StatusCode::NOT_FOUND => ("NOT_FOUND", "The requested resource is unavailable."),
        StatusCode::METHOD_NOT_ALLOWED => ("METHOD_NOT_ALLOWED", "The method is not supported."),
        StatusCode::PAYLOAD_TOO_LARGE => {
            ("PAYLOAD_TOO_LARGE", "The request exceeds the size limit.")
        }
        StatusCode::GATEWAY_TIMEOUT => (
            "TIMEOUT",
            "The request outcome is not available. Check the existing operation before retrying.",
        ),
        _ => ("UNAVAILABLE", "The service is temporarily unavailable."),
    };
    (
        status,
        Json(
            serde_json::json!({"error":{"code":code,"message":message},"requestId":Uuid::new_v4()}),
        ),
    )
        .into_response()
}

async fn forward(State(bff): State<Arc<Bff>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path().to_owned();
    if !owns(bff.trust, &path) {
        return error(StatusCode::NOT_FOUND);
    }
    match bff.contract.allows(&path, &parts.method) {
        None => return error(StatusCode::NOT_FOUND),
        Some(false) => return error(StatusCode::METHOD_NOT_ALLOWED),
        Some(true) => {}
    }
    let mutating = !matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS);
    let (_, token) = match bff
        .identity
        .session_bearer(&parts.headers, bff.trust, mutating)
        .await
    {
        Ok(resolved) => resolved,
        Err(status) => return error(status),
    };
    let Ok(body) = to_bytes(body, MAX_BODY).await else {
        return error(StatusCode::PAYLOAD_TOO_LARGE);
    };
    let target = format!(
        "{}{}",
        bff.upstream,
        parts
            .uri
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or(&path)
    );
    let mut upstream = bff.client.request(parts.method.clone(), target);
    for (name, value) in &parts.headers {
        if forwardable(name) {
            upstream = upstream.header(name, value);
        }
    }
    let result = upstream
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(body)
        .send()
        .await;
    let response = match result {
        Ok(response) => response,
        Err(e) if e.is_timeout() => return error(StatusCode::GATEWAY_TIMEOUT),
        Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE),
    };
    let status = response.status();
    let headers = response.headers().clone();
    let Ok(bytes) = response.bytes().await else {
        return error(StatusCode::SERVICE_UNAVAILABLE);
    };
    let mut builder = Response::builder().status(status);
    for (name, value) in headers.iter() {
        // The API never sets browser cookies; only this BFF's sign-in endpoints do.
        if forwardable(name) && name != header::SET_COOKIE {
            builder = builder.header(name, value);
        }
    }
    builder
        .body(Body::from(bytes))
        .unwrap_or_else(|_| error(StatusCode::SERVICE_UNAVAILABLE))
}

/// Serves only this channel's sign-in endpoints; the other channel's `/auth/...` paths are not found here.
async fn own_channel(State(bff): State<Arc<Bff>>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let own = format!("/auth/{}/", bff.trust.name());
    if path.starts_with("/auth/") && !path.starts_with(&own) {
        return error(StatusCode::NOT_FOUND);
    }
    next.run(request).await
}

/// Browser action-bound reauthentication (FR-IAM-02): starts the session-bound step-up for a pending challenge owned
/// by the signed-in person. The issuer returns to this BFF's callback, which records the proof the API checks.
async fn step_up(
    State(bff): State<Arc<Bff>>,
    axum::extract::Path(challenge): axum::extract::Path<Uuid>,
    headers: axum::http::HeaderMap,
) -> Response {
    let identity = match bff.identity.authenticate(&headers, bff.trust, false).await {
        Ok(identity) => identity,
        Err(status) => return error(status),
    };
    let Ok(pending) = bff
        .controls
        .pending_challenge(&identity.actor, challenge)
        .await
    else {
        return error(StatusCode::NOT_FOUND);
    };
    bff.identity
        .begin_step_up(
            bff.trust,
            &identity.actor,
            pending.id,
            &pending.nonce,
            &pending.intent_digest,
        )
        .await
        .unwrap_or_else(error)
}

/// The portal's first HTML document, server-rendered (P4). The BFF resolves the session from the cookie (a missing or
/// expired one renders the signed-out page) and sends the renderer only the identity and locale, never tokens or
/// cookies. Any failure answers 503 so the portal can fall back to the client-rendered app.
async fn document(State(bff): State<Arc<Bff>>, headers: axum::http::HeaderMap) -> Response {
    let identity = match bff.identity.authenticate(&headers, bff.trust, false).await {
        Ok(identity) => Some(identity),
        Err(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => None,
        Err(status) => return error(status),
    };
    let locale = bank_service_kit::Locale::from_headers(&headers);
    let rendered = bff
        .client
        .post(format!("{}/render", bff.renderer))
        .json(&serde_json::json!({"session": {"identity": identity}, "locale": locale.tag()}))
        .send()
        .await;
    let Ok(rendered) = rendered else {
        return error(StatusCode::SERVICE_UNAVAILABLE);
    };
    if !rendered.status().is_success() {
        return error(StatusCode::SERVICE_UNAVAILABLE);
    }
    let Ok(html) = rendered.text().await else {
        return error(StatusCode::SERVICE_UNAVAILABLE);
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_LANGUAGE, locale.tag())
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "same-origin")
        .body(Body::from(html))
        .unwrap_or_else(|_| error(StatusCode::SERVICE_UNAVAILABLE))
}

async fn ready(State(bff): State<Arc<Bff>>) -> Response {
    let upstream = bff
        .client
        .get(format!("{}/health/live", bff.upstream))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success());
    let status = if upstream {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        Json(serde_json::json!({"status": if upstream {"ready"} else {"degraded"}, "dependencies": {"api": upstream}})),
    )
        .into_response()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    let trust = trust_from_env()?;
    let default_port = if trust == Trust::Customer { 4191 } else { 4192 };
    let config = bank_platform::config::Config::load(default_port)?;
    let bff = Arc::new(Bff {
        contract: Contract::load()?,
        identity: IdentityService::new().await?,
        controls: bank_controls::entitlements::Entitlements::new(
            bank_platform::database::Module::Controls.connect().await?,
        ),
        trust,
        upstream: std::env::var("BANK_API_UPSTREAM")
            .unwrap_or_else(|_| "http://127.0.0.1:4190".into())
            .trim_end_matches('/')
            .to_owned(),
        renderer: std::env::var("BANK_SSR_RENDERER")
            .unwrap_or_else(|_| {
                format!(
                    "http://127.0.0.1:{}",
                    if trust == Trust::Customer { 4310 } else { 4311 }
                )
            })
            .trim_end_matches('/')
            .to_owned(),
        client: reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
    });
    let operational = Router::new()
        .route(
            "/bff/health/live",
            get(|| async { Json(serde_json::json!({"status":"alive"})) }),
        )
        .route("/bff/health/ready", get(ready))
        .route(&format!("/ssr/{}", trust.name()), get(document))
        .route(
            &format!("/auth/{}/step-up/{{challenge}}", trust.name()),
            get(step_up),
        )
        .with_state(bff.clone());
    let proxy = Router::new().fallback(forward).with_state(bff.clone());
    let channel = HeaderValue::from_static(trust.name());
    let app = bank_identity::router(bff.identity.clone())
        .layer(middleware::from_fn_with_state(bff.clone(), own_channel))
        .merge(operational)
        .fallback_service(proxy)
        // Diagnostic marker: every response says which channel's BFF served it.
        .layer(middleware::map_response(move |mut response: Response| {
            let channel = channel.clone();
            async move {
                response.headers_mut().insert("x-bff", channel);
                response
            }
        }));
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    tracing::info!(address=%config.bind, channel=trust.name(), "starting backend-for-frontend");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_channel_reaches_only_its_own_api_paths() {
        assert!(owns(Trust::Customer, "/api/v1/consumer"));
        assert!(owns(Trust::Customer, "/api/v1/accounts/abc/balance"));
        assert!(!owns(Trust::Customer, "/api/v1/staff/cases"));
        assert!(!owns(Trust::Customer, "/api/v1/staff"));
        assert!(!owns(Trust::Customer, "/api/v1/providers/rail/callback"));
        assert!(!owns(
            Trust::Customer,
            "/api/v1/consumer/integrations/accounts:read"
        ));
        assert!(!owns(Trust::Customer, "/partner/v1/accounts"));
        assert!(owns(Trust::Workforce, "/api/v1/staff/cases"));
        assert!(!owns(Trust::Workforce, "/api/v1/consumer"));
        assert!(!owns(Trust::Workforce, "/api/v1/staffing"));
    }

    #[test]
    fn session_and_forgery_material_is_not_forwarded() {
        for name in [
            "cookie",
            "authorization",
            "origin",
            "x-csrf-token",
            "host",
            "x-forwarded-for",
        ] {
            assert!(!forwardable(&HeaderName::from_static(name)), "{name}");
        }
        for name in [
            "content-type",
            "accept-language",
            "idempotency-key",
            "x-request-id",
        ] {
            assert!(forwardable(&HeaderName::from_static(name)), "{name}");
        }
    }

    #[test]
    fn the_embedded_contract_decides_routes_and_methods() {
        let contract = Contract::load().unwrap();
        assert_eq!(
            contract.allows("/api/v1/consumer", &Method::GET),
            Some(true)
        );
        assert_eq!(
            contract.allows("/api/v1/consumer", &Method::HEAD),
            Some(true)
        );
        assert_eq!(
            contract.allows("/api/v1/consumer", &Method::DELETE),
            Some(false)
        );
        assert_eq!(
            contract.allows("/api/v1/consumer/authorizations/0b7c", &Method::GET),
            Some(true),
            "path parameters match one segment"
        );
        assert_eq!(
            contract.allows("/api/v1/consumer/authorizations/", &Method::GET),
            None
        );
        assert_eq!(contract.allows("/api/v1/no-such-thing", &Method::GET), None);
    }

    #[test]
    fn errors_use_the_api_envelope() {
        let response = error(StatusCode::UNAUTHORIZED);
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(error(StatusCode::IM_A_TEAPOT).status() == StatusCode::IM_A_TEAPOT);
    }
}
