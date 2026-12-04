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
use bank_controls::entitlements::Entitlements;
use bank_core::{Core, finance::FinanceRecords};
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
    pub periodic: bank_core::accruals::PolicyRegistry,
    pub bases: bank_core::accruals::basis::BasisRecords,
    pub periodic_commands: bank_core::accruals::execution::PeriodicCommands,
    pub corrections: bank_core::corrections::CorrectionCommands,
    pub payments: bank_payments::finance::FinanceReader,
    /// Only for the ledger's own calls that still take controls in process (basis capture, periodic publication and
    /// activation, correction execution); P5 step 7D replaces them with the ledger port.
    pub controls: Entitlements,
    /// What finance itself asks of controls: people, staff access, change proposals and approvals, its cases.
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
    Ok(Arc::new(Finance {
        pool: Module::Finance.connect().await?,
        core: Arc::new(Core::new(Module::Core.connect().await?)),
        periodic: Core::new(Module::Core.connect().await?).periodic_policies(),
        bases: Core::new(Module::Core.connect().await?).periodic_bases(),
        periodic_commands: Core::new(Module::Core.connect().await?).periodic_commands(),
        corrections: Core::new(Module::Core.connect().await?).finance_corrections(),
        payments: bank_payments::finance::FinanceReader::new(Module::Payments.connect().await?),
        controls: Entitlements::new(Module::Controls.connect().await?),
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
