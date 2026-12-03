//! What a service that does not own controls asks of it (ADR 0003, P5): the authoritative person behind an actor and
//! approved-change proofs. In process where this process may hold the controls role, otherwise through controls'
//! internal API (`/internal/v1/controls/...`). Controls applies the same checks either way.
use crate::{
    entitlements::Entitlements,
    governance::{ApprovedChange, ChangeKind},
};
use anyhow::{Result, ensure};
use bank_identity::internal::ServiceClient;
use bank_platform::{
    database::Module,
    domain::{ActorContext, PartyId},
    service::Service,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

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
        match self {
            Authority::Local(controls) => {
                controls
                    .approved_change(actor, id, kind, resource, details)
                    .await
            }
            Authority::Remote(client) => {
                let path = format!("/internal/v1/controls/changes/{id}/execution");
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
}
