//! The safe API error envelope (`{"error":{"code","message"},"requestId"}`), shared by bank-api's ingress boundary,
//! the BFFs and the API router so all three answer identically.
//!
//! `code` is the stable machine identifier clients act on. `message` is human text in the caller's language (P6): the
//! saved choice (`pb_locale` cookie), then `Accept-Language`, then pt-BR. Handlers build envelopes with [`error`]
//! without knowing the request; the [`localize`] middleware rewrites the message for the caller and sets
//! `Content-Language`. Nothing else in the response changes.
use crate::{Locale, problem::message};
use axum::{
    Json,
    extract::Request,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

/// Marks a response as an envelope so [`localize`] can re-render it.
#[derive(Debug, Clone)]
struct Envelope {
    code: &'static str,
    request_id: String,
}

/// The stable error code for a status.
pub fn code(status: StatusCode) -> &'static str {
    match status {
        StatusCode::BAD_REQUEST => "INVALID_REQUEST",
        StatusCode::UNAUTHORIZED => "UNAUTHENTICATED",
        StatusCode::FORBIDDEN => "FORBIDDEN",
        StatusCode::NOT_FOUND => "NOT_FOUND",
        StatusCode::METHOD_NOT_ALLOWED => "METHOD_NOT_ALLOWED",
        StatusCode::CONFLICT => "CONFLICT",
        StatusCode::PAYLOAD_TOO_LARGE => "PAYLOAD_TOO_LARGE",
        StatusCode::UNPROCESSABLE_ENTITY => "INVALID_FIELDS",
        StatusCode::TOO_MANY_REQUESTS => "RATE_LIMITED",
        StatusCode::GONE => "VERSION_SUNSET",
        StatusCode::GATEWAY_TIMEOUT => "TIMEOUT",
        _ => "UNAVAILABLE",
    }
}

fn render(status: StatusCode, envelope: Envelope, locale: Locale) -> Response {
    let text = message(locale, &format!("error.{}", envelope.code));
    let body = serde_json::json!({
        "error": {"code": envelope.code, "message": text},
        "requestId": envelope.request_id,
    });
    let mut response = (status, Json(body)).into_response();
    response.headers_mut().insert(
        header::CONTENT_LANGUAGE,
        HeaderValue::from_static(locale.tag()),
    );
    response.extensions_mut().insert(envelope);
    response
}

/// An error envelope in the default language; [`localize`] re-renders it for the caller.
pub fn error(status: StatusCode, request_id: impl std::fmt::Display) -> Response {
    error_in(status, request_id, Locale::default())
}

/// An error envelope in a known language.
pub fn error_in(
    status: StatusCode,
    request_id: impl std::fmt::Display,
    locale: Locale,
) -> Response {
    let envelope = Envelope {
        code: code(status),
        request_id: request_id.to_string(),
    };
    let mut response = render(status, envelope, locale);
    if status == StatusCode::TOO_MANY_REQUESTS {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
    }
    response
}

/// The caller's language: the saved `pb_locale` cookie, then `Accept-Language`, then pt-BR.
pub fn request_locale(headers: &HeaderMap) -> Locale {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|cookies| cookies.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(name, _)| *name == "pb_locale")
        .and_then(|(_, value)| Locale::ALL.into_iter().find(|l| l.tag() == value))
        .unwrap_or_else(|| Locale::from_headers(headers))
}

/// Middleware: re-renders error envelopes in the caller's language, keeping status and every other header.
pub async fn localize(request: Request, next: Next) -> Response {
    let locale = request_locale(request.headers());
    let response = next.run(request).await;
    let Some(envelope) = response.extensions().get::<Envelope>().cloned() else {
        return response;
    };
    let (parts, _) = response.into_parts();
    let mut localized = render(parts.status, envelope, locale);
    for (name, value) in &parts.headers {
        if name != header::CONTENT_LENGTH
            && name != header::CONTENT_LANGUAGE
            && name != header::CONTENT_TYPE
        {
            localized.headers_mut().insert(name.clone(), value.clone());
        }
    }
    localized
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, body::to_bytes, routing::get};
    use tower::ServiceExt;

    async fn body(response: Response) -> serde_json::Value {
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap()
    }

    #[tokio::test]
    async fn envelopes_follow_the_caller_language_and_keep_the_code() {
        let app = Router::new()
            .route(
                "/",
                get(|| async {
                    let mut response = error(StatusCode::TOO_MANY_REQUESTS, "r-1");
                    response
                        .headers_mut()
                        .insert("x-kept", HeaderValue::from_static("yes"));
                    response
                }),
            )
            .layer(axum::middleware::from_fn(localize));
        for (accept, cookie, tag, text) in [
            (
                None,
                None,
                "pt-BR",
                "O limite de solicitações foi atingido.",
            ),
            (
                Some("en-US,en;q=0.9"),
                None,
                "en",
                "The request limit has been reached.",
            ),
            (
                Some("es-MX"),
                None,
                "es-MX",
                "Se alcanzó el límite de solicitudes.",
            ),
            (
                Some("en"),
                Some("theme=x; pb_locale=es-MX"),
                "es-MX",
                "Se alcanzó el límite de solicitudes.",
            ),
        ] {
            let mut request = Request::builder().uri("/");
            if let Some(accept) = accept {
                request = request.header(header::ACCEPT_LANGUAGE, accept);
            }
            if let Some(cookie) = cookie {
                request = request.header(header::COOKIE, cookie);
            }
            let response = app
                .clone()
                .oneshot(request.body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(response.headers()[header::CONTENT_LANGUAGE], tag);
            assert_eq!(response.headers()[header::RETRY_AFTER], "60");
            assert_eq!(response.headers()["x-kept"], "yes");
            let json = body(response).await;
            assert_eq!(json["error"]["code"], "RATE_LIMITED");
            assert_eq!(json["error"]["message"], text);
            assert_eq!(json["requestId"], "r-1");
        }
    }

    #[test]
    fn every_code_has_a_message_in_every_locale() {
        for status in [400, 401, 403, 404, 405, 409, 413, 422, 429, 410, 504, 503] {
            let code = code(StatusCode::from_u16(status).unwrap());
            for locale in Locale::ALL {
                let key = format!("error.{code}");
                assert_ne!(message(locale, &key), key, "{} lacks {key}", locale.tag());
            }
        }
    }
}
