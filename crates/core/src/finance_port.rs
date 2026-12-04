//! What finance asks of the ledger (P5 step 7D, ADR 0003): the immutable sources it reconciles and reports from
//! (`FinanceRecords`), periodic policies, accrual bases and activations, and correction and liquidity bookings. In
//! process where this process may hold the ledger's role, otherwise through the ledger's internal API
//! (`/internal/v1/ledger/finance/...`).
//!
//! The ledger keeps its own gates: commands that act for someone (publication, capture, activation, posting,
//! correction) carry the acting staff member or the activation's recorded actor, and the ledger asks controls itself,
//! exactly as in process. Finance never holds controls' role for them.
//!
//! The ledger's typed refusals reach finance's routes with the status the public routes give them (`status`): a
//! conflict is 409 and invalid input 422 whether the call ran in process or over the API.
use crate::{
    Core,
    accruals::{
        PeriodicConflict, PeriodicInputError, PeriodicPolicy, PublishedPolicy,
        basis::{BasisArchive, BasisConflict, BasisInput, BasisInputError, BasisLimit},
        execution::{ActivationDetails, ActivationReceipt, PeriodReceipt},
    },
    consent_facts::ConsentFacts,
    corrections::{
        CorrectionConflict, CorrectionDetails, CorrectionInputError, CorrectionReceipt,
        CorrectionSource,
    },
    credit_accounting::CreditAccountingSnapshot,
    finance::{FinanceRecords, FinancialBatch},
    finance_snapshot::{FinancialSnapshot, PositionSnapshot, ReportRange, SnapshotLimitExceeded},
    payment_accounting::PaymentAccountingSnapshot,
};
use anyhow::Result;
use bank_controls::entitlements::Entitlements;
use bank_identity::internal::ServiceClient;
use bank_platform::{
    database::Module,
    domain::ActorContext,
    remote::{classify, status_of},
    service::Service,
};
use chrono::NaiveDate;
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Clone)]
pub enum FinanceLedger {
    Local {
        core: Core,
        controls: Entitlements,
        /// Documents' consent facts for periodic activations (P5 step 9C).
        consents: ConsentFacts,
    },
    Remote(ServiceClient),
}

