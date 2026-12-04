//! What other services read from the ledger (ADR 0003, P5): the facts statements need and the journal batches
//! monitoring records, and the journal batches and account descriptors data's projections read. In process where this process may hold the ledger's role, otherwise through the ledger's
//! internal API (`/internal/v1/ledger/...`). Both return the same JSON.
use crate::{
    Core,
    inquiry::{AccountDescriptor, ContactFact, JournalBatch},
};
use anyhow::Result;
use bank_identity::internal::ServiceClient;
use bank_platform::domain::{AccountId, PartyId};
use bank_platform::{database::Module, service::Service};
use chrono::NaiveDate;
use futures_util::future::BoxFuture;
use serde_json::Value;
use uuid::Uuid;

impl Core {
    /// `{"asOfDate", "accounts": {"<id>": periodic activations with their finalization watermark}}`.
    pub async fn periodic_status(&self, accounts: &[Uuid]) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT core.periodic_status($1)")
            .bind(accounts)
            .fetch_one(&self.pool)
            .await?)
    }
    /// The periodic status and exact journal snapshot of one account-month, read after in-flight postings committed.
    pub async fn statement_source(&self, account: Uuid, period_start: NaiveDate) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT core.statement_source($1,$2)")
            .bind(account)
            .bind(period_start)
            .fetch_one(&self.pool)
            .await?)
    }
    /// The statement cycle's month and the accounts still awaiting periodic finalization for it.
    pub async fn statement_cycle(&self) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT core.statement_cycle()")
            .fetch_one(&self.pool)
            .await?)
    }
    /// Customer-account journal batches since `since` (oldest first, bounded) and which of `accounts` are
    /// registered: what data's quality checks compare with its projections (P5 step 5E).
    pub async fn quality_facts(&self, since: &str, accounts: &[Uuid]) -> Result<Value> {
        Ok(
            sqlx::query_scalar("SELECT core.quality_facts($1::timestamptz,$2)")
                .bind(since)
                .bind(accounts)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    /// A posted batch's entries and its durable event, from which data repairs its projection.
    pub async fn journal_repair_source(&self, batch: Uuid) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT core.journal_repair_source($1)")
            .bind(batch)
            .fetch_one(&self.pool)
            .await?)
    }
    /// Entries, credits and debits of the journal for a business window: the control totals of data's warehouse
    /// snapshots (P5 step 5G).
    pub async fn journal_totals(&self, from: NaiveDate, to: NaiveDate) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT core.journal_totals($1,$2)")
            .bind(from)
            .bind(to)
            .fetch_one(&self.pool)
            .await?)
    }
    /// Who owns an account and when it opened.
    pub async fn account_registration(&self, account: Uuid) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT core.account_registration($1)")
            .bind(account)
            .fetch_one(&self.pool)
            .await?)
    }
}

#[derive(Clone)]
pub enum LedgerReads {
    Local(Core),
    Remote(ServiceClient),
}

impl LedgerReads {
    pub async fn new(service: Service) -> Result<Self> {
        Ok(if service.may_use(Module::Core) {
            Self::Local(Core::new(Module::Core.connect().await?))
        } else {
            Self::Remote(ServiceClient::new()?)
        })
    }

    async fn get(&self, path: String) -> Result<Value> {
        match self {
            Self::Local(_) => unreachable!("local reads call Core directly"),
            Self::Remote(client) => client.get(Service::Ledger, &path, None).await,
        }
    }

