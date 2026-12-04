//! Documents' facts about a periodic enrollment consent, for the ledger (P5 step 9C, ADR 0003): the consent, its
//! published offer and any withdrawal, after documents' own integrity checks. In process (documents' published
//! function `documents.periodic_consent_facts`, with documents' role) where this process may hold documents' role,
//! otherwise through documents' internal API. The ledger checks the digests again before recording the consent.
use anyhow::Result;
use bank_identity::internal::ServiceClient;
use bank_platform::{database::Module, service::Service};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Clone)]
pub enum ConsentFacts {
    Local(PgPool),
    Remote(ServiceClient),
}

/// `{"facts": null}` when documents has no such consent.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConsentAnswer {
    pub facts: Option<Value>,
}

impl ConsentFacts {
    pub async fn new(service: Service) -> Result<Self> {
        Ok(if service.may_use(Module::Documents) {
            Self::Local(Module::Documents.connect().await?)
        } else {
            Self::Remote(ServiceClient::new()?)
        })
    }

    /// The consent's facts, or `None` when documents has no such consent.
    pub async fn get(&self, consent: Uuid) -> Result<Option<Value>> {
        match self {
            Self::Local(pool) => Ok(sqlx::query_scalar(
                "SELECT documents.periodic_consent_facts($1)",
            )
            .bind(consent)
            .fetch_one(pool)
            .await?),
            Self::Remote(client) => {
                let answer: ConsentAnswer = client
                    .get(
                        Service::Documents,
                        &format!("/internal/v1/documents/periodic-consents/{consent}"),
                        None,
                    )
                    .await?;
                Ok(answer.facts)
            }
        }
    }

    /// The consent's facts; a missing consent is `RowNotFound` (404).
    pub async fn require(&self, consent: Uuid) -> Result<Value> {
        self.get(consent)
            .await?
            .ok_or_else(|| sqlx::Error::RowNotFound.into())
    }
}