/// The status a ledger refusal maps to on finance's routes and the ledger's internal API alike.
pub fn status(error: &anyhow::Error) -> u16 {
    if let Some(status) = status_of(error) {
        return status;
    }
    if error.downcast_ref::<BasisConflict>().is_some()
        || error.downcast_ref::<CorrectionConflict>().is_some()
        || error.downcast_ref::<PeriodicConflict>().is_some()
    {
        return 409;
    }
    if error.downcast_ref::<BasisInputError>().is_some()
        || error.downcast_ref::<BasisLimit>().is_some()
        || error.downcast_ref::<CorrectionInputError>().is_some()
        || error.downcast_ref::<PeriodicInputError>().is_some()
        || error.downcast_ref::<SnapshotLimitExceeded>().is_some()
    {
        return 422;
    }
    match error.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::Database(d))
            if matches!(d.code().as_deref(), Some("P5501" | "P5401")) =>
        {
            422
        }
        _ => classify(error),
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountingRequest {
    pub range: ReportRange,
    pub batches: Vec<Uuid>,
    pub ids: Vec<Uuid>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ids {
    pub ids: Vec<Uuid>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyAnswer {
    pub policy: Option<PublishedPolicy>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BasisCapture {
    pub key: Uuid,
    pub input: BasisInput,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivationStop {
    pub reason: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeriodAnswer {
    pub period: Option<PeriodReceipt>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DueAnswer {
    pub due: Option<NaiveDate>,
}

/// An activation still running, with the actor it was activated by (its periods post as that actor).
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActiveActivation {
    pub id: Uuid,
    pub actor: ActorContext,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Corrected {
    pub corrected: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReceiptAnswer {
    pub receipt: Option<CorrectionReceipt>,
}

/// An activation and the chart versions finance presents with it (P5 step 9C).
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivationCommand {
    pub details: ActivationDetails,
    pub charts: Value,
}

/// A period posting's chart versions, which finance presents (P5 step 9C).
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeriodPosting {
    pub charts: Value,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiquidityBooking {
    pub details: Value,
    pub digest: String,
    pub maker: Uuid,
    pub checker: Uuid,
    /// Finance's approval of the action and its policy limits (finance's `liquidity_action_command`).
    pub approval: Value,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiquidityBooked {
    pub batch_id: Uuid,
    pub created: bool,
}

const BASE: &str = "/internal/v1/ledger/finance";

fn not_found(error: &anyhow::Error) -> bool {
    status_of(error) == Some(404)
        || matches!(error.downcast_ref::<sqlx::Error>(), Some(sqlx::Error::Database(d)) if d.code().as_deref() == Some("P0002"))
}

impl FinanceLedger {
    pub async fn new(service: Service) -> Result<Self> {
        Ok(if service.may_use(Module::Core) {
            Self::Local {
                core: Core::new(Module::Core.connect().await?),
                controls: Entitlements::new(Module::Controls.connect().await?),
                consents: ConsentFacts::new(service).await?,
            }
        } else {
            Self::Remote(ServiceClient::new()?)
        })
    }

    async fn get<T: serde::de::DeserializeOwned>(client: &ServiceClient, path: &str) -> Result<T> {
        client
            .get(Service::Ledger, &format!("{BASE}{path}"), None)
            .await
    }

    async fn post<T: serde::de::DeserializeOwned, B: Serialize>(
        client: &ServiceClient,
        path: &str,
        actor: Option<&ActorContext>,
        body: &B,
    ) -> Result<T> {
        client
            .post(Service::Ledger, &format!("{BASE}{path}"), actor, body)
            .await
    }

    // ----- periodic policies -----

    pub async fn policy(&self, id: Uuid) -> Result<Option<PublishedPolicy>> {
        match self {
            Self::Local { core, .. } => core.periodic_policies().get(id).await,
            Self::Remote(client) => {
                let answer: PolicyAnswer =
                    Self::get(client, &format!("/periodic-policies/{id}")).await?;
                Ok(answer.policy)
            }
        }
    }

    /// Publishes the approved policy proposal `proposal`; the ledger checks the approval with controls.
    pub async fn publish_policy(
        &self,
        actor: &ActorContext,
        proposal: Uuid,
        policy: &PeriodicPolicy,
    ) -> Result<PublishedPolicy> {
        match self {
            Self::Local { core, controls, .. } => {
                core.periodic_policies()
                    .publish(controls, actor, proposal, policy)
                    .await
            }
            Self::Remote(client) => {
                let path = format!("/periodic-policies/{proposal}/publication");
                Self::post(client, &path, Some(actor), policy).await
            }
        }
    }

    /// Checks a draft policy against its product.
    pub async fn validate_policy(&self, policy: &PeriodicPolicy) -> Result<()> {
        match self {
            Self::Local { core, .. } => core.periodic_policies().validate_product(policy).await,
            Self::Remote(client) => {
                Self::post(client, "/periodic-policies/validation", None, policy).await
            }
        }
    }

    // ----- accrual bases -----

    pub async fn capture_basis(
        &self,
        actor: &ActorContext,
        key: Uuid,
        input: &BasisInput,
    ) -> Result<BasisArchive> {
        match self {
            Self::Local { core, controls, .. } => {
                core.periodic_bases()
                    .capture(controls, actor, key, input)
                    .await
            }
            Self::Remote(client) => {
                let body = BasisCapture {
                    key,
                    input: input.clone(),
                };
                Self::post(client, "/periodic-bases", Some(actor), &body).await
            }
        }
    }

    pub async fn basis(&self, id: Uuid) -> Result<BasisArchive> {
        match self {
            Self::Local { core, .. } => core.periodic_bases().get(id).await,
            Self::Remote(client) => Self::get(client, &format!("/periodic-bases/{id}")).await,
        }
    }

    /// The latest bases, optionally for one policy and/or account.
    pub async fn basis_ids(
        &self,
        policy: Option<Uuid>,
        account: Option<Uuid>,
    ) -> Result<Vec<Uuid>> {
        match self {
            Self::Local { core, .. } => core.periodic_bases().ids(policy, account).await,
            Self::Remote(client) => {
                let mut query = vec![];
                if let Some(policy) = policy {
                    query.push(format!("policyId={policy}"));
                }
                if let Some(account) = account {
                    query.push(format!("accountId={account}"));
                }
                let ids: Ids =
                    Self::get(client, &format!("/periodic-bases?{}", query.join("&"))).await?;
                Ok(ids.ids)
            }
        }
    }

    pub async fn basis_audit_ids(&self, after: Uuid) -> Result<Vec<Uuid>> {
        match self {
            Self::Local { core, .. } => core.periodic_bases().audit_ids(after).await,
            Self::Remote(client) => {
                let ids: Ids =
                    Self::get(client, &format!("/periodic-basis-audit?after={after}")).await?;
                Ok(ids.ids)
            }
        }
    }

    // ----- periodic activations -----

    /// The enrollment consent an activation would rest on.
    pub async fn consent_source(&self, consent: Uuid) -> Result<Value> {
        match self {
            Self::Local { core, consents, .. } => {
                core.periodic_commands().source(consents, consent).await
            }
            Self::Remote(client) => {
                Self::get(client, &format!("/periodic-consents/{consent}")).await
            }
        }
    }

    /// The activation's receipt, or `None` when the ledger has not activated it.
    pub async fn activation(&self, id: Uuid) -> Result<Option<ActivationReceipt>> {
        let found = match self {
            Self::Local { core, .. } => core.periodic_commands().activation(id).await,
            Self::Remote(client) => Self::get(client, &format!("/periodic-activations/{id}")).await,
        };
        match found {
            Ok(receipt) => Ok(Some(receipt)),
            Err(error) if not_found(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Activates the approved enrollment. `charts` are finance's chart versions, which finance presents.
    pub async fn activate(
        &self,
        actor: &ActorContext,
        details: &ActivationDetails,
        charts: &Value,
    ) -> Result<ActivationReceipt> {
        match self {
            Self::Local {
                core,
                controls,
                consents,
            } => {
                core.periodic_commands()
                    .activate(controls, consents, actor, details, charts)
                    .await
            }
            Self::Remote(client) => {
                let body = ActivationCommand {
                    details: details.clone(),
                    charts: charts.clone(),
                };
                Self::post(client, "/periodic-activations", Some(actor), &body).await
            }
        }
    }

    pub async fn stop_activation(
        &self,
        actor: &ActorContext,
        id: Uuid,
        reason: &str,
    ) -> Result<ActivationReceipt> {
        match self {
            Self::Local { core, controls, .. } => {
                core.periodic_commands()
                    .stop(controls, actor, id, reason)
                    .await
            }
            Self::Remote(client) => {
                let path = format!("/periodic-activations/{id}/stop");
                let body = ActivationStop {
                    reason: reason.into(),
                };
                Self::post(client, &path, Some(actor), &body).await
            }
        }
    }

    pub async fn period(
        &self,
        activation: Uuid,
        start: NaiveDate,
    ) -> Result<Option<PeriodReceipt>> {
        match self {
            Self::Local { core, .. } => core.periodic_commands().period(activation, start).await,
            Self::Remote(client) => {
                let path = format!("/periodic-activations/{activation}/periods/{start}");
                let answer: PeriodAnswer = Self::get(client, &path).await?;
                Ok(answer.period)
            }
        }
    }

    pub async fn next_due(&self, activation: Uuid) -> Result<Option<NaiveDate>> {
        match self {
            Self::Local { core, .. } => core.periodic_commands().next_due(activation).await,
            Self::Remote(client) => {
                let path = format!("/periodic-activations/{activation}/next-due");
                let answer: DueAnswer = Self::get(client, &path).await?;
                Ok(answer.due)
            }
        }
    }

    /// Posts the activation's period starting `start`, acting as `actor` (the activation's recorded actor).
    /// Posts the activation's period starting `start`, acting as `actor` (the activation's recorded actor). `charts`
    /// are finance's chart versions, which finance presents.
    pub async fn post_period(
        &self,
        actor: &ActorContext,
        activation: Uuid,
        start: NaiveDate,
        charts: &Value,
    ) -> Result<PeriodReceipt> {
        match self {
            Self::Local { core, controls, .. } => {
                core.periodic_commands()
                    .post(controls, actor, activation, start, charts)
                    .await
            }
            Self::Remote(client) => {
                let path = format!("/periodic-activations/{activation}/periods/{start}");
                let body = PeriodPosting {
                    charts: charts.clone(),
                };
                Self::post(client, &path, Some(actor), &body).await
            }
        }
    }

    /// The next page of running activations after `after`.
    pub async fn active_page(&self, after: Uuid) -> Result<Vec<(Uuid, ActorContext)>> {
        match self {
            Self::Local { core, .. } => core.periodic_commands().active_page(after).await,
            Self::Remote(client) => {
                let page: Vec<ActiveActivation> =
                    Self::get(client, &format!("/periodic-activations?after={after}")).await?;
                Ok(page.into_iter().map(|a| (a.id, a.actor)).collect())
            }
        }
    }

    // ----- corrections and liquidity bookings -----

    pub async fn correction_source(&self, batch: Uuid) -> Result<CorrectionSource> {
        match self {
            Self::Local { core, .. } => core.finance_corrections().source(batch).await,
            Self::Remote(client) => {
                Self::get(client, &format!("/correction-sources/{batch}")).await
            }
        }
    }

    /// Whether batch `batch` already has a correction.
    pub async fn corrected(&self, batch: Uuid) -> Result<bool> {
        match self {
            Self::Local { core, .. } => core.finance_corrections().corrected(batch).await,
            Self::Remote(client) => {
                let answer: Corrected =
                    Self::get(client, &format!("/correction-sources/{batch}/corrected")).await?;
                Ok(answer.corrected)
            }
        }
    }

    /// The ledger's receipt for correction `execution` of exactly these details, if it booked it.
    pub async fn correction_receipt(
        &self,
        execution: Uuid,
        details: &CorrectionDetails,
    ) -> Result<Option<CorrectionReceipt>> {
        match self {
            Self::Local { core, .. } => {
                core.finance_corrections().receipt(execution, details).await
            }
            Self::Remote(client) => {
                let path = format!("/corrections/{execution}/receipt");
                let answer: ReceiptAnswer = Self::post(client, &path, None, details).await?;
                Ok(answer.receipt)
            }
        }
    }

    /// Books the approved correction proposal `proposal`; the ledger checks the approval with controls.
    pub async fn execute_correction(
        &self,
        actor: &ActorContext,
        proposal: Uuid,
        details: &CorrectionDetails,
    ) -> Result<CorrectionReceipt> {
        match self {
            Self::Local { core, controls, .. } => {
                core.finance_corrections()
                    .execute(controls, actor, proposal, details)
                    .await
            }
            Self::Remote(client) => {
                Self::post(
                    client,
                    &format!("/corrections/{proposal}"),
                    Some(actor),
                    details,
                )
                .await
            }
        }
    }

    /// Books an approved liquidity action; replays return the same batch with `created` false. `approval` is finance's
    /// approval of the action and its policy limits, which the ledger re-checks.
    pub async fn execute_liquidity_action(
        &self,
        details: &Value,
        digest: &str,
        maker: Uuid,
        checker: Uuid,
        approval: &Value,
    ) -> Result<(Uuid, bool)> {
        match self {
            Self::Local { core, controls, .. } => {
                core.finance_corrections()
                    .execute_liquidity_action(
                        &bank_controls::authority::Authority::Local(controls.clone()),
                        details,
                        digest,
                        maker,
                        checker,
                        approval,
                    )
                    .await
            }
            Self::Remote(client) => {
                let body = LiquidityBooking {
                    details: details.clone(),
                    digest: digest.into(),
                    maker,
                    checker,
                    approval: approval.clone(),
                };
                let booked: LiquidityBooked =
                    Self::post(client, "/liquidity-actions", None, &body).await?;
                Ok((booked.batch_id, booked.created))
            }
        }
    }
}

impl FinanceRecords for FinanceLedger {
    fn credit_accounting<'a>(
        &'a self,
        range: ReportRange,
        batches: &'a [Uuid],
        ids: &'a [Uuid],
    ) -> BoxFuture<'a, Result<CreditAccountingSnapshot>> {
        Box::pin(async move {
            match self {
                Self::Local { core, .. } => core.credit_accounting(range, batches, ids).await,
                Self::Remote(client) => {
                    let body = AccountingRequest {
                        range,
                        batches: batches.to_vec(),
                        ids: ids.to_vec(),
                    };
                    Self::post(client, "/credit-accounting", None, &body).await
                }
            }
        })
    }

    fn payment_accounting<'a>(
        &'a self,
        range: ReportRange,
        batches: &'a [Uuid],
        operations: &'a [Uuid],
    ) -> BoxFuture<'a, Result<PaymentAccountingSnapshot>> {
        Box::pin(async move {
            match self {
                Self::Local { core, .. } => {
                    core.payment_accounting(range, batches, operations).await
                }
                Self::Remote(client) => {
                    let body = AccountingRequest {
                        range,
                        batches: batches.to_vec(),
                        ids: operations.to_vec(),
                    };
                    Self::post(client, "/payment-accounting", None, &body).await
                }
            }
        })
    }

    fn batch_ids<'a>(&'a self, after: Uuid) -> BoxFuture<'a, Result<Vec<Uuid>>> {
        Box::pin(async move {
            match self {
                Self::Local { core, .. } => FinanceRecords::batch_ids(core, after).await,
                Self::Remote(client) => {
                    let ids: Ids = Self::get(client, &format!("/batches?after={after}")).await?;
                    Ok(ids.ids)
                }
            }
        })
    }

    fn financial_batch<'a>(&'a self, id: Uuid) -> BoxFuture<'a, Result<FinancialBatch>> {
        Box::pin(async move {
            match self {
                Self::Local { core, .. } => FinanceRecords::financial_batch(core, id).await,
                Self::Remote(client) => Self::get(client, &format!("/batches/{id}")).await,
            }
        })
    }

    fn snapshot<'a>(&'a self, range: ReportRange) -> BoxFuture<'a, Result<FinancialSnapshot>> {
        Box::pin(async move {
            match self {
                Self::Local { core, .. } => FinanceRecords::snapshot(core, range).await,
                Self::Remote(client) => Self::post(client, "/snapshot", None, &range).await,
            }
        })
    }

    fn positions<'a>(&'a self) -> BoxFuture<'a, Result<PositionSnapshot>> {
        Box::pin(async move {
            match self {
                Self::Local { core, .. } => FinanceRecords::positions(core).await,
                Self::Remote(client) => Self::get(client, "/positions").await,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bank_platform::remote::RemoteStatus;

    #[test]
    fn typed_refusals_keep_their_status_over_the_api() {
        assert_eq!(status(&anyhow::Error::new(CorrectionConflict)), 409);
        assert_eq!(status(&anyhow::Error::new(PeriodicConflict)), 409);
        assert_eq!(status(&anyhow::Error::new(BasisLimit)), 422);
        assert_eq!(status(&anyhow::Error::new(SnapshotLimitExceeded)), 422);
        let remote = anyhow::Error::new(RemoteStatus {
            service: "ledger",
            status: 422,
        });
        assert_eq!(status(&remote), 422);
        assert!(not_found(&anyhow::Error::new(RemoteStatus {
            service: "ledger",
            status: 404,
        })));
        assert_eq!(status(&anyhow::anyhow!("refused")), 403);
    }
}
