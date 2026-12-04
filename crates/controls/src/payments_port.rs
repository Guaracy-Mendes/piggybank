//! What payments asks of controls (P5 step 8B, ADR 0003): the person and roles behind an actor, authorization against
//! the ledger's resource authority, staff payment inquiry, payment approval challenges and their approval (with the
//! customer's step-up proof, which controls' identity module holds), controls checks and their gate, payment cases,
//! and rail change proposals and approvals. In process where this process may hold controls' role, otherwise through
//! controls' internal API (`/internal/v1/controls/...`) with the acting customer, staff member or worker as the actor.
//! Controls applies the same checks either way.
//!
//! Refusals keep the status payments' public routes give them: controls answers its payment endpoints as payments
//! does (`payment_status`), and payments' routes honour a remote status.
use crate::{
    authority::Authority,
    cases::{CaseKind, Cases, NewCase},
    checks::{CheckKind, CheckRequest, Checks, GateSummary, Purpose},
    entitlements::{Action, ApprovalRef, Challenge, Entitlements, ResourceAuthority},
    governance::{ApprovedChange, ChangeKind},
    port::{Authorization, AuthorizationRequest, CaseRef, CheckOrder, GateRequest},
};
use anyhow::Result;
use bank_identity::{IdentityService, internal::ServiceClient};
use bank_platform::{
    database::Module,
    domain::{ActorContext, PartyId, PaymentDetails},
    remote::status_of,
    service::Service,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone)]
pub enum PaymentControls {
    Local {
        entitlements: Entitlements,
        checks: Checks,
        identity: IdentityService,
    },
    Remote(ServiceClient),
}

