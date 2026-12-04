//! What onboarding's journeys ask of the ledger (P5 step 6D, ADR 0003): published product versions, the customer's
//! profile version and contact changes, the canonical party behind an application, and account opening and
//! activation. In process where this process may hold the ledger's role (and then, the ledger not yet decoupled,
//! controls' too), otherwise through the ledger's internal API.
//!
//! Opening and activation keep their independent gate. In process the ledger asks the journey's `OpeningPolicy` when
//! it needs evidence. Through the API the journey presents the policy's evidence with the request, and the ledger
//! checks it exactly as it checks the policy's answer: the evidence must bind this application, party, product and
//! acceptance, be unexpired and carry a controls revision. Only a first-party service token reaches these endpoints,
//! never a client, so request JSON from outside still cannot assert a clearance.
use crate::{
    Core,
    accounts::{ActivationEvidence, OpeningPolicy, OpeningRequest},
    products::ProductVersion,
    profile::ContactInput,
};
use anyhow::{Result, ensure};
use bank_controls::{
    checks::Checks,
    entitlements::{Action, Entitlements, ResourceAuthority},
};
use bank_identity::internal::ServiceClient;
use bank_platform::{
    database::Module,
    domain::{AccountId, ActorContext, PartyId},
    service::Service,
};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone)]
pub enum LedgerPort {
    Local {
        core: Core,
        controls: Entitlements,
        checks: Checks,
    },
    Remote(ServiceClient),
}

/// The customer's party and profile version.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileVersion {
    pub party_id: PartyId,
    pub version: i64,
}

/// A contact change's applied profile version; `null` when it has not been applied.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContactResult {
    pub version: Option<i64>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartyLinkRequest {
    pub application_id: Uuid,
    pub identity_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person_id: Option<PartyId>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartyRef {
    pub party_id: PartyId,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountRef {
    pub account_id: AccountId,
}

/// An opening or activation request with the journey's evidence for it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpeningCommand {
    pub request: OpeningRequest,
    pub evidence: ActivationEvidence,
}

/// The policy behind an internal opening command: the evidence the journey presented.
pub struct PresentedEvidence(pub ActivationEvidence);

impl OpeningPolicy for PresentedEvidence {
    fn validate<'a>(
        &'a self,
        request: &'a OpeningRequest,
    ) -> BoxFuture<'a, Result<ActivationEvidence>> {
        Box::pin(async move {
            let evidence = &self.0;
            ensure!(
                evidence.application_id == request.application_id
                    && evidence.party_id == request.party_id
                    && evidence.product_version_id == request.product_version_id
                    && evidence.acceptance_id == request.acceptance_id,
                "Presented activation evidence does not bind this request"
            );
            Ok(evidence.clone())
        })
    }
}

impl LedgerPort {
    pub async fn new(service: Service) -> Result<Self> {
        Ok(if service.may_use(Module::Core) {
            let controls = Module::Controls.connect().await?;
            Self::Local {
                core: Core::new(Module::Core.connect().await?),
                controls: Entitlements::new(controls.clone()),
                checks: Checks::new(controls)?,
            }
        } else {
            Self::Remote(ServiceClient::new()?)
        })
    }

    /// A published product version.
    pub async fn product(&self, id: Uuid) -> Result<ProductVersion> {
        match self {
            Self::Local { core, .. } => core.product(id).await,
            Self::Remote(client) => {
                let path = format!("/internal/v1/ledger/product-versions/{id}");
                client.get(Service::Ledger, &path, None).await
            }
        }
    }

    /// The customer's party and profile version.
    pub async fn profile(&self, actor: &ActorContext) -> Result<ProfileVersion> {
        match self {
            Self::Local { core, controls, .. } => {
                let profile = core.profile(actor, controls).await?;
                Ok(ProfileVersion {
                    party_id: profile.party_id,
                    version: profile.version,
                })
            }
            Self::Remote(client) => {
                client
                    .get(Service::Ledger, "/internal/v1/ledger/profile", Some(actor))
                    .await
            }
        }
    }

    /// The profile version contact change `id` produced, if it has been applied.
    pub async fn contact_result(&self, actor: &ActorContext, id: Uuid) -> Result<Option<i64>> {
        match self {
            Self::Local { core, controls, .. } => core.contact_result(actor, controls, id).await,
            Self::Remote(client) => {
                let path = format!("/internal/v1/ledger/contact-changes/{id}");
                let result: ContactResult = client.get(Service::Ledger, &path, Some(actor)).await?;
                Ok(result.version)
            }
        }
    }

