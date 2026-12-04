//! Internal APIs (ADR 0003, P5 later steps): what an owning service offers decoupled services, under
//! `/internal/v1/<owner>/...`. Contracts: `contracts/openapi/internal/<owner>.openapi.json`.
//!
//! These paths are not in the public contract, so the gateway and api-router never route them. Every handler requires
//! a first-party service token; handlers that act for someone also require the actor the caller built
//! (`IdentityService::internal_actor`). The owner applies the same authorization and invariants as its public routes.
use crate::remote::{partner_beneficiaries, partner_payment};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use bank_adapters::object_store::FilesystemStore;
use bank_controls::{
    authority::Authority,
    checks::Checks,
    entitlements::{Action, Entitlements},
    evidence::EvidenceService,
    governance::ChangeKind,
    ledger_port::{IntentChallenge, StepUpBinding},
    payments_port::{
        ApprovalRequest, ChallengeRequest, PaymentCase, PaymentControls, Ready, StepUpRequest,
        Until, ValidityRequest, payment_status,
    },
    port::{
        Authorization, AuthorizationRequest, CaseRef, CheckOrder, ControlsPort, EvidenceContent,
        EvidenceUpload, GateRequest, PersonLink, SupportCase,
    },
};
use bank_core::{
    Core,
    accruals::PeriodicPolicy,
    corrections::CorrectionDetails,
    finance::FinanceRecords,
    finance_port::{
        AccountingRequest, ActivationCommand, ActivationStop, ActiveActivation, BasisCapture,
        Corrected, DueAnswer, FinanceLedger, Ids, LiquidityBooked, LiquidityBooking, PeriodAnswer,
        PeriodPosting, PolicyAnswer, ReceiptAnswer, status as finance_status,
    },
    finance_snapshot::ReportRange,
    inquiry::HistoryCursor,
    payments::InternalInstruction,
    payments_port::{
        AccountRef as PlAccountRef, BatchRef, Destination, Finalization, Hold, MaybeBatch,
        MaybeCredit, MaybeFinality, MaybeReservation, PaymentLedger, Permitted, Posting,
        PresentedPermit, Readiness, Reference as PlReference, Route, RouteRequest,
        State as PlState, Submission,
    },
    port::{
        AccountRef, ContactResult, LedgerPort, OpeningCommand, PartyLinkRequest, PartyRef,
        PresentedEvidence,
    },
    products::ProductVersion,
    profile::ContactInput,
};
use bank_documents::{Terms, TermsDraft};
use bank_identity::IdentityService;
use bank_payments::finance::LineageRequest;
use bank_platform::authenticity::SignedDocument;
use bank_platform::{
    domain::{AccountId, Money, PartyId},
    remote::classify,
    service::Service,
};
use bank_rails::CreditEvidence;
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

fn failure(error: anyhow::Error) -> Response {
    StatusCode::from_u16(classify(&error))
        .unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
        .into_response()
}

fn reply<T: serde::Serialize>(result: anyhow::Result<T>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => failure(error),
    }
}

fn reply_with<T: serde::Serialize>(
    result: anyhow::Result<T>,
    fail: fn(anyhow::Error) -> Response,
) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => fail(error),
    }
}

/// A refusal answered as payments' public routes answer it (`payment_status`: a domain refusal is 409).
fn payments_refusal(error: anyhow::Error) -> Response {
    StatusCode::from_u16(payment_status(&error))
        .unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
        .into_response()
}

fn done(result: anyhow::Result<()>) -> Response {
    match result {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => failure(error),
    }
}

// ===================== Ledger =====================

type Ledger = Arc<(IdentityService, Core, Authority)>;

pub fn ledger(
    identity: IdentityService,
    core: Core,
    controls: Authority,
    consents: bank_core::consent_facts::ConsentFacts,
) -> Router {
    // What onboarding's journeys ask of the ledger (P5 step 6D): the ledger port, in process behind these endpoints.
    let port = LedgerPort::Local {
        core: core.clone(),
        controls: controls.clone(),
    };
    let journeys = Router::new()
        .route("/internal/v1/ledger/profile", get(ledger_profile))
        .route(
            "/internal/v1/ledger/contact-changes/{id}",
            get(contact_result),
        )
        .route(
            "/internal/v1/ledger/contact-changes/{id}",
            post(apply_contact),
        )
        .route("/internal/v1/ledger/parties", post(party_link))
        .route("/internal/v1/ledger/openings", post(opening))
        .route(
            "/internal/v1/ledger/accounts/{id}/activation",
            post(activation),
        )
        .with_state(Arc::new((identity.clone(), port)));
    Router::new()
        .route(
            "/internal/v1/ledger/people/{person}/accounts",
            get(accounts),
        )
        .route(
            "/internal/v1/ledger/accounts/{id}/authority",
            get(authority),
        )
        .route(
            "/internal/v1/ledger/periodic-accounts/{id}",
            get(periodic_account),
        )
        .route(
            "/internal/v1/ledger/periodic-accounts/{id}/disclosures/{policy}",
            get(periodic_disclosure),
        )
        .route(
            "/internal/v1/ledger/periodic-consents/{id}/activation",
            get(periodic_consent_activation),
        )
        .route(
            "/internal/v1/ledger/periodic-consents/{id}/withdrawal-block",
            post(periodic_withdrawal_block),
        )
        .route("/internal/v1/ledger/accounts/{id}/balance", get(balance))
        .route("/internal/v1/ledger/accounts/{id}/history", get(history))
        .route(
            "/internal/v1/ledger/accounts/{id}/restriction",
            post(restriction),
        )
        .route(
            "/internal/v1/ledger/products/{proposal}/publication",
            post(publish_product),
        )
        .route("/internal/v1/ledger/recovery-facts", get(recovery_facts))
        .route("/internal/v1/ledger/journal/{id}", get(journal_batch))
        .route(
            "/internal/v1/ledger/journal-batches/{id}",
            get(journal_record),
        )
        .route(
            "/internal/v1/ledger/accounts/{id}/descriptor",
            get(account_descriptor),
        )
        .route(
            "/internal/v1/ledger/parties/{id}/contact",
            get(party_contact),
        )
        .route("/internal/v1/ledger/quality-facts", get(quality_facts))
        .route("/internal/v1/ledger/journal-totals", get(journal_totals))
        .route(
            "/internal/v1/ledger/journal-batches/{id}/repair-source",
            get(repair_source),
        )
        .route(
            "/internal/v1/ledger/product-versions/{id}",
            get(product_version),
        )
        .route("/internal/v1/ledger/periodic-status", get(periodic_status))
        .route(
            "/internal/v1/ledger/accounts/{id}/statement-source",
            get(statement_source),
        )
        .route("/internal/v1/ledger/statement-cycle", get(statement_cycle))
        .route(
            "/internal/v1/ledger/accounts/{id}/registration",
            get(account_registration),
        )
        .with_state(Arc::new((identity.clone(), core.clone(), controls.clone())))
        .merge(journeys)
        .merge(finance_ledger(
            identity.clone(),
            core.clone(),
            controls.clone(),
            consents,
        ))
        .merge(payment_ledger(identity, core, controls))
}

// ----- what finance asks of the ledger (P5 step 7D) -----

type FinanceLedgerState = Arc<(IdentityService, FinanceLedger)>;

