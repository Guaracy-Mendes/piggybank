//! What onboarding's journeys ask of controls (P5 step 6C, ADR 0003): the person linked to an actor, authorization
//! of an opening, controls checks and their gate, identity evidence, and support cases for journeys that need a
//! person. In process where this process may hold controls' role, otherwise through controls' internal API
//! (`/internal/v1/controls/...`) with the acting customer or worker as the actor. Controls applies the same checks
//! either way.
//!
//! Outcomes are typed so that an outage is never read as a customer's case: `person` is `Ok(None)` only when controls
//! answered that no link exists; any failure to answer is `Err`, and the caller retries.
use crate::{
    cases::{CaseKind, Cases, NewCase},
    checks::{CheckKind, CheckRequest, Checks, GateSummary, Purpose},
    entitlements::{Action, Entitlements, ResourceAuthority},
    evidence::{BlobStore, EvidenceRef, EvidenceService},
};
use anyhow::{Context, Result};
use bank_identity::internal::ServiceClient;
use bank_platform::{
    domain::{ActorContext, PartyId},
    service::Service,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use uuid::Uuid;

pub enum ControlsPort<T: BlobStore> {
    Local {
        entitlements: Entitlements,
        checks: Checks,
        evidence: Arc<EvidenceService<T>>,
    },
    Remote(ServiceClient),
}

impl<T: BlobStore> Clone for ControlsPort<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Local {
                entitlements,
                checks,
                evidence,
            } => Self::Local {
                entitlements: entitlements.clone(),
                checks: checks.clone(),
                evidence: evidence.clone(),
            },
            Self::Remote(client) => Self::Remote(client.clone()),
        }
    }
}

