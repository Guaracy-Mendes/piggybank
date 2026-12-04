//! Finance observes Core sources, exports GL and coordinates exact approved synthetic funding corrections.
pub mod audit;
pub mod automation;
pub mod basis;
pub mod chart;
pub mod client;
pub mod corrections;
pub mod credit_reconciliation;
pub mod credit_settlement;
mod exports;
pub mod forecasting;
pub mod group_reconciliation;
pub mod liquidity;
pub mod periodic;
pub mod periodic_execution;
pub mod protocol;
pub mod reconciliation;
mod recovery;
pub mod reports;
pub mod revisions;
pub mod settlement;
pub mod settlement_set;
use bank_core::finance::FinanceRecords;
use bank_platform::{
    database::Module,
    domain::{ActorContext, TrustContext},
    operations::Operations,
};
pub use exports::{ExportStatus, Progress};
pub use recovery::RetryCommand;
use sqlx::PgPool;
use std::sync::Arc;

#[derive(Clone)]
pub struct Finance {
    pub pool: PgPool,
    pub core: Arc<dyn FinanceRecords>,
    /// What finance asks of the ledger beyond its immutable sources: periodic policies, bases and activations, and
    /// correction and liquidity bookings (P5 step 7D). In process or through the ledger's internal API.
    pub ledger: bank_core::finance_port::FinanceLedger,
    pub payments: bank_payments::finance::FinanceReader,
    /// What finance itself asks of controls: people, staff access, change proposals, records and approvals, its cases.
    pub authority: bank_controls::authority::Authority,
    /// Outflow history and the warehouse watermark for liquidity forecasting (data's facts, P5 step 7A).
    pub liquidity: bank_data::liquidity::LiquidityFacts,
    /// Controls' audit log, for the finance stream's relay and native receipts (P5 step 7B).
    pub audit: bank_controls::audit::AuditPort,
    pub operations: Operations,
    pub client: client::GlClient,
}
pub(crate) fn service_actor() -> ActorContext {
    ActorContext {
        issuer: "urn:piggybank:finance".into(),
        subject: "gl-export".into(),
        client_id: "bank-worker".into(),
        trust: TrustContext::Service,
        person_id: None,
        represented_party: None,
        roles: vec![],
    }
}
pub async fn local() -> anyhow::Result<Arc<Finance>> {
    let ledger =
        bank_core::finance_port::FinanceLedger::new(bank_platform::service::Service::from_env()?)
            .await?;
    Ok(Arc::new(Finance {
        pool: Module::Finance.connect().await?,
        core: Arc::new(ledger.clone()),
        ledger,
        payments: bank_payments::finance::FinanceReader::connect(
            bank_platform::service::Service::from_env()?,
        )
        .await?,
        authority: bank_controls::authority::Authority::new(
            bank_platform::service::Service::from_env()?,
        )
        .await?,
        liquidity: bank_data::liquidity::LiquidityFacts::new(
            bank_platform::service::Service::from_env()?,
        )
        .await?,
        audit: bank_controls::audit::AuditPort::new(bank_platform::service::Service::from_env()?)
            .await?,
        operations: Operations::new(Module::Platform.connect().await?),
        client: client::GlClient::local()?,
    }))
}