fn finance_ledger(
    identity: IdentityService,
    core: Core,
    controls: Authority,
    consents: bank_core::consent_facts::ConsentFacts,
) -> Router {
    Router::new()
        .route("/internal/v1/ledger/finance/positions", get(fl_positions))
        .route("/internal/v1/ledger/finance/snapshot", post(fl_snapshot))
        .route(
            "/internal/v1/ledger/finance/credit-accounting",
            post(fl_credit_accounting),
        )
        .route(
            "/internal/v1/ledger/finance/payment-accounting",
            post(fl_payment_accounting),
        )
        .route("/internal/v1/ledger/finance/batches", get(fl_batch_ids))
        .route("/internal/v1/ledger/finance/batches/{id}", get(fl_batch))
        .route(
            "/internal/v1/ledger/finance/periodic-policies/{id}",
            get(fl_policy),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-policies/{id}/publication",
            post(fl_publish_policy),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-policies/validation",
            post(fl_validate_policy),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-bases",
            get(fl_basis_ids),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-bases",
            post(fl_capture_basis),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-bases/{id}",
            get(fl_basis),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-basis-audit",
            get(fl_basis_audit),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-consents/{id}",
            get(fl_consent_source),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-activations",
            get(fl_active_page),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-activations",
            post(fl_activate),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-activations/{id}",
            get(fl_activation),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-activations/{id}/stop",
            post(fl_stop_activation),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-activations/{id}/next-due",
            get(fl_next_due),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-activations/{id}/periods/{start}",
            get(fl_period),
        )
        .route(
            "/internal/v1/ledger/finance/periodic-activations/{id}/periods/{start}",
            post(fl_post_period),
        )
        .route(
            "/internal/v1/ledger/finance/correction-sources/{id}",
            get(fl_correction_source),
        )
        .route(
            "/internal/v1/ledger/finance/correction-sources/{id}/corrected",
            get(fl_corrected),
        )
        .route(
            "/internal/v1/ledger/finance/corrections/{id}",
            post(fl_execute_correction),
        )
        .route(
            "/internal/v1/ledger/finance/corrections/{id}/receipt",
            post(fl_correction_receipt),
        )
        .route(
            "/internal/v1/ledger/finance/liquidity-actions",
            post(fl_liquidity_action),
        )
        .with_state(Arc::new((
            identity,
            FinanceLedger::Local {
                core,
                controls,
                consents,
            },
        )))
}

/// The ledger's typed refusals keep the status finance's public routes give them.
fn fl_reply<T: serde::Serialize>(result: anyhow::Result<T>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => StatusCode::from_u16(finance_status(&error))
            .unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
            .into_response(),
    }
}

fn fl_done(result: anyhow::Result<()>) -> Response {
    match result {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => StatusCode::from_u16(finance_status(&error))
            .unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
            .into_response(),
    }
}

macro_rules! caller {
    ($s:expr, $h:expr) => {
        if let Err(status) = $s.0.internal_caller(&$h).await {
            return status.into_response();
        }
    };
}