/// `{"personId": null}` when the actor has no authoritative link.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersonLink {
    pub person_id: Option<Uuid>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AuthorizationRequest {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<ResourceAuthority>,
    pub correlation_id: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Authorization {
    pub allowed: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckOrder {
    pub resource_id: Uuid,
    pub kind: CheckKind,
    pub input_digest: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GateRequest {
    pub resource_id: Uuid,
    pub purpose: Purpose,
    pub input_digest: String,
}

/// Evidence content travels base64-encoded.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvidenceUpload {
    pub purpose: String,
    pub correlation_id: Uuid,
    pub content: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvidenceContent {
    pub content: String,
}

/// A support case for a journey that needs a person: the origin (the journey's operation), the resource, and the
/// customer the case is about.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupportCase {
    pub origin_id: Uuid,
    pub resource_id: Uuid,
    pub customer_issuer: String,
    pub customer_subject: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaseRef {
    pub case_id: Uuid,
}

impl SupportCase {
    pub fn new_case(self) -> NewCase {
        NewCase {
            kind: CaseKind::Support,
            origin_id: self.origin_id,
            resource_id: self.resource_id,
            evidence_refs: vec![],
            customer: Some((self.customer_issuer, self.customer_subject)),
        }
    }
}

pub fn encode(data: &[u8]) -> String {
    STANDARD.encode(data)
}

pub fn decode(content: &str) -> Result<Vec<u8>> {
    STANDARD
        .decode(content)
        .context("Evidence content is not base64")
}

impl<T: BlobStore> ControlsPort<T> {
    /// The person linked to the actor, or `None` when controls has no link for them.
    pub async fn person(&self, actor: &ActorContext) -> Result<Option<PartyId>> {
        match self {
            Self::Local { entitlements, .. } => entitlements.linked_person(actor).await,
            Self::Remote(client) => {
                let link: PersonLink = client
                    .get(
                        Service::Controls,
                        "/internal/v1/controls/person-link",
                        Some(actor),
                    )
                    .await?;
                Ok(link.person_id.map(PartyId))
            }
        }
    }

    /// Links the actor to `person`. Idempotent; refused when the actor is already linked to someone else.
    pub async fn link_person(&self, actor: &ActorContext, person: PartyId) -> Result<()> {
        match self {
            Self::Local { entitlements, .. } => entitlements.link_person(actor, person).await,
            Self::Remote(client) => {
                let link: PersonLink = client
                    .post(
                        Service::Controls,
                        "/internal/v1/controls/person-link",
                        Some(actor),
                        &PersonLink {
                            person_id: Some(person.0),
                        },
                    )
                    .await?;
                anyhow::ensure!(
                    link.person_id == Some(person.0),
                    "Person link scope changed"
                );
                Ok(())
            }
        }
    }

    pub async fn authorize(
        &self,
        actor: &ActorContext,
        action: Action,
        resource: Option<ResourceAuthority>,
        correlation: Uuid,
    ) -> Result<bool> {
        match self {
            Self::Local { entitlements, .. } => {
                entitlements
                    .authorize(actor, action, resource.as_ref(), correlation)
                    .await
            }
            Self::Remote(client) => {
                let body = AuthorizationRequest {
                    action: action.code().into(),
                    resource,
                    correlation_id: correlation,
                };
                let answer: Authorization = client
                    .post(
                        Service::Controls,
                        "/internal/v1/controls/authorizations",
                        Some(actor),
                        &body,
                    )
                    .await?;
                Ok(answer.allowed)
            }
        }
    }

    /// Orders a check of `kind` on `resource` for this input, or returns the current one for the same input.
    pub async fn request_check(
        &self,
        actor: &ActorContext,
        resource: Uuid,
        kind: CheckKind,
        input_digest: &str,
    ) -> Result<CheckRequest> {
        match self {
            Self::Local { checks, .. } => checks.request(actor, resource, kind, input_digest).await,
            Self::Remote(client) => {
                let body = CheckOrder {
                    resource_id: resource,
                    kind,
                    input_digest: input_digest.into(),
                };
                let request: CheckRequest = client
                    .post(
                        Service::Controls,
                        "/internal/v1/controls/checks",
                        Some(actor),
                        &body,
                    )
                    .await?;
                anyhow::ensure!(
                    request.resource_id == resource
                        && request.kind == kind
                        && request.input_digest == input_digest,
                    "Check request scope changed"
                );
                Ok(request)
            }
        }
    }

    /// The combined gate of `purpose`'s required checks for this input.
    pub async fn evaluate(
        &self,
        resource: Uuid,
        purpose: Purpose,
        input_digest: &str,
    ) -> Result<GateSummary> {
        match self {
            Self::Local { checks, .. } => checks.evaluate(resource, purpose, input_digest).await,
            Self::Remote(client) => {
                let body = GateRequest {
                    resource_id: resource,
                    purpose,
                    input_digest: input_digest.into(),
                };
                client
                    .post(
                        Service::Controls,
                        "/internal/v1/controls/gates",
                        None,
                        &body,
                    )
                    .await
            }
        }
    }

    pub async fn put_evidence(
        &self,
        actor: &ActorContext,
        purpose: &str,
        data: Vec<u8>,
        correlation: Uuid,
    ) -> Result<EvidenceRef> {
        match self {
            Self::Local { evidence, .. } => evidence.put(actor, purpose, data, correlation).await,
            Self::Remote(client) => {
                let body = EvidenceUpload {
                    purpose: purpose.into(),
                    correlation_id: correlation,
                    content: encode(&data),
                };
                client
                    .post(
                        Service::Controls,
                        "/internal/v1/controls/evidence",
                        Some(actor),
                        &body,
                    )
                    .await
            }
        }
    }

    /// The actor's own evidence object, integrity-checked by controls.
    pub async fn evidence(
        &self,
        actor: &ActorContext,
        id: Uuid,
        correlation: Uuid,
    ) -> Result<Vec<u8>> {
        match self {
            Self::Local { evidence, .. } => evidence.get(actor, id, correlation).await,
            Self::Remote(client) => {
                let path =
                    format!("/internal/v1/controls/evidence/{id}?correlationId={correlation}");
                let content: EvidenceContent =
                    client.get(Service::Controls, &path, Some(actor)).await?;
                decode(&content.content)
            }
        }
    }

    /// Opens (or finds) the support case for `case.origin_id`, acting as `worker`.
    pub async fn support_case(&self, worker: &ActorContext, case: SupportCase) -> Result<Uuid> {
        match self {
            Self::Local { checks, .. } => {
                Cases::new(checks.pool.clone())
                    .ensure(worker, case.new_case())
                    .await
            }
            Self::Remote(client) => {
                let made: CaseRef = client
                    .post(
                        Service::Controls,
                        "/internal/v1/controls/support-cases",
                        Some(worker),
                        &case,
                    )
                    .await?;
                Ok(made.case_id)
            }
        }
    }
}
