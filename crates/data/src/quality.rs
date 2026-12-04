//! The owners' facts data's quality checks compare with its own projections (ADR 0003, P5 step 5E).
//!
//! The ledger reports customer-account journal batches, which candidate accounts are registered and the source of a
//! projection repair; payments reports open submissions and reconciliation breaks; every service reports its
//! modules' outbox backlog (`bank_platform::facts`). Each is read in process where this process runs the owner and
//! through the owner's internal API otherwise. A fact that cannot be read fails the scan; none is assumed.
use anyhow::Result;
use bank_core::{Core, reads::LedgerReads};
use bank_identity::internal::ServiceClient;
use bank_platform::{database::Module, service::Service};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Clone)]
enum Payments {
    Local(PgPool),
    Remote(ServiceClient),
}

#[derive(Clone)]
enum Outbox {
    /// Explicit module pools (tests and tools).
    Pools(Vec<(Module, PgPool)>),
    /// Every domain service: in process where this process runs it, otherwise its operations facts endpoint.
    Services(Service, ServiceClient),
}

#[derive(Clone)]
pub struct QualitySources {
    ledger: LedgerReads,
    payments: Payments,
    outbox: Outbox,
}

impl QualitySources {
    pub async fn new(service: Service) -> Result<Self> {
        let client = ServiceClient::new()?;
        Ok(Self {
            ledger: LedgerReads::new(service).await?,
            payments: if service.may_use(Module::Payments) {
                Payments::Local(Module::Payments.connect().await?)
            } else {
                Payments::Remote(client.clone())
            },
            outbox: Outbox::Services(service, client),
        })
    }

    /// In process from explicit pools: the ledger, payments and the modules whose outboxes are watched.
    pub fn local(core: Core, payments: PgPool, modules: Vec<(Module, PgPool)>) -> Self {
        Self {
            ledger: LedgerReads::Local(core),
            payments: Payments::Local(payments),
            outbox: Outbox::Pools(modules),
        }
    }

    /// The ledger's facts for `data.quality_candidates()`.
    pub async fn ledger(&self, candidates: &Value) -> Result<Value> {
        let since = candidates["since"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Quality window required"))?;
        let accounts: Vec<Uuid> = serde_json::from_value(candidates["accounts"].clone())?;
        self.ledger.quality_facts(since, &accounts).await
    }

    async fn payments(&self) -> Result<Value> {
        match &self.payments {
            Payments::Local(pool) => Ok(sqlx::query_scalar("SELECT payments.quality_facts()")
                .fetch_one(pool)
                .await?),
            Payments::Remote(client) => {
                client
                    .get(
                        Service::Payments,
                        "/internal/v1/payments/quality-facts",
                        None,
                    )
                    .await
            }
        }
    }

    async fn outbox(&self) -> Result<Value> {
        let mut facts = json!({});
        match &self.outbox {
            Outbox::Pools(modules) => {
                for (module, pool) in modules {
                    let part = bank_platform::facts::module_facts(pool, *module).await?;
                    bank_platform::facts::merge(&mut facts, part);
                }
            }
            Outbox::Services(service, client) => {
                for owner in Service::DOMAIN {
                    let part = if service.runs(owner) {
                        bank_platform::facts::service_facts(owner).await?
                    } else {
                        let path = format!("/internal/v1/{}/operations/facts", owner.name());
                        client.get(owner, &path, None).await?
                    };
                    bank_platform::facts::merge(&mut facts, part);
                }
            }
        }
        Ok(facts["outbox"].take())
    }

    /// `{"ledger", "payments", "outbox"}` for `data.quality_scan(facts)`.
    pub async fn facts(&self, candidates: &Value) -> Result<Value> {
        Ok(json!({
            "ledger": self.ledger(candidates).await?,
            "payments": self.payments().await?,
            "outbox": self.outbox().await?,
        }))
    }

    /// The ledger's entries and durable event for a batch, for `data.repair_projection`.
    pub async fn repair_source(&self, batch: Uuid) -> Result<Value> {
        self.ledger.journal_repair_source(batch).await
    }
}