macro_rules! acting {
    ($s:expr, $h:expr) => {
        match $s.0.internal_actor(&$h).await {
            Ok(actor) => actor,
            Err(status) => return status.into_response(),
        }
    };
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct After {
    after: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BasisFilter {
    policy_id: Option<Uuid>,
    account_id: Option<Uuid>,
}

async fn fl_positions(State(s): State<FinanceLedgerState>, h: HeaderMap) -> Response {
    caller!(s, h);
    fl_reply(s.1.positions().await)
}

async fn fl_snapshot(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Json(range): Json<ReportRange>,
) -> Response {
    caller!(s, h);
    fl_reply(s.1.snapshot(range).await)
}

async fn fl_credit_accounting(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Json(b): Json<AccountingRequest>,
) -> Response {
    caller!(s, h);
    fl_reply(s.1.credit_accounting(b.range, &b.batches, &b.ids).await)
}

async fn fl_payment_accounting(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Json(b): Json<AccountingRequest>,
) -> Response {
    caller!(s, h);
    fl_reply(s.1.payment_accounting(b.range, &b.batches, &b.ids).await)
}

async fn fl_batch_ids(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Query(q): Query<After>,
) -> Response {
    caller!(s, h);
    fl_reply(s.1.batch_ids(q.after).await.map(|ids| Ids { ids }))
}

async fn fl_batch(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    fl_reply(s.1.financial_batch(id).await)
}

async fn fl_policy(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    fl_reply(s.1.policy(id).await.map(|policy| PolicyAnswer { policy }))
}

async fn fl_publish_policy(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(policy): Json<PeriodicPolicy>,
) -> Response {
    let actor = acting!(s, h);
    fl_reply(s.1.publish_policy(&actor, id, &policy).await)
}

async fn fl_validate_policy(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Json(policy): Json<PeriodicPolicy>,
) -> Response {
    caller!(s, h);
    fl_done(s.1.validate_policy(&policy).await)
}

async fn fl_basis_ids(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Query(q): Query<BasisFilter>,
) -> Response {
    caller!(s, h);
    fl_reply(
        s.1.basis_ids(q.policy_id, q.account_id)
            .await
            .map(|ids| Ids { ids }),
    )
}

async fn fl_capture_basis(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Json(b): Json<BasisCapture>,
) -> Response {
    let actor = acting!(s, h);
    fl_reply(s.1.capture_basis(&actor, b.key, &b.input).await)
}

async fn fl_basis(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    fl_reply(s.1.basis(id).await)
}

async fn fl_basis_audit(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Query(q): Query<After>,
) -> Response {
    caller!(s, h);
    fl_reply(s.1.basis_audit_ids(q.after).await.map(|ids| Ids { ids }))
}

async fn fl_consent_source(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    fl_reply(s.1.consent_source(id).await)
}

async fn fl_active_page(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Query(q): Query<After>,
) -> Response {
    caller!(s, h);
    fl_reply(s.1.active_page(q.after).await.map(|page| {
        page.into_iter()
            .map(|(id, actor)| ActiveActivation { id, actor })
            .collect::<Vec<_>>()
    }))
}

async fn fl_activate(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Json(b): Json<ActivationCommand>,
) -> Response {
    let actor = acting!(s, h);
    fl_reply(s.1.activate(&actor, &b.details, &b.charts).await)
}

async fn fl_activation(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    match s.1.activation(id).await {
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        other => fl_reply(other),
    }
}

async fn fl_stop_activation(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(b): Json<ActivationStop>,
) -> Response {
    let actor = acting!(s, h);
    fl_reply(s.1.stop_activation(&actor, id, &b.reason).await)
}

async fn fl_next_due(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    fl_reply(s.1.next_due(id).await.map(|due| DueAnswer { due }))
}

async fn fl_period(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path((id, start)): Path<(Uuid, NaiveDate)>,
) -> Response {
    caller!(s, h);
    fl_reply(
        s.1.period(id, start)
            .await
            .map(|period| PeriodAnswer { period }),
    )
}

async fn fl_post_period(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path((id, start)): Path<(Uuid, NaiveDate)>,
    Json(b): Json<PeriodPosting>,
) -> Response {
    let actor = acting!(s, h);
    fl_reply(s.1.post_period(&actor, id, start, &b.charts).await)
}

async fn fl_correction_source(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    fl_reply(s.1.correction_source(id).await)
}

async fn fl_corrected(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    fl_reply(
        s.1.corrected(id)
            .await
            .map(|corrected| Corrected { corrected }),
    )
}

async fn fl_execute_correction(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(details): Json<CorrectionDetails>,
) -> Response {
    let actor = acting!(s, h);
    fl_reply(s.1.execute_correction(&actor, id, &details).await)
}

async fn fl_correction_receipt(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(details): Json<CorrectionDetails>,
) -> Response {
    caller!(s, h);
    fl_reply(
        s.1.correction_receipt(id, &details)
            .await
            .map(|receipt| ReceiptAnswer { receipt }),
    )
}

async fn fl_liquidity_action(
    State(s): State<FinanceLedgerState>,
    h: HeaderMap,
    Json(b): Json<LiquidityBooking>,
) -> Response {
    caller!(s, h);
    fl_reply(
        s.1.execute_liquidity_action(&b.details, &b.digest, b.maker, b.checker, &b.approval)
            .await
            .map(|(batch_id, created)| LiquidityBooked { batch_id, created }),
    )
}

// ----- what payments asks of the ledger (P5 step 8C) -----

type PaymentLedgerState = Arc<(IdentityService, PaymentLedger)>;

fn payment_ledger(identity: IdentityService, core: Core, controls: Authority) -> Router {
    Router::new()
        .route(
            "/internal/v1/ledger/payments/accounts/{id}/receiving-reference",
            get(pl_receiving_reference),
        )
        .route(
            "/internal/v1/ledger/payments/receivers",
            post(pl_resolve_receiver),
        )
        .route(
            "/internal/v1/ledger/payments/accounts/{id}/product",
            get(pl_payment_product),
        )
        .route(
            "/internal/v1/ledger/payments/people/{id}/delegated-accounts",
            get(pl_delegated_accounts),
        )
        .route(
            "/internal/v1/ledger/payments/accounts/{id}/state",
            get(pl_account_state),
        )
        .route(
            "/internal/v1/ledger/payments/accounts/{id}/credit-readiness",
            get(pl_credit_readiness),
        )
        .route("/internal/v1/ledger/payments/holds", post(pl_reserve))
        .route(
            "/internal/v1/ledger/payments/holds/{id}/release",
            post(pl_release),
        )
        .route(
            "/internal/v1/ledger/payments/internal-payments/receipt",
            post(pl_payment_receipt),
        )
        .route(
            "/internal/v1/ledger/payments/internal-payments",
            post(pl_execute_internal),
        )
        .route(
            "/internal/v1/ledger/payments/atm-withdrawals",
            post(pl_atm_withdrawal),
        )
        .route(
            "/internal/v1/ledger/payments/batch-credits",
            post(pl_batch_credit),
        )
        .route(
            "/internal/v1/ledger/payments/batch-returns",
            post(pl_batch_return),
        )
        .route(
            "/internal/v1/ledger/payments/external/reservation",
            post(pl_external_reservation),
        )
        .route(
            "/internal/v1/ledger/payments/external/reservations",
            post(pl_reserve_external),
        )
        .route(
            "/internal/v1/ledger/payments/external/releases",
            post(pl_release_external),
        )
        .route(
            "/internal/v1/ledger/payments/external/submissions",
            post(pl_mark_submitted),
        )
        .route(
            "/internal/v1/ledger/payments/external/routes",
            post(pl_route_external),
        )
        .route(
            "/internal/v1/ledger/payments/external/finality",
            post(pl_external_finality),
        )
        .route(
            "/internal/v1/ledger/payments/external/finalizations",
            post(pl_finalize_external),
        )
        .route(
            "/internal/v1/ledger/payments/external/positions",
            get(pl_external_positions),
        )
        .route(
            "/internal/v1/ledger/payments/credits",
            post(pl_record_credit),
        )
        .route(
            "/internal/v1/ledger/payments/credits/{id}",
            get(pl_credit_record),
        )
        .route(
            "/internal/v1/ledger/payments/credits/destination",
            post(pl_credit_destination),
        )
        .route(
            "/internal/v1/ledger/payments/credits/allocations",
            post(pl_allocate_credit),
        )
        .route(
            "/internal/v1/ledger/payments/returns/{id}",
            get(pl_payment_returns),
        )
        .route(
            "/internal/v1/ledger/payments/returns/{id}/original-state",
            get(pl_return_original_state),
        )
        .with_state(Arc::new((
            identity,
            PaymentLedger::Local { core, controls },
        )))
}

/// The ledger answers payments' calls as payments' public routes answer (404, 409, 503).
fn pl_reply<T: serde::Serialize>(result: anyhow::Result<T>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => StatusCode::from_u16(payment_status(&error))
            .unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
            .into_response(),
    }
}

fn pl_done(result: anyhow::Result<()>) -> Response {
    match result {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => pl_reply::<()>(Err(error)),
    }
}

async fn pl_receiving_reference(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    let actor = acting!(s, h);
    pl_reply(
        s.1.receiving_reference(&actor, AccountId(id))
            .await
            .map(|reference| PlReference { reference }),
    )
}

async fn pl_resolve_receiver(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(b): Json<PlReference>,
) -> Response {
    caller!(s, h);
    pl_reply(
        s.1.resolve_receiver(&b.reference)
            .await
            .map(|account_id| PlAccountRef { account_id }),
    )
}

async fn pl_payment_product(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    pl_reply(s.1.payment_product(AccountId(id)).await)
}

async fn pl_delegated_accounts(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    pl_reply(s.1.delegated_accounts(PartyId(id)).await)
}

async fn pl_account_state(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    pl_reply(s.1.account_state(AccountId(id)).await)
}

async fn pl_credit_readiness(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    pl_reply(
        s.1.credit_target_ready(AccountId(id))
            .await
            .map(|(ready, version)| Readiness { ready, version }),
    )
}

async fn pl_reserve(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(b): Json<Hold>,
) -> Response {
    caller!(s, h);
    pl_done(s.1.reserve(b.operation_id, b.account_id, b.amount).await)
}

async fn pl_release(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    pl_done(s.1.release(id).await)
}

async fn pl_payment_receipt(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(instruction): Json<InternalInstruction>,
) -> Response {
    caller!(s, h);
    pl_reply(
        s.1.payment_receipt(&instruction)
            .await
            .map(|batch_id| MaybeBatch { batch_id }),
    )
}

async fn pl_execute_internal(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(b): Json<Permitted<InternalInstruction>>,
) -> Response {
    caller!(s, h);
    pl_reply(
        s.1.execute_internal_payment(&b.request, &PresentedPermit(b.permit))
            .await
            .map(|batch_id| BatchRef { batch_id }),
    )
}

async fn pl_atm_withdrawal(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(b): Json<Hold>,
) -> Response {
    caller!(s, h);
    pl_reply(
        s.1.atm_withdrawal(b.operation_id, b.account_id, b.amount)
            .await
            .map(|batch_id| BatchRef { batch_id }),
    )
}

async fn pl_batch_credit(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(b): Json<Posting>,
) -> Response {
    caller!(s, h);
    if b.original_id.is_some() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    pl_reply(
        s.1.batch_credit(b.entry_id, b.account_id, b.amount)
            .await
            .map(|batch_id| BatchRef { batch_id }),
    )
}

async fn pl_batch_return(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(b): Json<Posting>,
) -> Response {
    caller!(s, h);
    let Some(original) = b.original_id else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    pl_reply(
        s.1.batch_return(b.entry_id, b.account_id, b.amount, original)
            .await
            .map(|batch_id| BatchRef { batch_id }),
    )
}

async fn pl_external_reservation(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(instruction): Json<InternalInstruction>,
) -> Response {
    caller!(s, h);
    pl_reply(
        s.1.external_reservation(&instruction)
            .await
            .map(|reservation| MaybeReservation { reservation }),
    )
}

async fn pl_reserve_external(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(b): Json<Permitted<InternalInstruction>>,
) -> Response {
    caller!(s, h);
    pl_reply(
        s.1.reserve_external_payment(&b.request, &PresentedPermit(b.permit))
            .await,
    )
}

async fn pl_release_external(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(instruction): Json<InternalInstruction>,
) -> Response {
    caller!(s, h);
    pl_done(s.1.release_external_unsubmitted(&instruction).await)
}

async fn pl_mark_submitted(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(b): Json<Submission>,
) -> Response {
    caller!(s, h);
    pl_done(s.1.mark_external_submitted(&b.instruction, b.until).await)
}

async fn pl_route_external(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(b): Json<RouteRequest>,
) -> Response {
    caller!(s, h);
    pl_reply(
        s.1.route_external(&b.instruction, &b.provider, b.nonexecution.as_ref())
            .await
            .map(|(provider, attempt)| Route { provider, attempt }),
    )
}

async fn pl_external_finality(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(instruction): Json<InternalInstruction>,
) -> Response {
    caller!(s, h);
    pl_reply(
        s.1.external_finality(&instruction)
            .await
            .map(|finality| MaybeFinality { finality }),
    )
}

async fn pl_finalize_external(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(b): Json<Finalization>,
) -> Response {
    caller!(s, h);
    pl_reply(s.1.finalize_external(&b.instruction, &b.packet).await)
}

async fn pl_external_positions(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Query(q): Query<After>,
) -> Response {
    caller!(s, h);
    pl_reply(s.1.external_positions(q.after).await)
}

async fn pl_record_credit(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(packet): Json<SignedDocument>,
) -> Response {
    caller!(s, h);
    pl_reply(s.1.record_rail_credit(&packet).await)
}

async fn pl_credit_record(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    pl_reply(
        s.1.credit_record(id)
            .await
            .map(|credit| MaybeCredit { credit }),
    )
}

async fn pl_credit_destination(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(e): Json<CreditEvidence>,
) -> Response {
    caller!(s, h);
    pl_reply(
        s.1.credit_destination(&e)
            .await
            .map(|destination| Destination { destination }),
    )
}

async fn pl_allocate_credit(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Json(b): Json<Permitted<CreditEvidence>>,
) -> Response {
    caller!(s, h);
    pl_reply(
        s.1.allocate_rail_credit(&b.request, &PresentedPermit(b.permit))
            .await,
    )
}

async fn pl_payment_returns(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    pl_reply(s.1.payment_returns(id).await)
}

async fn pl_return_original_state(
    State(s): State<PaymentLedgerState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    caller!(s, h);
    pl_reply(
        s.1.return_original_state(id)
            .await
            .map(|state| PlState { state }),
    )
}

type JourneyLedger = Arc<(IdentityService, LedgerPort)>;

async fn ledger_profile(State(s): State<JourneyLedger>, h: HeaderMap) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(s.1.profile(&actor).await)
}

