//! What a service that does not own controls asks of it (ADR 0003, P5): the authoritative person behind an actor and
//! approved-change proofs; for finance (P5 step 7C), its staff access, change proposals and approvals, and the cases it
//! owns. In process where this process may hold the controls role, otherwise through controls'
//! internal API (`/internal/v1/controls/...`). Controls applies the same checks either way.
use crate::{
    cases::{CaseKind, Cases, NewCase},
    checks::{Checks, GateSummary, Purpose},
    entitlements::{Action, Entitlements, ResourceAuthority},
    governance::{ApprovedChange, ChangeKind, ChangeRecord},
    port::{Authorization, AuthorizationRequest, CaseRef, GateRequest, SupportCase},
};
use anyhow::{Result, ensure};
use bank_identity::internal::ServiceClient;
use bank_platform::{
    database::Module,
    domain::{ActorContext, PartyId},
    service::Service,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

/// The internal route family for controlled changes; payments uses `payment-changes` (`payments_port`).
const CHANGES: &str = "changes";

/// `{"change": null}` when controls has no such proposal.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangeAnswer {
    pub change: Option<ChangeRecord>,
}

#[derive(Clone)]
pub enum Authority {
    Local(Entitlements),
    Remote(ServiceClient),
}

impl From<Entitlements> for Authority {
    fn from(controls: Entitlements) -> Self {
        Authority::Local(controls)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Person {
    person_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Roles {
    person_id: Uuid,
    roles: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Proof {
    id: Uuid,
    kind: String,
    resource_id: Uuid,
    digest: String,
    maker_person: Uuid,
    checker_person: Uuid,
}

impl Authority {
    pub async fn new(service: Service) -> Result<Self> {
        Ok(if service.may_use(Module::Controls) {
            Authority::Local(Entitlements::new(Module::Controls.connect().await?))
        } else {
            Authority::Remote(ServiceClient::new()?)
        })
    }

    /// The authoritative person linked to the actor's issuer and subject.
    pub async fn person(&self, actor: &ActorContext) -> Result<PartyId> {
        match self {
            Authority::Local(controls) => controls.person(actor).await,
            Authority::Remote(client) => {
                let person: Person = client
                    .get(
                        Service::Controls,
                        "/internal/v1/controls/person",
                        Some(actor),
                    )
                    .await?;
                Ok(PartyId(person.person_id))
            }
        }
    }

    /// The actor's linked person and current unscoped role grants.
    pub async fn roles(&self, actor: &ActorContext) -> Result<(PartyId, Vec<String>)> {
        match self {
            Authority::Local(controls) => controls.current_roles(actor).await,
            Authority::Remote(client) => {
                let roles: Roles = client
                    .get(
                        Service::Controls,
                        "/internal/v1/controls/roles",
                        Some(actor),
                    )
                    .await?;
                Ok((PartyId(roles.person_id), roles.roles))
            }
        }
    }

    /// Whether the actor may perform `action`, on the resource whose authority its owner reported when there is one.
    pub async fn authorize(
        &self,
        actor: &ActorContext,
        action: Action,
        resource: Option<&ResourceAuthority>,
        correlation: Uuid,
    ) -> Result<bool> {
        match self {
            Authority::Local(controls) => {
                controls
                    .authorize(actor, action, resource, correlation)
                    .await
            }
            Authority::Remote(client) => {
                let body = AuthorizationRequest {
                    action: action.code().into(),
                    resource: resource.cloned(),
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

    /// The combined gate of `purpose`'s required checks for this input (P5 step 9E).
    pub async fn gate(
        &self,
        resource: Uuid,
        purpose: Purpose,
        input_digest: &str,
    ) -> Result<GateSummary> {
        match self {
            Authority::Local(controls) => {
                Checks::new(controls.pool.clone())?
                    .evaluate(resource, purpose, input_digest)
                    .await
            }
            Authority::Remote(client) => {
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

    /// The support case for a customer's request on `case.resource_id` (created once per origin), as `actor`.
    pub async fn support_case(&self, actor: &ActorContext, case: SupportCase) -> Result<Uuid> {
        match self {
            Authority::Local(controls) => {
                Cases::new(controls.pool.clone())
                    .ensure(actor, case.new_case())
                    .await
            }
            Authority::Remote(client) => {
                let made: CaseRef = client
                    .post(
                        Service::Controls,
                        "/internal/v1/controls/support-cases",
                        Some(actor),
                        &case,
                    )
                    .await?;
                Ok(made.case_id)
            }
        }
    }

    /// Whether controls knows this person.
    pub async fn person_known(&self, person: Uuid) -> Result<bool> {
        match self {
            Authority::Local(controls) => controls.person_known(person).await,
            Authority::Remote(client) => {
                let path = format!("/internal/v1/controls/people/{person}");
                match client.get::<Person>(Service::Controls, &path, None).await {
                    Ok(known) => Ok(known.person_id == person),
                    Err(error) if bank_platform::remote::status_of(&error) == Some(404) => {
                        Ok(false)
                    }
                    Err(error) => Err(error),
                }
            }
        }
    }

    /// Proof that change `id` of `kind` over `resource` was approved by an independent, still-authorized checker and
    /// binds exactly `details`. The binding is checked here as well, so a changed draft never passes.
    pub async fn approved_change<T: Serialize>(
        &self,
        actor: &ActorContext,
        id: Uuid,
        kind: ChangeKind,
        resource: Uuid,
        details: &T,
    ) -> Result<ApprovedChange> {
        self.approved_change_at(CHANGES, actor, id, kind, resource, details)
            .await
    }

    pub(crate) async fn approved_change_at<T: Serialize>(
        &self,
        scope: &str,
        actor: &ActorContext,
        id: Uuid,
        kind: ChangeKind,
        resource: Uuid,
        details: &T,
    ) -> Result<ApprovedChange> {
        match self {
            Authority::Local(controls) => {
                controls
                    .approved_change(actor, id, kind, resource, details)
                    .await
            }
            Authority::Remote(client) => {
                let path = format!("/internal/v1/controls/{scope}/{id}/execution");
                let body = json!({"kind": kind.code(), "resourceId": resource, "details": details});
                let proof: Proof = client
                    .post(Service::Controls, &path, Some(actor), &body)
                    .await?;
                ensure!(
                    proof.id == id && proof.kind == kind.code(),
                    "Approval scope changed"
                );
                let change = ApprovedChange::from_parts(
                    proof.id,
                    kind,
                    proof.resource_id,
                    proof.digest,
                    proof.maker_person,
                    proof.checker_person,
                );
                change.assert_bound(kind.code(), resource, details)?;
                Ok(change)
            }
        }
    }

    /// The proposal record of change `id` of `kind`, or `None` when controls has none (P5 step 7D).
    pub async fn change_record(&self, id: Uuid, kind: ChangeKind) -> Result<Option<ChangeRecord>> {
        match self {
            Authority::Local(controls) => controls.change_record(id, kind).await,
            Authority::Remote(client) => {
                let path = format!("/internal/v1/controls/changes/{id}?kind={}", kind.code());
                let answer: ChangeAnswer = client.get(Service::Controls, &path, None).await?;
                ensure!(
                    answer.change.as_ref().is_none_or(|c| c.id == id),
                    "Change record scope changed"
                );
                Ok(answer.change)
            }
        }
    }

    /// Finance staff access: `Read` or `Write` (a current Finance role and finance-operations queue membership), or
    /// `Approve` (a current, independent Finance approver).
    pub async fn finance_access(
        &self,
        actor: &ActorContext,
        access: FinanceAccess,
    ) -> Result<bool> {
        match self {
            Authority::Local(controls) => match access {
                FinanceAccess::Read => controls.finance_authorized(actor, false).await,
                FinanceAccess::Write => controls.finance_authorized(actor, true).await,
                FinanceAccess::Approve => controls.finance_approval_authorized(actor).await,
            },
            Authority::Remote(client) => {
                let path = format!(
                    "/internal/v1/controls/finance-access?access={}",
                    access.code()
                );
                let answer: Allowed = client.get(Service::Controls, &path, Some(actor)).await?;
                Ok(answer.allowed)
            }
        }
    }

    /// Whether `person` is still a current Finance approver.
    pub async fn finance_checker_current(&self, person: Uuid) -> Result<bool> {
        match self {
            Authority::Local(controls) => controls.finance_checker_current(person).await,
            Authority::Remote(client) => {
                let path = format!("/internal/v1/controls/people/{person}/finance-checker");
                let answer: Allowed = client.get(Service::Controls, &path, None).await?;
                Ok(answer.allowed)
            }
        }
    }

    /// The person's current Finance roles and queue capabilities.
    pub async fn finance_standing(&self, person: Uuid) -> Result<FinanceStanding> {
        match self {
            Authority::Local(controls) => controls.finance_standing(person).await,
            Authority::Remote(client) => {
                let path = format!("/internal/v1/controls/people/{person}/finance-standing");
                client.get(Service::Controls, &path, None).await
            }
        }
    }

    /// Proposes change `id` (identity persisted by the owner first), binding exactly `details`.
    pub async fn propose_change_id<T: Serialize>(
        &self,
        actor: &ActorContext,
        id: Uuid,
        kind: ChangeKind,
        resource: Uuid,
        details: &T,
        until: DateTime<Utc>,
    ) -> Result<Uuid> {
        self.propose_change_at(CHANGES, actor, id, kind, resource, details, until)
            .await
    }

    /// `propose_change_id` through the internal route family `scope` (`changes`, or `payment-changes`, which answers
    /// refusals as payments' public routes do).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn propose_change_at<T: Serialize>(
        &self,
        scope: &str,
        actor: &ActorContext,
        id: Uuid,
        kind: ChangeKind,
        resource: Uuid,
        details: &T,
        until: DateTime<Utc>,
    ) -> Result<Uuid> {
        match self {
            Authority::Local(controls) => {
                controls
                    .propose_change_id(actor, id, kind, resource, details, until)
                    .await
            }
            Authority::Remote(client) => {
                let body = json!({"kind": kind.code(), "resourceId": resource, "details": details, "expiresAt": until});
                let made: Proposal = client
                    .post(
                        Service::Controls,
                        &format!("/internal/v1/controls/{scope}/{id}"),
                        Some(actor),
                        &body,
                    )
                    .await?;
                ensure!(made.id == id, "Proposal identity conflict");
                Ok(id)
            }
        }
    }

    /// Records the actor's approval of change `id`.
    pub async fn approve_change(&self, actor: &ActorContext, id: Uuid) -> Result<()> {
        self.approve_change_at(CHANGES, actor, id).await
    }

    pub(crate) async fn approve_change_at(
        &self,
        scope: &str,
        actor: &ActorContext,
        id: Uuid,
    ) -> Result<()> {
        match self {
            Authority::Local(controls) => controls.approve_change(actor, id).await,
            Authority::Remote(client) => {
                client
                    .post::<(), _>(
                        Service::Controls,
                        &format!("/internal/v1/controls/{scope}/{id}/approval"),
                        Some(actor),
                        &json!({}),
                    )
                    .await
            }
        }
    }

    /// The Finance case for `origin` (created once), acting as the owner's service actor.
    pub async fn finance_case(
        &self,
        actor: &ActorContext,
        origin: Uuid,
        resource: Uuid,
        evidence: Vec<Uuid>,
    ) -> Result<Uuid> {
        match self {
            Authority::Local(controls) => {
                Cases::new(controls.pool.clone())
                    .ensure(
                        actor,
                        NewCase {
                            kind: CaseKind::Finance,
                            origin_id: origin,
                            resource_id: resource,
                            evidence_refs: evidence,
                            customer: None,
                        },
                    )
                    .await
            }
            Authority::Remote(client) => {
                let body = FinanceCase {
                    origin_id: origin,
                    resource_id: resource,
                    evidence_refs: evidence,
                };
                let made: CaseId = client
                    .post(
                        Service::Controls,
                        "/internal/v1/controls/finance-cases",
                        Some(actor),
                        &body,
                    )
                    .await?;
                Ok(made.case_id)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinanceAccess {
    Read,
    Write,
    Approve,
}

impl FinanceAccess {
    pub fn code(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Approve => "approve",
        }
    }
    pub fn parse(code: &str) -> Option<Self> {
        [Self::Read, Self::Write, Self::Approve]
            .into_iter()
            .find(|a| a.code() == code)
    }
}

/// A person's current Finance roles and finance-operations queue capabilities.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FinanceStanding {
    pub adjuster: bool,
    pub approver: bool,
    pub review: bool,
    pub approve: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Allowed {
    pub allowed: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Proposal {
    pub id: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FinanceCase {
    pub origin_id: Uuid,
    pub resource_id: Uuid,
    pub evidence_refs: Vec<Uuid>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaseId {
    pub case_id: Uuid,
}
