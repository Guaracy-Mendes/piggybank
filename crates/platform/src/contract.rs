//! API first (ADR 0003): the implemented OpenAPI contract and its per-service partition, embedded at build time.
//! The BFFs and api-router decide which paths and methods exist, and which domain service owns a path, from these
//! files alone, so they answer exactly like bank-api's router (404 unknown path, 405 undeclared method).
use crate::service::Service;
use anyhow::{Context, Result};
use axum::http::Method;

const IMPLEMENTED: &str = include_str!("../../../contracts/openapi/implemented.json");
const INDEX: &str = include_str!("../../../contracts/openapi/services/index.json");

struct Route {
    segments: Vec<String>,
    methods: Vec<Method>,
    service: Service,
}

pub struct Contract {
    routes: Vec<Route>,
}

/// The outcome of matching one request against the contract.
#[derive(Debug, PartialEq, Eq)]
pub enum Match {
    Unknown,
    MethodNotAllowed,
    Allowed(Service),
}

impl Contract {
    pub fn load() -> Result<Self> {
        let spec: serde_json::Value = serde_json::from_str(IMPLEMENTED)?;
        let index: serde_json::Value = serde_json::from_str(INDEX)?;
        let paths = spec["paths"].as_object().context("contract has no paths")?;
        let mut routes = Vec::with_capacity(paths.len());
        for (template, operations) in paths {
            let service = index["paths"][template]
                .as_str()
                .with_context(|| format!("{template} has no owning service"))
                .and_then(Service::parse)?;
            let methods = operations
                .as_object()
                .map(|o| {
                    o.keys()
                        .filter_map(|m| m.to_ascii_uppercase().parse().ok())
                        .collect()
                })
                .unwrap_or_default();
            routes.push(Route {
                segments: template
                    .trim_start_matches('/')
                    .split('/')
                    .map(str::to_owned)
                    .collect(),
                methods,
                service,
            });
        }
        Ok(Contract { routes })
    }

    /// Matches like axum: segments compare exactly, `{name}` matches one non-empty segment, a trailing slash is a
    /// different path, and HEAD is allowed wherever GET is.
    pub fn resolve(&self, path: &str, method: &Method) -> Match {
        let parts: Vec<&str> = path.strip_prefix('/').unwrap_or(path).split('/').collect();
        let mut found = Match::Unknown;
        for route in &self.routes {
            let matches = route.segments.len() == parts.len()
                && route.segments.iter().zip(&parts).all(|(t, p)| {
                    (t.starts_with('{') && t.ends_with('}') && !p.is_empty()) || t == p
                });
            if matches {
                let allowed = route.methods.contains(method)
                    || (method == Method::HEAD && route.methods.contains(&Method::GET));
                if allowed {
                    return Match::Allowed(route.service);
                }
                found = Match::MethodNotAllowed;
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_methods_and_owners_come_from_the_contract() {
        let contract = Contract::load().unwrap();
        assert_eq!(
            contract.resolve("/api/v1/consumer", &Method::GET),
            Match::Allowed(Service::Ledger)
        );
        assert_eq!(
            contract.resolve("/api/v1/consumer", &Method::HEAD),
            Match::Allowed(Service::Ledger)
        );
        assert_eq!(
            contract.resolve("/api/v1/consumer", &Method::DELETE),
            Match::MethodNotAllowed
        );
        assert_eq!(
            contract.resolve("/api/v1/consumer/authorizations/0b7c", &Method::GET),
            Match::Allowed(Service::Ledger)
        );
        assert_eq!(
            contract.resolve("/api/v1/consumer/authorizations/", &Method::GET),
            Match::Unknown
        );
        assert_eq!(
            contract.resolve("/api/v1/no-such-thing", &Method::GET),
            Match::Unknown
        );
        assert_eq!(
            contract.resolve("/health/ready", &Method::GET),
            Match::Allowed(Service::Controls)
        );
        assert!(matches!(
            contract.resolve("/api/v1/staff/finance/reports", &Method::GET),
            Match::Allowed(Service::Finance)
        ));
    }
}
