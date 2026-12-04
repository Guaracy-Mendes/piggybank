//! Terms for onboarding's journeys (P5 step 6B, ADR 0003): the current terms of a product, a customer's acceptance,
//! and whether an acceptance is still the current one. In process where this process may hold documents' role,
//! otherwise through documents' internal API with the customer's actor.
//!
//! Validation separates the customer's case from an outage: `Ok(None)` means the acceptance is not the current one
//! for this application and product (the customer must accept the current terms); `Err` means documents could not
//! answer, and the caller retries. A network failure is never read as "terms changed".
use crate::{Acceptance, Terms, TermsDraft};
use anyhow::Result;
use bank_identity::internal::ServiceClient;
use bank_platform::{database::Module, domain::ActorContext, service::Service};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone)]
pub enum TermsPort {
    Local(Terms),
    Remote(ServiceClient),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AcceptanceRequest {
    pub terms_id: Uuid,
    pub application_id: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ValidationRequest {
    pub application_id: Uuid,
    pub product_version_id: Uuid,
}

/// `{"current": false}` or `{"current": true, "acceptance": ...}`.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Validation {
    pub current: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<Acceptance>,
}

impl From<Terms> for TermsPort {
    fn from(terms: Terms) -> Self {
        Self::Local(terms)
    }
}

impl TermsPort {
    pub async fn new(service: Service) -> Result<Self> {
        Ok(if service.may_use(Module::Documents) {
            Self::Local(Terms::new(Module::Documents.connect().await?))
        } else {
            Self::Remote(ServiceClient::new()?)
        })
    }

    pub async fn current(&self, product: Uuid, date: NaiveDate) -> Result<TermsDraft> {
        match self {
            Self::Local(terms) => terms.current(product, date).await,
            Self::Remote(client) => {
                let path = format!("/internal/v1/documents/products/{product}/terms?date={date}");
                client.get(Service::Documents, &path, None).await
            }
        }
    }

    pub async fn accept(
        &self,
        actor: &ActorContext,
        terms: Uuid,
        application: Uuid,
    ) -> Result<Acceptance> {
        match self {
            Self::Local(local) => local.accept(actor, terms, application).await,
            Self::Remote(client) => {
                let body = AcceptanceRequest {
                    terms_id: terms,
                    application_id: application,
                };
                client
                    .post(
                        Service::Documents,
                        "/internal/v1/documents/acceptances",
                        Some(actor),
                        &body,
                    )
                    .await
            }
        }
    }

    pub async fn validate_acceptance(
        &self,
        actor: &ActorContext,
        id: Uuid,
        application: Uuid,
        product: Uuid,
    ) -> Result<Option<Acceptance>> {
        match self {
            Self::Local(terms) => validation(terms, actor, id, application, product).await,
            Self::Remote(client) => {
                let body = ValidationRequest {
                    application_id: application,
                    product_version_id: product,
                };
                let path = format!("/internal/v1/documents/acceptances/{id}/validation");
                let result: Validation = client
                    .post(Service::Documents, &path, Some(actor), &body)
                    .await?;
                Ok(result.acceptance.filter(|_| result.current))
            }
        }
    }
}

/// Documents' own reading of an acceptance: a missing or mismatched acceptance is the customer's case (`None`);
/// any other database failure is an outage.
pub async fn validation(
    terms: &Terms,
    actor: &ActorContext,
    id: Uuid,
    application: Uuid,
    product: Uuid,
) -> Result<Option<Acceptance>> {
    match terms
        .validate_acceptance(actor, id, application, product)
        .await
    {
        Ok(acceptance) => Ok(Some(acceptance)),
        Err(error) => match error.downcast_ref::<sqlx::Error>() {
            Some(sqlx::Error::RowNotFound) | None => Ok(None),
            Some(_) => Err(error),
        },
    }
}