    /// Applies contact change `id`; the ledger requires its cleared controls gate itself.
    pub async fn apply_contact(
        &self,
        actor: &ActorContext,
        id: Uuid,
        input: &ContactInput,
    ) -> Result<i64> {
        match self {
            Self::Local {
                core,
                controls,
                checks,
            } => core.apply_contact(actor, controls, checks, id, input).await,
            Self::Remote(client) => {
                let path = format!("/internal/v1/ledger/contact-changes/{id}");
                let result: ContactResult = client
                    .post(Service::Ledger, &path, Some(actor), input)
                    .await?;
                result
                    .version
                    .ok_or_else(|| anyhow::anyhow!("Contact change was not applied"))
            }
        }
    }

    /// The canonical party for the actor and application, created once.
    pub async fn ensure_party_linked(
        &self,
        actor: &ActorContext,
        application: Uuid,
        identity_digest: &str,
        person: Option<PartyId>,
    ) -> Result<PartyId> {
        match self {
            Self::Local { core, .. } => {
                core.ensure_party_linked(actor, application, identity_digest, person)
                    .await
            }
            Self::Remote(client) => {
                let body = PartyLinkRequest {
                    application_id: application,
                    identity_digest: identity_digest.into(),
                    person_id: person,
                };
                let party: PartyRef = client
                    .post(
                        Service::Ledger,
                        "/internal/v1/ledger/parties",
                        Some(actor),
                        &body,
                    )
                    .await?;
                Ok(party.party_id)
            }
        }
    }

    /// Stages the application's account (or rebinds it to newly accepted terms).
    pub async fn prepare_opening<P: OpeningPolicy>(
        &self,
        request: &OpeningRequest,
        policy: &P,
    ) -> Result<AccountId> {
        match self {
            Self::Local { core, .. } => core.prepare_opening(request, policy).await,
            Self::Remote(client) => {
                let body = OpeningCommand {
                    request: request.clone(),
                    evidence: policy.validate(request).await?,
                };
                let account: AccountRef = client
                    .post(Service::Ledger, "/internal/v1/ledger/openings", None, &body)
                    .await?;
                Ok(account.account_id)
            }
        }
    }

    /// Activates the staged account behind current, independent gates.
    pub async fn activate<P: OpeningPolicy>(
        &self,
        account: AccountId,
        request: &OpeningRequest,
        policy: &P,
    ) -> Result<()> {
        match self {
            Self::Local { core, .. } => core.activate(account, request, policy).await,
            Self::Remote(client) => {
                let body = OpeningCommand {
                    request: request.clone(),
                    evidence: policy.validate(request).await?,
                };
                let path = format!("/internal/v1/ledger/accounts/{account}/activation");
                let activated: AccountRef =
                    client.post(Service::Ledger, &path, None, &body).await?;
                ensure!(activated.account_id == account, "Activation scope changed");
                Ok(())
            }
        }
    }

    /// Who may act on the account, for controls' decision.
    pub async fn authority(&self, account: AccountId, action: Action) -> Result<ResourceAuthority> {
        match self {
            Self::Local { core, .. } => core.authority(account, action).await,
            Self::Remote(client) => {
                let path = format!(
                    "/internal/v1/ledger/accounts/{account}/authority?action={}",
                    action.code()
                );
                client.get(Service::Ledger, &path, None).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};

    #[tokio::test]
    async fn presented_evidence_must_bind_the_request() {
        let request = OpeningRequest {
            application_id: Uuid::new_v4(),
            party_id: PartyId::new(),
            product_version_id: Uuid::new_v4(),
            acceptance_id: Uuid::new_v4(),
        };
        let evidence = ActivationEvidence {
            application_id: request.application_id,
            party_id: request.party_id,
            product_version_id: request.product_version_id,
            acceptance_id: request.acceptance_id,
            controls_revision: "r1".into(),
            expires_at: Utc::now() + Duration::minutes(5),
        };
        let presented = PresentedEvidence(evidence.clone());
        assert_eq!(
            presented
                .validate(&request)
                .await
                .unwrap()
                .controls_revision,
            "r1"
        );
        let other = OpeningRequest {
            acceptance_id: Uuid::new_v4(),
            ..request.clone()
        };
        assert!(presented.validate(&other).await.is_err());
        // The command round-trips as the internal API carries it.
        let command = OpeningCommand { request, evidence };
        let back: OpeningCommand =
            serde_json::from_value(serde_json::to_value(&command).unwrap()).unwrap();
        assert_eq!(back.evidence.acceptance_id, command.request.acceptance_id);
    }
}
