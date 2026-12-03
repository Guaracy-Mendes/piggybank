//! Internal service-to-service calls (ADR 0003, P5 later steps).
//!
//! A decoupled service reaches data it does not own through the owning service's internal API (`/internal/v1/...`),
//! never through another service's database role. Internal endpoints are not in the public contract, so the gateway
//! and api-router never route them; they accept only first-party service tokens (`Trust::Service`).
//!
//! When the call acts for someone, the caller sends the actor it built from verified identity in `x-bank-actor`. The
//! callee trusts it only together with a valid service token: an actor is still never accepted from an end user.
use crate::domain::ActorContext;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

pub const ACTOR_HEADER: &str = "x-bank-actor";

/// The owner's answer to an internal call that did not succeed. Route error mappers check it first, so a remote
/// "not found", "forbidden" or "conflict" reaches the caller's client exactly as the local call would have.
#[derive(Debug, thiserror::Error)]
#[error("the {service} service answered {status}")]
pub struct RemoteStatus {
    pub service: &'static str,
    pub status: u16,
}

pub fn encode_actor(actor: &ActorContext) -> String {
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(actor).unwrap_or_default())
}

pub fn decode_actor(value: &str) -> Option<ActorContext> {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(value).ok()?).ok()
}

/// The HTTP status an internal call's failure maps to, if it came from another service.
pub fn status_of(error: &anyhow::Error) -> Option<u16> {
    error.downcast_ref::<RemoteStatus>().map(|r| r.status)
}

/// How an owning service reports a domain error to an internal caller: the same mapping its public routes use.
pub fn classify(error: &anyhow::Error) -> u16 {
    if let Some(status) = status_of(error) {
        return status;
    }
    match error.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::RowNotFound) => 404,
        Some(sqlx::Error::Database(d)) => match d.code().as_deref() {
            Some("P0002") => 404,
            Some("42501") => 403,
            Some("P0001" | "23505" | "23514" | "23502" | "23503") => 409,
            Some(code) if code.starts_with("22") => 400,
            _ => 503,
        },
        Some(_) => 503,
        // Domain checks (`ensure!`) refuse the request, as the public routes do.
        None => 403,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::TrustContext;

    #[test]
    fn actors_round_trip_and_garbage_is_refused() {
        let actor = ActorContext {
            issuer: "http://127.0.0.1:18280/realms/workforce".into(),
            subject: "s".into(),
            trust: TrustContext::Workforce,
            client_id: "staff-web".into(),
            person_id: None,
            represented_party: None,
            roles: vec!["case_reviewer".into()],
        };
        let decoded = decode_actor(&encode_actor(&actor)).unwrap();
        assert_eq!(decoded.subject, "s");
        assert_eq!(decoded.roles, vec!["case_reviewer"]);
        assert!(decode_actor("not base64!").is_none());
        assert!(decode_actor(&URL_SAFE_NO_PAD.encode(b"{\"subject\":1}")).is_none());
    }

    #[test]
    fn remote_statuses_survive_and_domain_errors_classify_like_public_routes() {
        let remote = anyhow::Error::new(RemoteStatus {
            service: "ledger",
            status: 409,
        });
        assert_eq!(status_of(&remote), Some(409));
        assert_eq!(classify(&remote), 409);
        assert_eq!(classify(&anyhow::Error::new(sqlx::Error::RowNotFound)), 404);
        assert_eq!(classify(&anyhow::anyhow!("refused")), 403);
    }
}