async fn contact_result(
    State(s): State<JourneyLedger>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(
        s.1.contact_result(&actor, id)
            .await
            .map(|version| ContactResult { version }),
    )
}

async fn apply_contact(
    State(s): State<JourneyLedger>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(input): Json<ContactInput>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(
        s.1.apply_contact(&actor, id, &input)
            .await
            .map(|version| ContactResult {
                version: Some(version),
            }),
    )
}

async fn party_link(
    State(s): State<JourneyLedger>,
    h: HeaderMap,
    Json(body): Json<PartyLinkRequest>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(
        s.1.ensure_party_linked(
            &actor,
            body.application_id,
            &body.identity_digest,
            body.person_id,
        )
        .await
        .map(|party_id| PartyRef { party_id }),
    )
}

async fn opening(
    State(s): State<JourneyLedger>,
    h: HeaderMap,
    Json(body): Json<OpeningCommand>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(
        s.1.prepare_opening(&body.request, &PresentedEvidence(body.evidence))
            .await
            .map(|account_id| AccountRef { account_id }),
    )
}

async fn activation(
    State(s): State<JourneyLedger>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<OpeningCommand>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    let account = AccountId(id);
    reply(
        s.1.activate(account, &body.request, &PresentedEvidence(body.evidence))
            .await
            .map(|()| AccountRef {
                account_id: account,
            }),
    )
}

async fn accounts(State(s): State<Ledger>, h: HeaderMap, Path(person): Path<Uuid>) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.accounts_for(PartyId(person)).await)
}

#[derive(Deserialize)]
struct AuthorityQuery {
    action: String,
}

async fn authority(
    State(s): State<Ledger>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(q): Query<AuthorityQuery>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    let Some(action) = Action::parse(&q.action) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    reply(s.1.authority(AccountId(id), action).await)
}

// What documents asks of the ledger for periodic offers, enrollments and preview reviews (P5 step 9D).
async fn periodic_account(State(s): State<Ledger>, h: HeaderMap, Path(id): Path<Uuid>) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.periodic_account_facts(AccountId(id)).await)
}

async fn periodic_disclosure(
    State(s): State<Ledger>,
    h: HeaderMap,
    Path((id, policy)): Path<(Uuid, Uuid)>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(
        s.1.periodic_disclosure_material(AccountId(id), policy)
            .await
            .map(|material| bank_core::documents_port::DisclosureAnswer { material }),
    )
}

async fn periodic_consent_activation(
    State(s): State<Ledger>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.periodic_consent_activation(id).await)
}

/// Body: documents' facts of the consent (`documents.periodic_consent_facts`).
async fn periodic_withdrawal_block(
    State(s): State<Ledger>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(facts): Json<Value>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    if facts["id"].as_str() != Some(id.to_string().as_str()) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    done(s.1.periodic_commands().block(&facts).await)
}

async fn balance(State(s): State<Ledger>, h: HeaderMap, Path(id): Path<Uuid>) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.balance(AccountId(id)).await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HistoryQuery {
    from: NaiveDate,
    to: NaiveDate,
    limit: i64,
    snapshot_id: Option<Uuid>,
    after: Option<i32>,
}

