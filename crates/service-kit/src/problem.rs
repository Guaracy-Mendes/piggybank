//! RFC 9457 problem responses with localized titles.
//!
//! Titles come from embedded JSON catalogues (`locales/<tag>.json`), the same flat key format the front ends use with
//! i18next. A key missing from a locale falls back to pt-BR, then to the key itself, so a response always has a title.
//! `detail` is never translated here: it is either a catalogue key resolved by the caller or omitted.
use crate::locale::Locale;
use axum::{
    Json,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use serde_json::{Map, Value};
use std::{collections::HashMap, sync::OnceLock};

const CATALOGUES: [(Locale, &str); 3] = [
    (Locale::PtBr, include_str!("../locales/pt-BR.json")),
    (Locale::En, include_str!("../locales/en.json")),
    (Locale::EsMx, include_str!("../locales/es-MX.json")),
];

fn catalogues() -> &'static HashMap<Locale, Map<String, Value>> {
    static LOADED: OnceLock<HashMap<Locale, Map<String, Value>>> = OnceLock::new();
    LOADED.get_or_init(|| {
        CATALOGUES
            .iter()
            .map(|(locale, raw)| {
                let parsed: Map<String, Value> =
                    serde_json::from_str(raw).expect("embedded catalogue is valid JSON");
                (*locale, parsed)
            })
            .collect()
    })
}

/// Looks up a message for a locale, falling back to pt-BR and then to the key.
pub fn message(locale: Locale, key: &str) -> String {
    let catalogues = catalogues();
    [locale, Locale::PtBr]
        .iter()
        .find_map(|l| catalogues.get(l)?.get(key)?.as_str().map(str::to_owned))
        .unwrap_or_else(|| key.to_owned())
}

/// A catalogue message with `{name}` placeholders filled in (the same format as the front-end catalogues).
pub fn text(locale: Locale, key: &str, vars: &[(&str, &str)]) -> String {
    vars.iter()
        .fold(message(locale, key), |out, (name, value)| {
            out.replace(&format!("{{{name}}}"), value)
        })
}

/// Keys every catalogue must define (checked by tests, so a locale cannot silently fall behind).
pub fn keys(locale: Locale) -> Vec<String> {
    let mut keys: Vec<_> = catalogues()
        .get(&locale)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    keys.sort();
    keys
}

#[derive(Debug, Clone, Serialize)]
pub struct Problem {
    /// Stable machine identifier, e.g. `urn:piggybank:problem:not-found`.
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(skip)]
    locale: Locale,
}

impl Problem {
    /// `code` is the catalogue key suffix after `problem.` and the URN suffix, e.g. `not-found`.
    pub fn new(locale: Locale, status: StatusCode, code: &str) -> Self {
        Problem {
            kind: format!("urn:piggybank:problem:{code}"),
            title: message(locale, &format!("problem.{code}")),
            status: status.as_u16(),
            detail: None,
            instance: None,
            locale,
        }
    }
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
    pub fn instance(mut self, instance: impl Into<String>) -> Self {
        self.instance = Some(instance.into());
        self
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let language = self.locale.tag();
        let mut response = (status, Json(self)).into_response();
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        headers.insert(header::CONTENT_LANGUAGE, HeaderValue::from_static(language));
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_locale_defines_the_same_keys() {
        let reference = keys(Locale::PtBr);
        assert!(!reference.is_empty());
        for locale in Locale::ALL {
            assert_eq!(
                keys(locale),
                reference,
                "{} catalogue keys differ",
                locale.tag()
            );
        }
    }

    #[test]
    fn titles_are_localized_with_fallbacks() {
        assert_eq!(
            Problem::new(Locale::PtBr, StatusCode::NOT_FOUND, "not-found").title,
            "Recurso não encontrado"
        );
        assert_eq!(
            Problem::new(Locale::En, StatusCode::NOT_FOUND, "not-found").title,
            "Resource not found"
        );
        assert_eq!(
            Problem::new(Locale::EsMx, StatusCode::NOT_FOUND, "not-found").title,
            "Recurso no encontrado"
        );
        assert_eq!(
            message(Locale::En, "problem.unknown-key"),
            "problem.unknown-key"
        );
    }

    #[tokio::test]
    async fn responds_as_problem_json_with_content_language() {
        let response = Problem::new(Locale::EsMx, StatusCode::CONFLICT, "conflict")
            .detail("idempotency-key-reused")
            .into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/problem+json"
        );
        assert_eq!(response.headers()[header::CONTENT_LANGUAGE], "es-MX");
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let json: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["type"], "urn:piggybank:problem:conflict");
        assert_eq!(json["status"], 409);
        assert_eq!(json["detail"], "idempotency-key-reused");
        assert!(json.get("instance").is_none());
    }
}
