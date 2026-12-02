//! Internal API router (ADR 0003, P5) on the API's internal port. The gateway's catch-all and both BFFs send API
//! traffic here; it resolves the path against the embedded contract and forwards to the domain service that owns it
//! (`contracts/openapi/services/index.json`). Unknown paths answer 404 and undeclared methods 405, exactly as the
//! services' routers do. Requests are never retried (a non-idempotent command must not run twice); a per-service
//! circuit breaker opens only on transport failures, so a service's deliberate 503 passes through unchanged.
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderName, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use bank_platform::{
    contract::{Contract, Match},
    init_tracing,
    service::Service,
    shutdown_signal,
};
use bank_service_kit::resilience::{CircuitBreaker, ResilienceError};
use std::{collections::HashMap, sync::Arc, time::Duration};
use uuid::Uuid;

const MAX_BODY: usize = 1024 * 1024;

struct Upstream {
    url: String,
    breaker: CircuitBreaker,
}

struct ApiRouter {
    contract: Contract,
    upstreams: HashMap<Service, Upstream>,
    client: reqwest::Client,
}

/// `BANK_SERVICE_<NAME>_URL`, default the service's catalogue port on loopback.
fn upstream_url(service: Service) -> String {
    std::env::var(format!(
        "BANK_SERVICE_{}_URL",
        service.name().to_ascii_uppercase()
    ))
    .unwrap_or_else(|_| format!("http://127.0.0.1:{}", service.api_port()))
    .trim_end_matches('/')
    .to_owned()
}

fn hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "host"
            | "content-length"
            | "connection"
            | "keep-alive"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "proxy-authorization"
            | "proxy-authenticate"
    )
}

/// The same safe error envelope as bank-api's ingress boundary.
fn error(status: StatusCode) -> Response {
    let (code, message) = match status {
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

async fn forward(State(router): State<Arc<ApiRouter>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let service = match router.contract.resolve(parts.uri.path(), &parts.method) {
        Match::Unknown => return error(StatusCode::NOT_FOUND),
        Match::MethodNotAllowed => return error(StatusCode::METHOD_NOT_ALLOWED),
        Match::Allowed(service) => service,
    };
    let Some(upstream) = router.upstreams.get(&service) else {
        return error(StatusCode::SERVICE_UNAVAILABLE);
    };
    let Ok(body) = to_bytes(body, MAX_BODY).await else {
        return error(StatusCode::PAYLOAD_TOO_LARGE);
    };
    let target = format!(
        "{}{}",
        upstream.url,
        parts
            .uri
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or("/")
    );
    let mut outbound = router.client.request(parts.method.clone(), target);
    for (name, value) in &parts.headers {
        if !hop_by_hop(name) {
            outbound = outbound.header(name, value);
        }
    }
    let result = upstream
        .breaker
        .call(async {
            let response = outbound.body(body).send().await?;
            let status = response.status();
            let headers = response.headers().clone();
            let bytes = response.bytes().await?;
            Ok::<_, reqwest::Error>((status, headers, bytes))
        })
        .await;
    let (status, headers, bytes) = match result {
        Ok(parts) => parts,
        Err(ResilienceError::Failed(e)) if e.is_timeout() => {
            return error(StatusCode::GATEWAY_TIMEOUT);
        }
        Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE),
    };
    let mut builder = Response::builder().status(status);
    for (name, value) in headers.iter() {
        if !hop_by_hop(name) {
            builder = builder.header(name, value);
        }
    }
    builder
        .header("x-served-by", service.deployable())
        .body(Body::from(bytes))
        .unwrap_or_else(|_| error(StatusCode::SERVICE_UNAVAILABLE))
}

async fn ready(State(router): State<Arc<ApiRouter>>) -> Response {
    let mut dependencies = serde_json::Map::new();
    for service in Service::DOMAIN {
        let up = match router.upstreams.get(&service) {
            Some(upstream) => router
                .client
                .get(format!("{}/health/live", upstream.url))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success()),
            None => false,
        };
        dependencies.insert(service.name().into(), up.into());
    }
    let healthy = dependencies.values().all(|v| v.as_bool() == Some(true));
    (
        if healthy { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE },
        Json(serde_json::json!({"status": if healthy {"ready"} else {"degraded"}, "dependencies": dependencies})),
    )
        .into_response()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    let config = bank_platform::config::Config::load(4190)?;
    let upstreams = Service::DOMAIN
        .into_iter()
        .map(|service| {
            (
                service,
                Upstream {
                    url: upstream_url(service),
                    // Transport failures only (connection refused, timeouts); HTTP answers never trip it.
                    breaker: CircuitBreaker::new(5, Duration::from_secs(10)),
                },
            )
        })
        .collect();
    let router = Arc::new(ApiRouter {
        contract: Contract::load()?,
        upstreams,
        client: reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
    });
    let app = Router::new()
        .route(
            "/router/health/live",
            get(|| async { Json(serde_json::json!({"status":"alive"})) }),
        )
        .route("/router/health/ready", get(ready))
        .fallback(forward)
        .with_state(router);
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    tracing::info!(address=%config.bind, "starting internal API router");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstreams_default_to_catalogue_ports() {
        assert_eq!(upstream_url(Service::Ledger), "http://127.0.0.1:4203");
        assert!(hop_by_hop(&HeaderName::from_static("host")));
        assert!(!hop_by_hop(&HeaderName::from_static("authorization")));
        assert!(!hop_by_hop(&HeaderName::from_static("cookie")));
    }
}