async fn history(
    State(s): State<Ledger>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(q): Query<HistoryQuery>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    let cursor = q
        .snapshot_id
        .zip(q.after)
        .map(|(snapshot_id, after)| HistoryCursor { snapshot_id, after });
    reply(
        s.1.history(&actor, &s.2, AccountId(id), (q.from, q.to), q.limit, cursor)
            .await,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Restriction {
    debit_blocked: bool,
    credit_blocked: bool,
}

async fn restriction(
    State(s): State<Ledger>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(b): Json<Restriction>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    done(
        s.1.restrict(
            &actor,
            &s.2,
            AccountId(id),
            b.debit_blocked,
            b.credit_blocked,
        )
        .await,
    )
}

async fn product_version(State(s): State<Ledger>, h: HeaderMap, Path(id): Path<Uuid>) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.product(id).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountsQuery {
    accounts: String,
}

async fn periodic_status(
    State(s): State<Ledger>,
    h: HeaderMap,
    Query(q): Query<AccountsQuery>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    let accounts: Result<Vec<Uuid>, _> = q
        .accounts
        .split(',')
        .filter(|a| !a.is_empty())
        .map(Uuid::parse_str)
        .collect();
    match accounts {
        Ok(accounts) if accounts.len() <= 100 => reply(s.1.periodic_status(&accounts).await),
        _ => StatusCode::BAD_REQUEST.into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QualityQuery {
    since: chrono::DateTime<chrono::Utc>,
    #[serde(default)]
    accounts: String,
}

/// What data's quality checks compare with its projections (P5 step 5E).
async fn quality_facts(
    State(s): State<Ledger>,
    h: HeaderMap,
    Query(q): Query<QualityQuery>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    let accounts: Result<Vec<Uuid>, _> = q
        .accounts
        .split(',')
        .filter(|a| !a.is_empty())
        .map(Uuid::parse_str)
        .collect();
    match accounts {
        Ok(accounts) if accounts.len() <= 100 => {
            reply(s.1.quality_facts(&q.since.to_rfc3339(), &accounts).await)
        }
        _ => StatusCode::BAD_REQUEST.into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowQuery {
    from: NaiveDate,
    to: NaiveDate,
}

/// The journal's control totals for a business window, for data's warehouse snapshots (P5 step 5G).
async fn journal_totals(
    State(s): State<Ledger>,
    h: HeaderMap,
    Query(q): Query<WindowQuery>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    if q.from > q.to || (q.to - q.from).num_days() > 92 {
        return StatusCode::BAD_REQUEST.into_response();
    }
    reply(s.1.journal_totals(q.from, q.to).await)
}

async fn repair_source(State(s): State<Ledger>, h: HeaderMap, Path(id): Path<Uuid>) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.journal_repair_source(id).await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SourceQuery {
    period_start: NaiveDate,
}

async fn statement_source(
    State(s): State<Ledger>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(q): Query<SourceQuery>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.statement_source(id, q.period_start).await)
}

async fn statement_cycle(State(s): State<Ledger>, h: HeaderMap) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.statement_cycle().await)
}

async fn account_registration(
    State(s): State<Ledger>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.account_registration(id).await)
}

async fn publish_product(
    State(s): State<Ledger>,
    h: HeaderMap,
    Path(proposal): Path<Uuid>,
    Json(product): Json<ProductVersion>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    done(s.1.publish_product(&s.2, &actor, proposal, &product).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveryQuery {
    issuer: String,
    subject: String,
    person: Uuid,
}

async fn recovery_facts(
    State(s): State<Ledger>,
    h: HeaderMap,
    Query(q): Query<RecoveryQuery>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(
        s.1.recovery_facts(&q.issuer, &q.subject, PartyId(q.person))
            .await,
    )
}

async fn journal_batch(State(s): State<Ledger>, h: HeaderMap, Path(id): Path<Uuid>) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.monitoring_batch(id).await)
}

/// An immutable posted batch with all its entries, as data's projections read it.
async fn journal_record(State(s): State<Ledger>, h: HeaderMap, Path(id): Path<Uuid>) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(bank_core::inquiry::Records::journal(&s.1, id).await)
}

/// An account's owning party and product version, as data's projections read it.
async fn account_descriptor(
    State(s): State<Ledger>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(bank_core::inquiry::Records::account(&s.1, AccountId(id)).await)
}

/// A party's current verified contact (or null), for the recipients of data's notices.
async fn party_contact(State(s): State<Ledger>, h: HeaderMap, Path(id): Path<Uuid>) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(bank_core::inquiry::Records::contact(&s.1, PartyId(id)).await)
}

// ===================== Payments =====================

type Payments = Arc<(IdentityService, Arc<bank_payments::Payments>)>;

pub fn payments(identity: IdentityService, payments: Arc<bank_payments::Payments>) -> Router {
    Router::new()
        .route(
            "/internal/v1/payments/partner/beneficiaries",
            get(beneficiaries),
        )
        .route("/internal/v1/payments/quality-facts", get(payments_quality))
        .route(
            "/internal/v1/payments/finance/payment-lineage",
            post(payment_lineage),
        )
        .route(
            "/internal/v1/payments/finance/credit-lineage",
            post(credit_lineage),
        )
        .route("/internal/v1/payments/partner/quotes", post(quote))
        .route("/internal/v1/payments/partner/payments", post(draft))
        .route(
            "/internal/v1/payments/partner/payments/{id}",
            get(partner_detail),
        )
        .with_state(Arc::new((identity, payments)))
}

fn payment_failure(error: anyhow::Error) -> Response {
    if error
        .downcast_ref::<bank_payments::ResourceUnavailable>()
        .is_some()
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    failure(error)
}

/// Open submissions and reconciliation breaks, for data's quality checks (P5 step 5E).
/// Payment lineage for finance's reconciliations (P5 step 7E): one bounded snapshot; over the limit is 422.
async fn payment_lineage(
    State(s): State<Payments>,
    h: HeaderMap,
    Json(b): Json<LineageRequest>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    let reader = bank_payments::finance::FinanceReader::new(s.1.pool.clone());
    fl_reply(reader.snapshot(b.range, &b.ids).await)
}

/// Credit lineage for finance's reconciliations (P5 step 7E).
async fn credit_lineage(
    State(s): State<Payments>,
    h: HeaderMap,
    Json(b): Json<LineageRequest>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    let reader = bank_payments::finance::FinanceReader::new(s.1.pool.clone());
    fl_reply(reader.credit_snapshot(b.range, &b.ids).await)
}

async fn payments_quality(State(s): State<Payments>, h: HeaderMap) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(
        sqlx::query_scalar::<_, Value>("SELECT payments.quality_facts()")
            .fetch_one(&s.1.pool)
            .await
            .map_err(anyhow::Error::from),
    )
}

async fn beneficiaries(State(s): State<Payments>, h: HeaderMap) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    match s.1.beneficiaries(&actor).await {
        Ok(list) => Json(partner_beneficiaries(&list)).into_response(),
        Err(error) => payment_failure(error),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct QuoteInput {
    payer_account_id: AccountId,
    beneficiary_id: Uuid,
    amount: Money,
    requested_date: NaiveDate,
}

async fn quote(State(s): State<Payments>, h: HeaderMap, Json(b): Json<QuoteInput>) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    match s
        .1
        .quote(
            &actor,
            b.payer_account_id,
            b.beneficiary_id,
            b.amount,
            b.requested_date,
        )
        .await
    {
        Ok(q) => Json(q).into_response(),
        Err(error) => payment_failure(error),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DraftInput {
    request_key: Uuid,
    quote_id: Uuid,
}

async fn draft(State(s): State<Payments>, h: HeaderMap, Json(b): Json<DraftInput>) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    match s.1.create_intent(&actor, b.request_key, b.quote_id).await {
        Ok(status) => Json::<Value>(partner_payment(&status)).into_response(),
        Err(error) => payment_failure(error),
    }
}

async fn partner_detail(State(s): State<Payments>, h: HeaderMap, Path(id): Path<Uuid>) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    match s.1.partner_detail(&actor, id).await {
        Ok(status) => Json::<Value>(partner_payment(&status)).into_response(),
        Err(error) => payment_failure(error),
    }
}

// ===================== Documents =====================

type Documents = Arc<(IdentityService, Terms, crate::remote::Ledger, Authority)>;

