//! What the ledger asks of controls (P5 step 9, ADR 0003). For the consumer workspace (step 9A): the person linked to a
//! customer, the approval challenge behind a consumer authorization, and the customer's step-up proof for it, which
//! controls' identity module holds. In process where this process may hold controls' role, otherwise through controls'
//! internal API (`/internal/v1/controls/...`) with the acting customer as the actor. Controls applies the same checks
//! either way.
use crate::{
    authority::Authority,
    entitlements::{Challenge, Entitlements},
    payments_port::{Ready, StepUpRequest},
    port::PersonLink,
};
use anyhow::Result;
use bank_identity::{IdentityService, internal::ServiceClient};
use bank_platform::{
    database::Module,
    domain::{ActorContext, PartyId},
    service::Service,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone)]
pub enum LedgerControls {
    Local {
        entitlements: Entitlements,
        identity: IdentityService,
    },
    Remote(ServiceClient),
}

/// An approval challenge for another owner's operation: its id, the operation, the intent digest the customer's
/// step-up proof must carry, and when it expires (at most three minutes ahead).
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntentChallenge {
    pub id: Uuid,
    pub operation_id: Uuid,
    pub intent_digest: String,
    pub expires_at: DateTime<Utc>,
}

/// Until when the step-up proof bound to an operation stays valid; `None` when the customer holds no current proof.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StepUpBinding {
    pub until: Option<DateTime<Utc>>,
}

const BASE: &str = "/internal/v1/controls";

impl LedgerControls {
    pub async fn new(service: Service, identity: IdentityService) -> Result<Self> {
        Ok(if service.may_use(Module::Controls) {
            Self::Local {
                entitlements: Entitlements::new(Module::Controls.connect().await?),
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
        actor: &ActorContext,
        body: &B,
    ) -> Result<T> {
        client
            .post(
                Service::Controls,
                &format!("{BASE}{path}"),
                Some(actor),
                body,
            )
            .await
    }

    /// The person linked to the actor, or `None` when controls has no link for them.
    pub async fn linked_person(&self, actor: &ActorContext) -> Result<Option<PartyId>> {
        match self {
            Self::Local { entitlements, .. } => entitlements.linked_person(actor).await,
            Self::Remote(client) => {
                let link: PersonLink = client
                    .get(
                        Service::Controls,
                        &format!("{BASE}/person-link"),
                        Some(actor),
                    )
                    .await?;
                Ok(link.person_id.map(PartyId))
            }
        }
    }

    pub async fn person(&self, actor: &ActorContext) -> Result<PartyId> {
        self.authority().person(actor).await
    }

    /// Registers the customer's approval challenge for this operation and intent (idempotent).
    pub async fn intent_challenge(
        &self,
        actor: &ActorContext,
        challenge: &IntentChallenge,
    ) -> Result<Challenge> {
        let registered = match self {
            Self::Local { entitlements, .. } => {
                entitlements
                    .intent_challenge(
                        actor,
                        challenge.id,
                        challenge.operation_id,
                        &challenge.intent_digest,
                        challenge.expires_at,
                    )
                    .await?
            }
            Self::Remote(client) => {
                Self::post::<Challenge, _>(client, "/intent-challenges", actor, challenge).await?
            }
        };
        anyhow::ensure!(
            registered.id == challenge.id
                && registered.operation_id == challenge.operation_id
                && registered.intent_digest == challenge.intent_digest,
            "Challenge scope changed"
        );
        Ok(registered)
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
                let body = step_up(challenge, operation, digest);
                let ready: Ready = Self::post(client, "/step-ups/readiness", actor, &body).await?;
                Ok(ready.ready)
            }
        }
    }

    /// Binds the customer's current step-up proof to the operation and returns until when it stays valid, or `None`
    /// when there is no current proof.
    pub async fn bind_step_up(
        &self,
        actor: &ActorContext,
        challenge: Uuid,
        operation: Uuid,
        digest: &str,
    ) -> Result<Option<DateTime<Utc>>> {
        match self {
            Self::Local { identity, .. } => {
                identity
                    .bind_step_up(actor, challenge, operation, digest)
                    .await
            }
            Self::Remote(client) => {
                let body = step_up(challenge, operation, digest);
                let binding: StepUpBinding =
                    Self::post(client, "/step-ups/consumption", actor, &body).await?;
                Ok(binding.until)
            }
        }
    }
}

fn step_up(challenge: Uuid, operation: Uuid, digest: &str) -> StepUpRequest {
    StepUpRequest {
        challenge_id: challenge,
        operation_id: operation,
        digest: digest.into(),
    }
}