/// How payments' public routes answer a refusal: a missing record is 404, a business refusal 409, an outage 503.
pub fn payment_status(error: &anyhow::Error) -> u16 {
    if let Some(status) = status_of(error) {
        return status;
    }
    match error.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::RowNotFound) => 404,
        Some(sqlx::Error::Database(d))
            if matches!(
                d.code().as_deref(),
                Some("P0001" | "23505" | "23514" | "22003")
            ) =>
        {
            409
        }
        Some(_) => 503,
        None => 409,
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChallengeRequest {
    pub operation_id: Uuid,
    pub details: PaymentDetails,
    pub authority: ResourceAuthority,
    pub correlation_id: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalRequest {
    pub approval: ApprovalRef,
    pub details: PaymentDetails,
    pub authority: ResourceAuthority,
    pub correlation_id: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ValidityRequest {
    pub approval: ApprovalRef,
    pub details: PaymentDetails,
    pub authority: ResourceAuthority,
}

/// A step-up proof's binding: the challenge, the operation and the intent digest it must carry.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StepUpRequest {
    pub challenge_id: Uuid,
    pub operation_id: Uuid,
    pub digest: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Until {
    pub until: DateTime<Utc>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ready {
    pub ready: bool,
}

/// A payment case: its origin, its resource and, for a customer's payment, the customer it is about.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PaymentCase {
    pub origin_id: Uuid,
    pub resource_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub customer_issuer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub customer_subject: Option<String>,
}

impl PaymentCase {
    pub fn new_case(self) -> NewCase {
        NewCase {
            kind: CaseKind::Payment,
            origin_id: self.origin_id,
            resource_id: self.resource_id,
            evidence_refs: vec![],
            customer: self.customer_issuer.zip(self.customer_subject),
        }
    }
}

const BASE: &str = "/internal/v1/controls";
/// Controlled changes for payments go through `/internal/v1/controls/payment-changes/...`, which answers refusals as
/// payments' public routes do (`payment_status`): in process a refused rail approval was 409, and it stays 409 when
/// payments is decoupled (P8, found by the persistent browser suite).
const PAYMENT_CHANGES: &str = "payment-changes";

impl PaymentControls {
    pub async fn new(service: Service, identity: IdentityService) -> Result<Self> {
        Ok(if service.may_use(Module::Controls) {
            let pool = Module::Controls.connect().await?;
            Self::Local {
                entitlements: Entitlements::new(pool.clone()),
                checks: Checks::new(pool)?,
                identity,
            }
        } else {
            Self::Remote(ServiceClient::new()?)
        })
    }

    /// Controls' facade for people, roles and change governance, over the same transport.
    pub fn authority(&self) -> Authority {
        match self {
            Self::Local { entitlements, .. } => Authority::Local(entitlements.clone()),
            Self::Remote(client) => Authority::Remote(client.clone()),
        }
    }

    async fn post<T: serde::de::DeserializeOwned, B: Serialize>(
        client: &ServiceClient,
        path: &str,
        actor: Option<&ActorContext>,
        body: &B,
    ) -> Result<T> {
        client
            .post(Service::Controls, &format!("{BASE}{path}"), actor, body)
            .await
    }

    pub async fn person(&self, actor: &ActorContext) -> Result<PartyId> {
        self.authority().person(actor).await
    }

    /// The actor's person and current unscoped role grants.
    pub async fn roles(&self, actor: &ActorContext) -> Result<(PartyId, Vec<String>)> {
        self.authority().roles(actor).await
    }

    pub async fn authorize(
        &self,
        actor: &ActorContext,
        action: Action,
        resource: Option<&ResourceAuthority>,
        correlation: Uuid,
    ) -> Result<bool> {
        match self {
            Self::Local { entitlements, .. } => {
                entitlements
                    .authorize(actor, action, resource, correlation)
                    .await
            }
            Self::Remote(client) => {
                let body = AuthorizationRequest {
                    action: action.code().into(),
                    resource: resource.cloned(),
                    correlation_id: correlation,
                };
                let answer: Authorization =
                    Self::post(client, "/authorizations", Some(actor), &body).await?;
                Ok(answer.allowed)
            }
        }
    }

    /// Staff payment inquiry: the inquiry entitlement and payments-operations review membership.
    pub async fn payment_inquiry_authorized(&self, actor: &ActorContext) -> Result<bool> {
        match self {
            Self::Local { entitlements, .. } => {
                entitlements.payment_inquiry_authorized(actor).await
            }
            Self::Remote(client) => {
                let answer: Authorization = client
                    .get(
                        Service::Controls,
                        &format!("{BASE}/payment-inquiry"),
                        Some(actor),
                    )
                    .await?;
                Ok(answer.allowed)
            }
        }
    }

    /// The customer's approval challenge for this payment (created once per operation).
    pub async fn challenge(
        &self,
        actor: &ActorContext,
        operation: Uuid,
        details: &PaymentDetails,
        authority: &ResourceAuthority,
        correlation: Uuid,
    ) -> Result<Challenge> {
        match self {
            Self::Local { entitlements, .. } => {
                entitlements
                    .challenge(actor, operation, details, authority, correlation)
                    .await
            }
            Self::Remote(client) => {
                let body = ChallengeRequest {
                    operation_id: operation,
                    details: details.clone(),
                    authority: authority.clone(),
                    correlation_id: correlation,
                };
                let challenge: Challenge =
                    Self::post(client, "/payment-challenges", Some(actor), &body).await?;
                anyhow::ensure!(
                    challenge.operation_id == operation,
                    "Challenge scope changed"
                );
                Ok(challenge)
            }
        }
    }

    /// Approves the challenge with the customer's step-up proof, which controls consumes.
    pub async fn approve_payment(
        &self,
        actor: &ActorContext,
        approval: ApprovalRef,
        details: &PaymentDetails,
        authority: &ResourceAuthority,
        correlation: Uuid,
    ) -> Result<()> {
        match self {
            Self::Local {
                entitlements,
                identity,
                ..
            } => {
                entitlements
                    .approve_payment(identity, actor, approval, details, authority, correlation)
                    .await
            }
            Self::Remote(client) => {
                let body = ApprovalRequest {
                    approval,
                    details: details.clone(),
                    authority: authority.clone(),
                    correlation_id: correlation,
                };
                Self::post(client, "/payment-approvals", Some(actor), &body).await
            }
        }
    }

    /// Until when the approved challenge still authorizes this payment.
    pub async fn approved_payment_until(
        &self,
        actor: &ActorContext,
        approval: ApprovalRef,
        details: &PaymentDetails,
        authority: &ResourceAuthority,
    ) -> Result<DateTime<Utc>> {
        match self {
            Self::Local { entitlements, .. } => {
                entitlements
                    .approved_payment_until(
                        actor,
                        approval.challenge_id,
                        approval.operation_id,
                        details,
                        authority,
                    )
                    .await
            }
            Self::Remote(client) => {
                let body = ValidityRequest {
                    approval,
                    details: details.clone(),
                    authority: authority.clone(),
                };
                let until: Until =
                    Self::post(client, "/payment-approvals/validity", Some(actor), &body).await?;
                Ok(until.until)
            }
        }
    }

    /// Whether the customer holds an unexpired step-up proof for this challenge, operation and intent.
    pub async fn step_up_ready(
        &self,
        actor: &ActorContext,
        challenge: Uuid,
        operation: Uuid,
        digest: &str,
    ) -> Result<bool> {
        match self {
            Self::Local { identity, .. } => {
                identity
                    .step_up_ready(actor, challenge, operation, digest)
                    .await
            }
            Self::Remote(client) => {
                let body = StepUpRequest {
                    challenge_id: challenge,
                    operation_id: operation,
                    digest: digest.into(),
                };
                let ready: Ready =
                    Self::post(client, "/step-ups/readiness", Some(actor), &body).await?;
                Ok(ready.ready)
            }
        }
    }

    /// Until when the step-up proof consumed by this operation stays valid.
    pub async fn step_up_until(
        &self,
        actor: &ActorContext,
        challenge: Uuid,
        operation: Uuid,
        digest: &str,
    ) -> Result<DateTime<Utc>> {
        match self {
            Self::Local { identity, .. } => {
                identity
                    .bound_step_up_until(actor, challenge, operation, digest)
                    .await
            }
            Self::Remote(client) => {
                let body = StepUpRequest {
                    challenge_id: challenge,
                    operation_id: operation,
                    digest: digest.into(),
                };
                let until: Until =
                    Self::post(client, "/step-ups/binding", Some(actor), &body).await?;
                Ok(until.until)
            }
        }
    }

    /// Orders a check of `kind` on `resource` for this input, or returns the current one.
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
                let request: CheckRequest =
                    Self::post(client, "/checks", Some(actor), &body).await?;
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
                Self::post(client, "/gates", None, &body).await
            }
        }
    }

    /// Opens (or finds) the payment case for `case.origin_id`, acting as `actor`.
    pub async fn payment_case(&self, actor: &ActorContext, case: PaymentCase) -> Result<Uuid> {
        match self {
            Self::Local { checks, .. } => {
                Cases::new(checks.pool.clone())
                    .ensure(actor, case.new_case())
                    .await
            }
            Self::Remote(client) => {
                let made: CaseRef =
                    Self::post(client, "/payment-cases", Some(actor), &case).await?;
                Ok(made.case_id)
            }
        }
    }

    /// Proposes a change with a new id.
    pub async fn propose_change<T: Serialize>(
        &self,
        actor: &ActorContext,
        kind: ChangeKind,
        resource: Uuid,
        details: &T,
        until: DateTime<Utc>,
    ) -> Result<Uuid> {
        self.authority()
            .propose_change_at(
                PAYMENT_CHANGES,
                actor,
                Uuid::new_v4(),
                kind,
                resource,
                details,
                until,
            )
            .await
    }

    pub async fn approve_change(&self, actor: &ActorContext, id: Uuid) -> Result<()> {
        self.authority()
            .approve_change_at(PAYMENT_CHANGES, actor, id)
            .await
    }

    pub async fn approved_change<T: Serialize>(
        &self,
        actor: &ActorContext,
        id: Uuid,
        kind: ChangeKind,
        resource: Uuid,
        details: &T,
    ) -> Result<ApprovedChange> {
        self.authority()
            .approved_change_at(PAYMENT_CHANGES, actor, id, kind, resource, details)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bank_platform::remote::RemoteStatus;

    #[test]
    fn refusals_answer_as_payments_routes_do() {
        assert_eq!(payment_status(&anyhow::anyhow!("refused")), 409);
        assert_eq!(
            payment_status(&anyhow::Error::new(sqlx::Error::RowNotFound)),
            404
        );
        let remote = anyhow::Error::new(RemoteStatus {
            service: "controls",
            status: 503,
        });
        assert_eq!(payment_status(&remote), 503);
        let case = PaymentCase {
            origin_id: Uuid::nil(),
            resource_id: Uuid::nil(),
            customer_issuer: Some("i".into()),
            customer_subject: Some("s".into()),
        };
        assert_eq!(case.new_case().customer, Some(("i".into(), "s".into())));
    }
}