    pub async fn periodic_status(&self, accounts: &[Uuid]) -> Result<Value> {
        match self {
            Self::Local(core) => core.periodic_status(accounts).await,
            Self::Remote(_) => {
                let list = accounts
                    .iter()
                    .map(Uuid::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                self.get(format!(
                    "/internal/v1/ledger/periodic-status?accounts={list}"
                ))
                .await
            }
        }
    }

    pub async fn statement_source(&self, account: Uuid, period_start: NaiveDate) -> Result<Value> {
        match self {
            Self::Local(core) => core.statement_source(account, period_start).await,
            Self::Remote(_) => {
                self.get(format!(
                    "/internal/v1/ledger/accounts/{account}/statement-source?periodStart={period_start}"
                ))
                .await
            }
        }
    }

    pub async fn statement_cycle(&self) -> Result<Value> {
        match self {
            Self::Local(core) => core.statement_cycle().await,
            Self::Remote(_) => self.get("/internal/v1/ledger/statement-cycle".into()).await,
        }
    }

    pub async fn account_registration(&self, account: Uuid) -> Result<Value> {
        match self {
            Self::Local(core) => core.account_registration(account).await,
            Self::Remote(_) => {
                self.get(format!(
                    "/internal/v1/ledger/accounts/{account}/registration"
                ))
                .await
            }
        }
    }

    pub async fn quality_facts(&self, since: &str, accounts: &[Uuid]) -> Result<Value> {
        match self {
            Self::Local(core) => core.quality_facts(since, accounts).await,
            Self::Remote(client) => {
                let list = accounts
                    .iter()
                    .map(Uuid::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                // An RFC 3339 instant: only '+' needs escaping in a query.
                let since = since.replace('+', "%2B");
                let path =
                    format!("/internal/v1/ledger/quality-facts?since={since}&accounts={list}");
                client.get(Service::Ledger, &path, None).await
            }
        }
    }

    pub async fn journal_repair_source(&self, batch: Uuid) -> Result<Value> {
        match self {
            Self::Local(core) => core.journal_repair_source(batch).await,
            Self::Remote(_) => {
                self.get(format!(
                    "/internal/v1/ledger/journal-batches/{batch}/repair-source"
                ))
                .await
            }
        }
    }

    pub async fn journal_totals(&self, from: NaiveDate, to: NaiveDate) -> Result<Value> {
        match self {
            Self::Local(core) => core.journal_totals(from, to).await,
            Self::Remote(_) => {
                self.get(format!(
                    "/internal/v1/ledger/journal-totals?from={from}&to={to}"
                ))
                .await
            }
        }
    }

    pub async fn monitoring_batch(&self, id: Uuid) -> Result<Value> {
        match self {
            Self::Local(core) => core.monitoring_batch(id).await,
            Self::Remote(_) => self.get(format!("/internal/v1/ledger/journal/{id}")).await,
        }
    }
}

/// data's projections read immutable journal batches and account descriptors (P5 step 5): the same narrow read
/// capability as in process, through `/internal/v1/ledger/journal-batches/{id}` and `.../accounts/{id}/descriptor`.
impl crate::inquiry::Records for LedgerReads {
    fn journal<'a>(&'a self, id: Uuid) -> BoxFuture<'a, Result<JournalBatch>> {
        Box::pin(async move {
            match self {
                Self::Local(core) => crate::inquiry::Records::journal(core, id).await,
                Self::Remote(client) => {
                    let path = format!("/internal/v1/ledger/journal-batches/{id}");
                    client.get(Service::Ledger, &path, None).await
                }
            }
        })
    }
    fn contact<'a>(&'a self, party: PartyId) -> BoxFuture<'a, Result<Option<ContactFact>>> {
        Box::pin(async move {
            match self {
                Self::Local(core) => crate::inquiry::Records::contact(core, party).await,
                Self::Remote(client) => {
                    let path = format!("/internal/v1/ledger/parties/{}/contact", party.0);
                    client.get(Service::Ledger, &path, None).await
                }
            }
        })
    }
    fn account<'a>(&'a self, id: AccountId) -> BoxFuture<'a, Result<AccountDescriptor>> {
        Box::pin(async move {
            match self {
                Self::Local(core) => crate::inquiry::Records::account(core, id).await,
                Self::Remote(client) => {
                    let path = format!("/internal/v1/ledger/accounts/{}/descriptor", id.0);
                    client.get(Service::Ledger, &path, None).await
                }
            }
        })
    }
}