pub fn documents(
    identity: IdentityService,
    terms: Terms,
    ledger: crate::remote::Ledger,
    controls: Authority,
) -> Router {
    Router::new()
        .route(
            "/internal/v1/documents/terms/{proposal}/publication",
            post(publish_terms),
        )
        .route(
            "/internal/v1/documents/products/{id}/terms",
            get(current_terms),
        )
        .route("/internal/v1/documents/acceptances", post(accept_terms))
        .route(
            "/internal/v1/documents/acceptances/{id}/validation",
            post(validate_acceptance),
        )
        .route(
            "/internal/v1/documents/periodic-consents/{id}",
            get(periodic_consent_facts),
        )
        .with_state(Arc::new((identity, terms, ledger, controls)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TermsDate {
    date: NaiveDate,
}

/// A product's terms in force on a date, for onboarding's journeys (P5 step 6B).
async fn current_terms(
    State(s): State<Documents>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(q): Query<TermsDate>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.current(id, q.date).await)
}

/// A periodic enrollment consent's facts for the ledger (P5 step 9C): `{"facts": null}` when there is no such consent.
async fn periodic_consent_facts(
    State(s): State<Documents>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(
        s.1.periodic_consent_facts(id)
            .await
            .map(|facts| bank_core::consent_facts::ConsentAnswer { facts }),
    )
}

/// The customer's acceptance of terms for an application (their actor travels with the call).
async fn accept_terms(
    State(s): State<Documents>,
    h: HeaderMap,
    Json(body): Json<bank_documents::port::AcceptanceRequest>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(s.1.accept(&actor, body.terms_id, body.application_id).await)
}

/// Whether the customer's acceptance is still the current one for the application and product: `current: false` is
/// the customer's case, an error is an outage.
async fn validate_acceptance(
    State(s): State<Documents>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<bank_documents::port::ValidationRequest>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(
        bank_documents::port::validation(
            &s.1,
            &actor,
            id,
            body.application_id,
            body.product_version_id,
        )
        .await
        .map(|acceptance| bank_documents::port::Validation {
            current: acceptance.is_some(),
            acceptance,
        }),
    )
}

async fn publish_terms(
    State(s): State<Documents>,
    h: HeaderMap,
    Path(proposal): Path<Uuid>,
    Json(draft): Json<TermsDraft>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    done(
        s.1.publish(
            async |id| s.2.product(id).await,
            &s.3,
            &actor,
            proposal,
            &draft,
        )
        .await,
    )
}

// ===================== Controls =====================

type ControlsState = Arc<(IdentityService, Entitlements)>;

/// What services that do not own controls ask of it: the person behind an actor and approved-change proofs; for
/// onboarding's journeys (P5 step 6C), person links, authorization, checks and their gate, identity evidence and
/// support cases.
pub fn controls(
    identity: IdentityService,
    controls: Entitlements,
    checks: Checks,
) -> anyhow::Result<Router> {
    let store = bank_adapters::object_store::FilesystemStore::new(
        std::env::var("BANK_EVIDENCE_DIR").unwrap_or_else(|_| ".local/evidence".into()),
    )?;
    let port = ControlsPort::Local {
        entitlements: controls.clone(),
        evidence: Arc::new(EvidenceService::new(checks.pool.clone(), Arc::new(store))),
        checks,
    };
    let journeys = Router::new()
        .route("/internal/v1/controls/person-link", get(person_link))
        .route("/internal/v1/controls/person-link", post(link_person))
        .route("/internal/v1/controls/authorizations", post(authorization))
        .route("/internal/v1/controls/checks", post(check_order))
        .route("/internal/v1/controls/gates", post(gate))
        // 8 MiB of evidence, base64-encoded, with room for the envelope.
        .route(
            "/internal/v1/controls/evidence",
            post(evidence_upload).layer(axum::extract::DefaultBodyLimit::max(12 * 1024 * 1024)),
        )
        .route("/internal/v1/controls/evidence/{id}", get(evidence_content))
        .route("/internal/v1/controls/support-cases", post(support_case))
        .with_state(Arc::new((identity.clone(), port)));
    let audit = Router::new()
        .route("/internal/v1/controls/audit-events/{id}", get(audit_event))
        .route(
            "/internal/v1/controls/audit-events/{id}",
            post(audit_append),
        )
        .with_state(Arc::new((
            identity.clone(),
            bank_controls::audit::AuditLog::new(controls.pool.clone()),
        )));
    Ok(Router::new()
        .route("/internal/v1/controls/person", get(controls_person))
        .route("/internal/v1/controls/roles", get(controls_roles))
        .route("/internal/v1/controls/people/{id}", get(controls_known))
        .route(
            "/internal/v1/controls/changes/{id}/execution",
            post(change_execution),
        )
        .route(
            "/internal/v1/controls/payment-changes/{id}",
            post(payment_change_proposal),
        )
        .route(
            "/internal/v1/controls/payment-changes/{id}/approval",
            post(payment_change_approval),
        )
        .route(
            "/internal/v1/controls/payment-changes/{id}/execution",
            post(payment_change_execution),
        )
        .route("/internal/v1/controls/changes/{id}", post(change_proposal))
        .route("/internal/v1/controls/changes/{id}", get(change_record))
        .route(
            "/internal/v1/controls/changes/{id}/approval",
            post(change_approval),
        )
        .route("/internal/v1/controls/finance-access", get(finance_access))
        .route(
            "/internal/v1/controls/payment-inquiry",
            get(payment_inquiry),
        )
        .route(
            "/internal/v1/controls/payment-challenges",
            post(payment_challenge),
        )
        .route(
            "/internal/v1/controls/payment-approvals",
            post(payment_approval),
        )
        .route(
            "/internal/v1/controls/payment-approvals/validity",
            post(payment_approval_validity),
        )
        .route(
            "/internal/v1/controls/step-ups/readiness",
            post(step_up_readiness),
        )
        .route(
            "/internal/v1/controls/step-ups/binding",
            post(step_up_binding),
        )
        .route(
            "/internal/v1/controls/step-ups/consumption",
            post(step_up_consumption),
        )
        .route(
            "/internal/v1/controls/intent-challenges",
            post(intent_challenge),
        )
        .route("/internal/v1/controls/payment-cases", post(payment_case))
        .route(
            "/internal/v1/controls/people/{id}/finance-checker",
            get(finance_checker),
        )
        .route(
            "/internal/v1/controls/people/{id}/finance-standing",
            get(finance_standing),
        )
        .route("/internal/v1/controls/finance-cases", post(finance_case))
        .with_state(Arc::new((identity, controls)))
        .merge(journeys)
        .merge(audit))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChangeProposal {
    kind: String,
    resource_id: Uuid,
    details: Value,
    expires_at: chrono::DateTime<chrono::Utc>,
}

async fn change_proposal(
    state: State<ControlsState>,
    h: HeaderMap,
    id: Path<Uuid>,
    body: Json<ChangeProposal>,
) -> Response {
    proposal_with(state, h, id, body, failure).await
}

/// The same proposal, answering refusals as payments' public routes do.
async fn payment_change_proposal(
    state: State<ControlsState>,
    h: HeaderMap,
    id: Path<Uuid>,
    body: Json<ChangeProposal>,
) -> Response {
    proposal_with(state, h, id, body, payments_refusal).await
}

async fn proposal_with(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<ChangeProposal>,
    fail: fn(anyhow::Error) -> Response,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    let Some(kind) = ChangeKind::from_code(&body.kind) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    reply_with(
        s.1.propose_change_id(
            &actor,
            id,
            kind,
            body.resource_id,
            &body.details,
            body.expires_at,
        )
        .await
        .map(|id| bank_controls::authority::Proposal { id }),
        fail,
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KindQuery {
    kind: String,
}

/// A change proposal's record, for an owner that checks its own request against controls' approval (P5 step 7D).
async fn change_record(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(q): Query<KindQuery>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    let Some(kind) = ChangeKind::from_code(&q.kind) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    reply(
        s.1.change_record(id, kind)
            .await
            .map(|change| bank_controls::authority::ChangeAnswer { change }),
    )
}

async fn change_approval(state: State<ControlsState>, h: HeaderMap, id: Path<Uuid>) -> Response {
    approval_with(state, h, id, failure).await
}

/// The same approval, answering refusals as payments' public routes do.
async fn payment_change_approval(
    state: State<ControlsState>,
    h: HeaderMap,
    id: Path<Uuid>,
) -> Response {
    approval_with(state, h, id, payments_refusal).await
}

async fn approval_with(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    fail: fn(anyhow::Error) -> Response,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    match s.1.approve_change(&actor, id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => fail(error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessQuery {
    access: String,
}

// ----- what payments asks of controls (P5 step 8B) -----

/// Controls' payment endpoints answer refusals as payments' public routes do (404, 409, 503).
fn payment_reply<T: serde::Serialize>(result: anyhow::Result<T>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => StatusCode::from_u16(payment_status(&error))
            .unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
            .into_response(),
    }
}

fn payment_port(s: &ControlsState) -> anyhow::Result<PaymentControls> {
    Ok(PaymentControls::Local {
        entitlements: s.1.clone(),
        checks: Checks::new(s.1.pool.clone())?,
        identity: s.0.clone(),
    })
}

async fn payment_inquiry(State(s): State<ControlsState>, h: HeaderMap) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    payment_reply(
        s.1.payment_inquiry_authorized(&actor)
            .await
            .map(|allowed| Authorization { allowed }),
    )
}

async fn payment_challenge(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Json(b): Json<ChallengeRequest>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    payment_reply(
        s.1.challenge(
            &actor,
            b.operation_id,
            &b.details,
            &b.authority,
            b.correlation_id,
        )
        .await,
    )
}

async fn payment_approval(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Json(b): Json<ApprovalRequest>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    let approved = async {
        payment_port(&s)?
            .approve_payment(
                &actor,
                b.approval,
                &b.details,
                &b.authority,
                b.correlation_id,
            )
            .await
    }
    .await;
    match approved {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => payment_reply::<()>(Err(error)),
    }
}

async fn payment_approval_validity(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Json(b): Json<ValidityRequest>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    payment_reply(
        s.1.approved_payment_until(
            &actor,
            b.approval.challenge_id,
            b.approval.operation_id,
            &b.details,
            &b.authority,
        )
        .await
        .map(|until| Until { until }),
    )
}

async fn step_up_readiness(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Json(b): Json<StepUpRequest>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    payment_reply(
        s.0.step_up_ready(&actor, b.challenge_id, b.operation_id, &b.digest)
            .await
            .map(|ready| Ready { ready }),
    )
}

async fn step_up_binding(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Json(b): Json<StepUpRequest>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    payment_reply(
        s.0.bound_step_up_until(&actor, b.challenge_id, b.operation_id, &b.digest)
            .await
            .map(|until| Until { until }),
    )
}

// ----- what the ledger asks of controls (P5 step 9A) -----
// Refusals answer as the ledger's consumer routes do (`classify`).

async fn step_up_consumption(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Json(b): Json<StepUpRequest>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(
        s.0.bind_step_up(&actor, b.challenge_id, b.operation_id, &b.digest)
            .await
            .map(|until| StepUpBinding { until }),
    )
}

async fn intent_challenge(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Json(b): Json<IntentChallenge>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(
        s.1.intent_challenge(&actor, b.id, b.operation_id, &b.intent_digest, b.expires_at)
            .await,
    )
}

async fn payment_case(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Json(b): Json<PaymentCase>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    payment_reply(
        bank_controls::cases::Cases::new(s.1.pool.clone())
            .ensure(&actor, b.new_case())
            .await
            .map(|case_id| CaseRef { case_id }),
    )
}

async fn finance_access(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Query(q): Query<AccessQuery>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    let Some(access) = bank_controls::authority::FinanceAccess::parse(&q.access) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    reply(
        Authority::Local(s.1.clone())
            .finance_access(&actor, access)
            .await
            .map(|allowed| bank_controls::authority::Allowed { allowed }),
    )
}

async fn finance_checker(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(
        s.1.finance_checker_current(id)
            .await
            .map(|allowed| bank_controls::authority::Allowed { allowed }),
    )
}

async fn finance_standing(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.finance_standing(id).await)
}

async fn finance_case(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Json(body): Json<bank_controls::authority::FinanceCase>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(
        Authority::Local(s.1.clone())
            .finance_case(&actor, body.origin_id, body.resource_id, body.evidence_refs)
            .await
            .map(|case_id| bank_controls::authority::CaseId { case_id }),
    )
}

type AuditState = Arc<(IdentityService, bank_controls::audit::AuditLog)>;

/// Events of the streams producers append remotely are returned in full; for any other stream only the id and stream,
/// so a producer sees an identity conflict without reading another stream's record.
async fn audit_event(State(s): State<AuditState>, h: HeaderMap, Path(id): Path<Uuid>) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    match s.1.event(id).await {
        Ok(Some(event))
            if bank_controls::audit::REMOTE_STREAMS
                .iter()
                .any(|stream| event["stream"] == *stream) =>
        {
            Json(event).into_response()
        }
        Ok(Some(event)) => {
            Json(serde_json::json!({"id": event["id"], "stream": event["stream"]})).into_response()
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => failure(error),
    }
}

async fn audit_append(
    State(s): State<AuditState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<bank_controls::audit::AuditAppend>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    if !bank_controls::audit::REMOTE_STREAMS.contains(&body.stream.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    reply(
        s.1.append(id, &body.stream, &body.record)
            .await
            .map(|digest| bank_controls::audit::AuditDigest { digest }),
    )
}

type JourneyControls = Arc<(IdentityService, ControlsPort<FilesystemStore>)>;

async fn person_link(State(s): State<JourneyControls>, h: HeaderMap) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(s.1.person(&actor).await.map(|person| PersonLink {
        person_id: person.map(|p| p.0),
    }))
}

async fn link_person(
    State(s): State<JourneyControls>,
    h: HeaderMap,
    Json(body): Json<PersonLink>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    let Some(person) = body.person_id else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    reply(
        s.1.link_person(&actor, PartyId(person))
            .await
            .map(|()| PersonLink {
                person_id: Some(person),
            }),
    )
}

async fn authorization(
    State(s): State<JourneyControls>,
    h: HeaderMap,
    Json(body): Json<AuthorizationRequest>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    let Some(action) = Action::parse(&body.action) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    reply(
        s.1.authorize(&actor, action, body.resource, body.correlation_id)
            .await
            .map(|allowed| Authorization { allowed }),
    )
}

async fn check_order(
    State(s): State<JourneyControls>,
    h: HeaderMap,
    Json(body): Json<CheckOrder>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(
        s.1.request_check(&actor, body.resource_id, body.kind, &body.input_digest)
            .await,
    )
}

async fn gate(
    State(s): State<JourneyControls>,
    h: HeaderMap,
    Json(body): Json<GateRequest>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(
        s.1.evaluate(body.resource_id, body.purpose, &body.input_digest)
            .await,
    )
}

async fn evidence_upload(
    State(s): State<JourneyControls>,
    h: HeaderMap,
    Json(body): Json<EvidenceUpload>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    let Ok(data) = bank_controls::port::decode(&body.content) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    reply(
        s.1.put_evidence(&actor, &body.purpose, data, body.correlation_id)
            .await,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EvidenceQuery {
    correlation_id: Uuid,
}

async fn evidence_content(
    State(s): State<JourneyControls>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(query): Query<EvidenceQuery>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(
        s.1.evidence(&actor, id, query.correlation_id)
            .await
            .map(|data| EvidenceContent {
                content: bank_controls::port::encode(&data),
            }),
    )
}

async fn support_case(
    State(s): State<JourneyControls>,
    h: HeaderMap,
    Json(body): Json<SupportCase>,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(
        s.1.support_case(&actor, body)
            .await
            .map(|case_id| CaseRef { case_id }),
    )
}

async fn controls_person(State(s): State<ControlsState>, h: HeaderMap) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(
        s.1.person(&actor)
            .await
            .map(|person| serde_json::json!({"personId": person.0})),
    )
}

async fn controls_roles(State(s): State<ControlsState>, h: HeaderMap) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    reply(
        s.1.current_roles(&actor)
            .await
            .map(|(person, roles)| serde_json::json!({"personId": person.0, "roles": roles})),
    )
}

async fn controls_known(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    match s.1.person_known(id).await {
        Ok(true) => Json(serde_json::json!({"personId": id})).into_response(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => failure(error),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChangeExecution {
    kind: String,
    resource_id: Uuid,
    details: Value,
}

async fn change_execution(
    state: State<ControlsState>,
    h: HeaderMap,
    id: Path<Uuid>,
    body: Json<ChangeExecution>,
) -> Response {
    execution_with(state, h, id, body, failure).await
}

/// The same proof, answering refusals as payments' public routes do.
async fn payment_change_execution(
    state: State<ControlsState>,
    h: HeaderMap,
    id: Path<Uuid>,
    body: Json<ChangeExecution>,
) -> Response {
    execution_with(state, h, id, body, payments_refusal).await
}

async fn execution_with(
    State(s): State<ControlsState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<ChangeExecution>,
    fail: fn(anyhow::Error) -> Response,
) -> Response {
    let actor = match s.0.internal_actor(&h).await {
        Ok(actor) => actor,
        Err(status) => return status.into_response(),
    };
    let Some(kind) = ChangeKind::from_code(&body.kind) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    reply_with(
        s.1.approved_change(&actor, id, kind, body.resource_id, &body.details)
            .await
            .map(|proof| proof.view()),
        fail,
    )
}
// ===================== Operations (every service; controls composes them, data checks outboxes) =====================
// ===================== Operations (every service but controls, which composes) =====================

type OperationsState = Arc<(IdentityService, Service)>;

/// A service's own operations facts and trace parts (`bank_platform::facts`), for controls' report and traces and data's quality scan.
pub fn operations(identity: IdentityService, service: Service) -> Router {
    let router = match service {
        Service::Onboarding => Router::new()
            .route(
                "/internal/v1/onboarding/operations/facts",
                get(operations_facts),
            )
            .route(
                "/internal/v1/onboarding/operations/trace/{id}",
                get(operations_trace),
            ),
        Service::Ledger => Router::new()
            .route(
                "/internal/v1/ledger/operations/facts",
                get(operations_facts),
            )
            .route(
                "/internal/v1/ledger/operations/trace/{id}",
                get(operations_trace),
            ),
        Service::Documents => Router::new()
            .route(
                "/internal/v1/documents/operations/facts",
                get(operations_facts),
            )
            .route(
                "/internal/v1/documents/operations/trace/{id}",
                get(operations_trace),
            ),
        Service::Data => Router::new()
            .route("/internal/v1/data/operations/facts", get(operations_facts))
            .route(
                "/internal/v1/data/operations/trace/{id}",
                get(operations_trace),
            ),
        Service::Payments => Router::new()
            .route(
                "/internal/v1/payments/operations/facts",
                get(operations_facts),
            )
            .route(
                "/internal/v1/payments/operations/trace/{id}",
                get(operations_trace),
            ),
        Service::Finance => Router::new()
            .route(
                "/internal/v1/finance/operations/facts",
                get(operations_facts),
            )
            .route(
                "/internal/v1/finance/operations/trace/{id}",
                get(operations_trace),
            ),
        // Controls composes the report, but data's quality checks read every module's outbox facts (P5 step 5E).
        Service::Controls => Router::new()
            .route(
                "/internal/v1/controls/operations/facts",
                get(operations_facts),
            )
            .route(
                "/internal/v1/controls/operations/trace/{id}",
                get(operations_trace),
            ),
        Service::All => Router::new(),
    };
    router.with_state(Arc::new((identity, service)))
}

async fn operations_facts(State(s): State<OperationsState>, h: HeaderMap) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(bank_platform::facts::service_facts(s.1).await)
}

async fn operations_trace(
    State(s): State<OperationsState>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(bank_platform::facts::service_trace(s.1, id).await)
}

/// A service's own part of a person's data (`bank_platform::facts::PERSONAL`), for documents' personal-data export
/// (P5 step 4C). The body is the subject: `{"personId"}` for controls, `{"personId", "links"}` for the others.
pub fn personal_data(identity: IdentityService, service: Service) -> Router {
    let router = match service {
        Service::Controls => Router::new().route(
            "/internal/v1/controls/personal-data",
            post(personal_data_part),
        ),
        Service::Ledger => Router::new().route(
            "/internal/v1/ledger/personal-data",
            post(personal_data_part),
        ),
        Service::Onboarding => Router::new().route(
            "/internal/v1/onboarding/personal-data",
            post(personal_data_part),
        ),
        Service::Data => {
            Router::new().route("/internal/v1/data/personal-data", post(personal_data_part))
        }
        _ => Router::new(),
    };
    router.with_state(Arc::new((identity, service)))
}

/// A service's own outcome KPI facts for a window (`bank_platform::facts::service_kpi_facts`, P5 step 5H), for data's
/// KPI snapshots. Only services that own a KPI module serve it.
pub fn kpi_facts(identity: IdentityService, service: Service) -> Router {
    let router = match service {
        Service::Controls => {
            Router::new().route("/internal/v1/controls/kpi-facts", post(kpi_facts_part))
        }
        Service::Onboarding => {
            Router::new().route("/internal/v1/onboarding/kpi-facts", post(kpi_facts_part))
        }
        Service::Ledger => {
            Router::new().route("/internal/v1/ledger/kpi-facts", post(kpi_facts_part))
        }
        Service::Payments => {
            Router::new().route("/internal/v1/payments/kpi-facts", post(kpi_facts_part))
        }
        Service::Finance => {
            Router::new().route("/internal/v1/finance/kpi-facts", post(kpi_facts_part))
        }
        _ => Router::new(),
    };
    router.with_state(Arc::new((identity, service)))
}

async fn kpi_facts_part(
    State(s): State<OperationsState>,
    h: HeaderMap,
    Json(window): Json<Value>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    let valid = ["from", "to", "at"].iter().all(|k| {
        window
            .get(k)
            .and_then(Value::as_str)
            .is_some_and(|v| chrono::DateTime::parse_from_rfc3339(v).is_ok())
    }) && window.as_object().is_some_and(|w| w.len() == 3);
    if !valid {
        return StatusCode::BAD_REQUEST.into_response();
    }
    reply(bank_platform::facts::service_kpi_facts(s.1, &window).await)
}

async fn personal_data_part(
    State(s): State<OperationsState>,
    h: HeaderMap,
    Json(subject): Json<Value>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(bank_platform::facts::service_personal_data(s.1, &subject).await)
}

// ===================== Data =====================

type Data = Arc<(IdentityService, bank_data::alerts::Alerts)>;

pub fn data(identity: IdentityService, alerts: bank_data::alerts::Alerts) -> Router {
    let liquidity = bank_data::liquidity::LiquidityFacts::Local(alerts.pool.clone());
    Router::new()
        .route(
            "/internal/v1/data/quality/open-alerts",
            get(open_quality_alerts),
        )
        .with_state(Arc::new((identity.clone(), alerts)))
        .merge(
            Router::new()
                .route("/internal/v1/data/liquidity-facts", post(liquidity_facts))
                .with_state(Arc::new((identity, liquidity))),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LiquidityRequests {
    requests: Value,
}

async fn liquidity_facts(
    State(s): State<Arc<(IdentityService, bank_data::liquidity::LiquidityFacts)>>,
    h: HeaderMap,
    Json(body): Json<LiquidityRequests>,
) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.facts(&body.requests).await)
}

async fn open_quality_alerts(State(s): State<Data>, h: HeaderMap) -> Response {
    if let Err(status) = s.0.internal_caller(&h).await {
        return status.into_response();
    }
    reply(s.1.open_quality_alerts().await)
}
