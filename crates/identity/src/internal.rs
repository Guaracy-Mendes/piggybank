//! Internal service-to-service calls (ADR 0003, P5 later steps): the client a decoupled service uses to reach the
//! owner of data it does not hold, and the check an owner applies to an internal request.
//!
//! The caller authenticates with a client-credentials token of the first-party `bank-worker` client (audience
//! `bank-service`), cached until shortly before it expires. Each target service's base URL comes from
//! `BANK_SERVICE_<NAME>_URL`, as for api-router, defaulting to its catalogue port on loopback.
use crate::{IdentityService, Trust};
use anyhow::{Context, Result};
use axum::http::{HeaderMap, StatusCode};
use bank_platform::{
    domain::ActorContext,
    remote::{ACTOR_HEADER, RemoteStatus, decode_actor, encode_actor},
    service::Service,
};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

#[derive(Clone)]
pub struct ServiceClient {
    http: reqwest::Client,
    token_url: String,
    token: Arc<Mutex<Option<(String, Instant)>>>,
}

impl ServiceClient {
    pub fn new() -> Result<Self> {
        let issuer =
            std::env::var("BANK_ISSUER_BASE").unwrap_or_else(|_| "http://127.0.0.1:18280".into());
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            token_url: format!(
                "{issuer}/realms/{}/protocol/openid-connect/token",
                Trust::Service.realm()
            ),
            token: Arc::default(),
        })
    }

    fn base(service: Service) -> String {
        std::env::var(format!(
            "BANK_SERVICE_{}_URL",
            service.name().to_ascii_uppercase()
        ))
        .unwrap_or_else(|_| format!("http://127.0.0.1:{}", service.api_port()))
    }

    async fn token(&self) -> Result<String> {
        let mut cached = self.token.lock().await;
        if let Some((token, until)) = cached.as_ref()
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        let secret = Trust::Service.client_secret();
        let response: serde_json::Value = self
            .http
            .post(&self.token_url)
            .form(&[
                ("grant_type", "client_credentials"),
                ("client_id", Trust::Service.client()),
                ("client_secret", secret.as_str()),
            ])
            .send()
            .await?
            .error_for_status()
            .context("service token refused by the issuer")?
            .json()
            .await?;
        let token = response["access_token"]
            .as_str()
            .context("no access token")?
            .to_owned();
        // Renew well before expiry (tokens live 30 seconds) so a call never starts with an expiring token.
        let lifetime = response["expires_in"].as_u64().unwrap_or(30);
        let until = Instant::now() + Duration::from_secs(lifetime.saturating_sub(10).max(1));
        *cached = Some((token.clone(), until));
        Ok(token)
    }

    async fn send<T: DeserializeOwned>(
        &self,
        service: Service,
        request: reqwest::RequestBuilder,
        actor: Option<&ActorContext>,
    ) -> Result<T> {
        let mut request = request.bearer_auth(self.token().await?);
        if let Some(actor) = actor {
            request = request.header(ACTOR_HEADER, encode_actor(actor));
        }
        let response = request.send().await?;
        let status = response.status();
        if !status.is_success() {
            // The owner refusing this service's own token is an outage of the call, not the end user's failure.
            let status = if status == StatusCode::UNAUTHORIZED {
                tracing::warn!(
                    service = service.name(),
                    "internal call refused the service token"
                );
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                status
            };
            return Err(RemoteStatus {
                service: service.name(),
                status: status.as_u16(),
            }
            .into());
        }
        if status == StatusCode::NO_CONTENT {
            return Ok(serde_json::from_value(serde_json::Value::Null)?);
        }
        Ok(response.json().await?)
    }

    /// A read. Retried once when the owner could not be reached, because reads have no effects.
    pub async fn get<T: DeserializeOwned>(
        &self,
        service: Service,
        path: &str,
        actor: Option<&ActorContext>,
    ) -> Result<T> {
        let url = format!("{}{path}", Self::base(service));
        let answer = match self.send(service, self.http.get(&url), actor).await {
            Err(error)
                if error
                    .downcast_ref::<reqwest::Error>()
                    .is_some_and(|e| e.is_connect()) =>
            {
                tokio::time::sleep(Duration::from_millis(200)).await;
                self.send(service, self.http.get(&url), actor).await
            }
            other => other,
        };
        answer.map_err(|e| outage(service, e))
    }

    /// A command. Never retried here: commands carry their own idempotency (keys or approval proposals), and the
    /// caller decides whether to repeat one.
    pub async fn post<T: DeserializeOwned, B: Serialize>(
        &self,
        service: Service,
        path: &str,
        actor: Option<&ActorContext>,
        body: &B,
    ) -> Result<T> {
        let url = format!("{}{path}", Self::base(service));
        self.send(service, self.http.post(url).json(body), actor)
            .await
            .map_err(|e| outage(service, e))
    }
}

/// Every failure of an internal call that is not the owner's own answer (the owner unreachable or timing out, the
/// issuer refusing this service's token, an answer that does not decode) is an outage of the call: the caller's route
/// answers 503, never a domain status such as 409 (P8 drill S2). The cause is logged, not shown.
fn outage(service: Service, error: anyhow::Error) -> anyhow::Error {
    if error.downcast_ref::<RemoteStatus>().is_some() {
        return error;
    }
    tracing::warn!(service = service.name(), error = %format!("{error:#}"), "internal call failed");
    anyhow::Error::new(RemoteStatus {
        service: service.name(),
        status: StatusCode::SERVICE_UNAVAILABLE.as_u16(),
    })
}

impl IdentityService {
    /// An internal request: a valid first-party service token, and the actor the calling service built.
    pub async fn internal_actor(&self, headers: &HeaderMap) -> Result<ActorContext, StatusCode> {
        self.internal_caller(headers).await?;
        headers
            .get(ACTOR_HEADER)
            .and_then(|v| v.to_str().ok())
            .and_then(decode_actor)
            .ok_or(StatusCode::BAD_REQUEST)
    }

    /// An internal request that acts for no one (a read of authoritative records by a first-party service).
    pub async fn internal_caller(&self, headers: &HeaderMap) -> Result<(), StatusCode> {
        self.authenticate(headers, Trust::Service, false)
            .await
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_call_is_an_outage_and_an_owner_answer_keeps_its_status() {
        let unreachable = outage(Service::Ledger, anyhow::anyhow!("connection refused"));
        assert_eq!(bank_platform::remote::status_of(&unreachable), Some(503));
        let answered = outage(
            Service::Ledger,
            RemoteStatus {
                service: "ledger",
                status: 409,
            }
            .into(),
        );
        assert_eq!(bank_platform::remote::status_of(&answered), Some(409));
    }
}
