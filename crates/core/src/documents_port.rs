//! What documents asks of the ledger for periodic offers, enrollments and preview reviews (P5 step 9D, ADR 0003): the
//! account's authority and periodic facts (product, state, blocks, current owners and the ledger's periodic clock), a
//! published policy, the preview material for an account and policy, a consent's activation, and blocking a consent's
//! activation before documents records its withdrawal. In process where this process may hold the ledger's role,
//! otherwise through the ledger's internal API (`/internal/v1/ledger/...`). Both return the same JSON.
use crate::{Core, accruals::PublishedPolicy, finance_port::PolicyAnswer};
use anyhow::Result;
use bank_controls::entitlements::{Action, ResourceAuthority};
use bank_identity::internal::ServiceClient;
use bank_platform::{database::Module, domain::AccountId, service::Service};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Clone)]
pub enum DocumentsLedger {
    Local(Core),
    Remote(ServiceClient),
}

impl From<Core> for DocumentsLedger {
    fn from(core: Core) -> Self {
        Self::Local(core)
    }
}

/// The ledger's preview material for an account and policy.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DisclosureAnswer {
    pub material: Value,
}

const BASE: &str = "/internal/v1/ledger";

impl Core {
    /// `core.periodic_account_facts`: product, state, kind, blocks, current owners and the periodic clock.
    pub async fn periodic_account_facts(&self, account: AccountId) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT core.periodic_account_facts($1)")
            .bind(account.0)
            .fetch_one(&self.pool)
            .await?)
    }
    /// `{"consentId", "activation": receipt | null}`.
    pub async fn periodic_consent_activation(&self, consent: Uuid) -> Result<Value> {
        Ok(
            sqlx::query_scalar("SELECT core.periodic_consent_activation($1)")
                .bind(consent)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    /// The approved preview material of `policy` for `account` (the policy must be for the account's product).
    pub async fn periodic_disclosure_material(
        &self,
        account: AccountId,
        policy: Uuid,
    ) -> Result<Value> {
        Ok(
            sqlx::query_scalar("SELECT core.periodic_disclosure_material_v1($1,$2)")
                .bind(account.0)
                .bind(policy)
                .fetch_one(&self.pool)
                .await?,
        )
    }
}

impl DocumentsLedger {
    pub async fn new(service: Service) -> Result<Self> {
        Ok(if service.may_use(Module::Core) {
            Self::Local(Core::new(Module::Core.connect().await?))
        } else {
            Self::Remote(ServiceClient::new()?)
        })
    }

    /// The account's authority for `action`, which controls checks the actor against.
    pub async fn authority(&self, account: AccountId, action: Action) -> Result<ResourceAuthority> {
        match self {
            Self::Local(core) => core.authority(account, action).await,
            Self::Remote(client) => {
                let path = format!(
                    "{BASE}/accounts/{account}/authority?action={}",
                    action.code()
                );
                client.get(Service::Ledger, &path, None).await
            }
        }
    }

    pub async fn account(&self, account: AccountId) -> Result<Value> {
        match self {
            Self::Local(core) => core.periodic_account_facts(account).await,
            Self::Remote(client) => {
                let path = format!("{BASE}/periodic-accounts/{account}");
                client.get(Service::Ledger, &path, None).await
            }
        }
    }

    pub async fn policy(&self, id: Uuid) -> Result<Option<PublishedPolicy>> {
        match self {
            Self::Local(core) => core.periodic_policies().get(id).await,
            Self::Remote(client) => {
                let path = format!("{BASE}/finance/periodic-policies/{id}");
                let answer: PolicyAnswer = client.get(Service::Ledger, &path, None).await?;
                anyhow::ensure!(
                    answer.policy.as_ref().is_none_or(|p| p.policy.id == id),
                    "Policy scope changed"
                );
                Ok(answer.policy)
            }
        }
    }

    pub async fn disclosure(&self, account: AccountId, policy: Uuid) -> Result<Value> {
        match self {
            Self::Local(core) => core.periodic_disclosure_material(account, policy).await,
            Self::Remote(client) => {
                let path = format!("{BASE}/periodic-accounts/{account}/disclosures/{policy}");
                let answer: DisclosureAnswer = client.get(Service::Ledger, &path, None).await?;
                Ok(answer.material)
            }
        }
    }

    /// `{"consentId", "activation": receipt | null}`.
    pub async fn activation(&self, consent: Uuid) -> Result<Value> {
        let answer = match self {
            Self::Local(core) => core.periodic_consent_activation(consent).await?,
            Self::Remote(client) => {
                let path = format!("{BASE}/periodic-consents/{consent}/activation");
                client.get(Service::Ledger, &path, None).await?
            }
        };
        anyhow::ensure!(
            answer["consentId"] == Value::String(consent.to_string()),
            "Activation scope changed"
        );
        Ok(answer)
    }

    /// Blocks the consent's activation (refused once it is activated), given documents' facts of the consent.
    pub async fn block(&self, consent: Uuid, facts: &Value) -> Result<()> {
        match self {
            Self::Local(core) => core.periodic_commands().block(facts).await,
            Self::Remote(client) => {
                let path = format!("{BASE}/periodic-consents/{consent}/withdrawal-block");
                client
                    .post::<(), _>(Service::Ledger, &path, None, facts)
                    .await
            }
        }
    }
}
