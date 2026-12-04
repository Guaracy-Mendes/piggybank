use bank_platform::{
    broker::{Broker, Subscription},
    config::Config,
    database::Module,
    domain::EventEnvelope,
    events::EventStore,
    health, init_tracing,
    operations::{Completion, Operations},
    service::Service,
    shutdown_signal,
};
use futures_util::StreamExt;
use lapin::options::BasicAckOptions;
use std::time::Duration;
use tokio::{sync::watch, task::JoinSet};

mod subscriptions;
use subscriptions::subscriptions;
use uuid::Uuid;

async fn relay(stores: Vec<EventStore>, broker: Broker, mut stop: watch::Receiver<bool>) {
    loop {
        for store in &stores {
            if *stop.borrow() {
                return;
            }
            if store.publish_one(&broker).await.is_err() {
                tracing::warn!(
                    module = store.module.name(),
                    code = "OUTBOX_RETRY",
                    "event publication pending"
                );
            }
        }
        tokio::select! { _ = stop.changed() => return, _ = tokio::time::sleep(Duration::from_millis(100)) => {} }
    }
}

/// Ordered consumption: prefetch 1, and a failed event is retried in place (never requeued behind later events)
/// until it applies. Stopping leaves it unacknowledged, so the broker redelivers it to the next consumer.
async fn consume<F, Fut>(
    broker: Broker,
    subscription: Subscription,
    mut stop: watch::Receiver<bool>,
    retry_code: &'static str,
    handle: F,
) -> anyhow::Result<()>
where
    F: Fn(Vec<u8>) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<()>>,
{
    let mut consumer = broker.subscribe(&subscription).await?;
    loop {
        let next =
            tokio::select! { _ = stop.changed() => return Ok(()), next = consumer.next() => next };
        let Some(delivery) = next else {
            anyhow::bail!("Consumer stream ended")
        };
        let delivery = delivery?;
        while handle(delivery.data.clone()).await.is_err() {
            tracing::warn!(code = retry_code, "event remains unacknowledged");
            tokio::select! { _ = stop.changed() => return Ok(()), _ = tokio::time::sleep(Duration::from_secs(1)) => {} }
        }
        delivery
            .ack(BasicAckOptions::default())
            .await
            .map_err(|_| anyhow::anyhow!("Broker acknowledgement pending"))?;
    }
}

async fn project(
    store: EventStore,
    broker: Broker,
    stop: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let subscription = subscriptions().remove(0);
    consume(broker, subscription, stop, "PROJECTION_RETRY", |payload| {
        let store = store.clone();
        async move {
            match serde_json::from_slice::<EventEnvelope>(&payload) {
                Ok(event) if event.validate().is_ok() => store
                    .consume_operation("data-operation-v1", &event)
                    .await
                    .map(|_| ()),
                _ => store.quarantine_raw("data-operation-v1", &payload).await,
            }
        }
    })
    .await
}

async fn project_core(
    data: std::sync::Arc<bank_data::Data>,
    broker: Broker,
    stop: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let subscription = subscriptions().remove(1);
    consume(
        broker,
        subscription,
        stop,
        "CORE_PROJECTION_RETRY",
        |payload| {
            let data = data.clone();
            async move {
                match serde_json::from_slice::<EventEnvelope>(&payload) {
                    Ok(event) if event.validate().is_ok() => data.consume(&event).await.map(|_| ()),
                    _ => {
                        EventStore::new(data.pool.clone(), Module::Data)
                            .quarantine_raw(bank_data::CONSUMER, &payload)
                            .await
                    }
                }
            }
        },
    )
    .await
}
/// data: applies other services' decisions to its own tables (controls' recovery.completed, documents'
/// data-request.restricted).
async fn react_to_security(
    alerts: bank_data::alerts::Alerts,
    broker: Broker,
    stop: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let subscription = subscriptions().remove(2);
    consume(
        broker,
        subscription,
        stop,
        "SECURITY_REACTION_RETRY",
        |payload| {
            let alerts = alerts.clone();
            async move {
                match serde_json::from_slice::<EventEnvelope>(&payload) {
                    Ok(event) if event.validate().is_ok() => {
                        alerts.security_event(&event).await.map(|_| ())
                    }
                    _ => {
                        EventStore::new(alerts.pool.clone(), Module::Data)
                            .quarantine_raw(bank_data::alerts::SECURITY_CONSUMER, &payload)
                            .await
                    }
                }
            }
        },
    )
    .await
}
/// data: its identity projection from controls' person.linked (subscription 5), customer notices from documents'
/// announcements (subscription 6), and its quality alerts' case states from controls' case.changed (subscription 8).
async fn data_reaction(
    alerts: bank_data::alerts::Alerts,
    broker: Broker,
    stop: watch::Receiver<bool>,
    index: usize,
) -> anyhow::Result<()> {
    let subscription = subscriptions().remove(index);
    let consumer = subscription.consumer;
    consume(
        broker,
        subscription,
        stop,
        "DATA_REACTION_RETRY",
        |payload| {
            let alerts = alerts.clone();
            async move {
                match serde_json::from_slice::<EventEnvelope>(&payload) {
                    Ok(event) if event.validate().is_ok() => match index {
                        5 => alerts.person_linked(&event).await.map(|_| ()),
                        8 => alerts.case_changed(&event).await.map(|_| ()),
                        _ => alerts.document_notice(&event).await.map(|_| ()),
                    },
                    _ => {
                        EventStore::new(alerts.pool.clone(), Module::Data)
                            .quarantine_raw(consumer, &payload)
                            .await
                    }
                }
            }
        },
    )
    .await
}
// Ledger reads a worker needs: in process where this service may hold the ledger's role, otherwise through the
// ledger's internal API (P5).
use bank_core::reads::LedgerReads;

/// controls: transaction monitoring's own projection of the ledger's postings.
async fn record_postings(
    monitoring: bank_controls::monitoring::Monitoring,
    ledger: LedgerReads,
    broker: Broker,
    stop: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let subscription = subscriptions().remove(3);
    consume(
        broker,
        subscription,
        stop,
        "MONITORING_PROJECTION_RETRY",
        |payload| {
            let (monitoring, ledger) = (monitoring.clone(), ledger.clone());
            async move {
                let store = EventStore::new(monitoring.pool.clone(), Module::Controls);
                match serde_json::from_slice::<EventEnvelope>(&payload) {
                    Ok(event) if event.validate().is_ok() => {
                        if !bank_controls::monitoring::Monitoring::records(&event) {
                            return store
                                .quarantine(
                                    bank_controls::monitoring::MONITORING_CONSUMER,
                                    &event,
                                    "UNREGISTERED_CORE_EVENT",
                                )
                                .await;
                        }
                        let batch = ledger.monitoring_batch(event.aggregate_id).await?;
                        monitoring.record_journal(&event, &batch).await.map(|_| ())
                    }
                    _ => {
                        store
                            .quarantine_raw(
                                bank_controls::monitoring::MONITORING_CONSUMER,
                                &payload,
                            )
                            .await
                    }
                }
            }
        },
    )
    .await
}
/// controls: the cases of data's quality alerts (subscription 7) and the audit records other services announce
/// (subscription 9).
async fn controls_reaction(
    pool: sqlx::PgPool,
    broker: Broker,
    stop: watch::Receiver<bool>,
    index: usize,
) -> anyhow::Result<()> {
    let subscription = subscriptions().remove(index);
    let consumer = subscription.consumer;
    consume(
        broker,
        subscription,
        stop,
        "CONTROLS_REACTION_RETRY",
        |payload| {
            let pool = pool.clone();
            async move {
                match serde_json::from_slice::<EventEnvelope>(&payload) {
                    Ok(event) if event.validate().is_ok() => match index {
                        7 => bank_controls::monitoring::Monitoring::new(pool)
                            .data_quality(&event)
                            .await
                            .map(|_| ()),
                        10 => bank_controls::monitoring::Monitoring::new(pool)
                            .liquidity_case(&event)
                            .await
                            .map(|_| ()),
                        _ => bank_controls::audit::AuditLog::new(pool)
                            .recorded(&event)
                            .await
                            .map(|_| ()),
                    },
                    _ => {
                        EventStore::new(pool, Module::Controls)
                            .quarantine_raw(consumer, &payload)
                            .await
                    }
                }
            }
        },
    )
    .await
}
/// finance: controls' states of its liquidity escalation cases.
async fn finance_cases(
    finance: std::sync::Arc<bank_finance::Finance>,
    broker: Broker,
    stop: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let subscription = subscriptions().remove(11);
    let consumer = subscription.consumer;
    consume(
        broker,
        subscription,
        stop,
        "FINANCE_REACTION_RETRY",
        |payload| {
            let finance = finance.clone();
            async move {
                match serde_json::from_slice::<EventEnvelope>(&payload) {
                    Ok(event) if event.validate().is_ok() => {
                        finance.case_changed(&event).await.map(|_| ())
                    }
                    _ => {
                        EventStore::new(finance.pool.clone(), Module::Finance)
                            .quarantine_raw(consumer, &payload)
                            .await
                    }
                }
            }
        },
    )
    .await
}
/// documents: its own projection of account owners and opening times, from the ledger's account events. The upsert is
/// idempotent, so redelivery and reordering are harmless.
async fn record_accounts(
    records: bank_documents::statements::Records,
    broker: Broker,
    stop: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let subscription = subscriptions().remove(4);
    consume(
        broker,
        subscription,
        stop,
        "DOCUMENTS_PROJECTION_RETRY",
        |payload| {
            let records = records.clone();
            async move {
                let store = EventStore::new(records.pool.clone(), Module::Documents);
                match serde_json::from_slice::<EventEnvelope>(&payload) {
                    Ok(event)
                        if event.validate().is_ok() && event.event_type == "account.changed" =>
                    {
                        let registration = records
                            .ledger
                            .account_registration(event.aggregate_id)
                            .await?;
                        if registration["accountId"] != serde_json::json!(event.aggregate_id) {
                            return store
                                .quarantine(
                                    bank_documents::statements::ACCOUNTS_CONSUMER,
                                    &event,
                                    "MISMATCHED_ACCOUNT_REGISTRATION",
                                )
                                .await;
                        }
                        records.record_account(&registration).await.map(|_| ())
                    }
                    _ => {
                        store
                            .quarantine_raw(bank_documents::statements::ACCOUNTS_CONSUMER, &payload)
                            .await
                    }
                }
            }
        },
    )
    .await
}
async fn work(
    operations: Operations,
    payments: Option<std::sync::Arc<bank_payments::Payments>>,
    finance: Option<std::sync::Arc<bank_finance::Finance>>,
    broker: Broker,
    journeys: Option<std::sync::Arc<bank_journeys::LocalJourneys>>,
    kinds: Option<Vec<String>>,
    mut stop: watch::Receiver<bool>,
) {
    let owner = Uuid::new_v4();
    loop {
        if *stop.borrow() {
            return;
        }
        match operations.claim_kinds(owner, 30, kinds.as_deref()).await {
            Ok(Some(lease)) => {
                // Handlers must be registered explicitly. A diagnostic probe has no financial effects. A job is
                // claimed only by the service that has its handler (`Service::job_kinds`); one that reaches a
                // worker without it waits for the right one.
                let served = match lease.kind.as_str() {
                    "finance.periodic" | "finance.export" => finance.is_some(),
                    "credit.allocate" | "payment.recover" | "payment.execute" => payments.is_some(),
                    "profile.contact" | "journey.onboard" => journeys.is_some(),
                    _ => true,
                };
                let result = if !served {
                    operations.retry(&lease, "JOB_NOT_SERVED_HERE", 30).await
                } else if lease.kind == "platform.probe" {
                    match broker.connected() {
                        true => {
                            operations
                                .complete(
                                    &lease,
                                    Completion::Done(serde_json::json!({"probe":"healthy"})),
                                )
                                .await
                        }
                        false => operations.retry(&lease, "DEPENDENCY_PENDING", 2).await,
                    }
                } else if lease.kind == "finance.periodic" {
                    let finance = finance.as_ref().expect("served above");
                    let id = lease
                        .payload
                        .get("runId")
                        .cloned()
                        .and_then(|v| serde_json::from_value::<Uuid>(v).ok());
                    if let Some(id) = id {
                        match finance.process_periodic_run(id).await {
                            Ok(receipt) => {
                                operations
                                    .complete(
                                        &lease,
                                        Completion::Done(
                                            serde_json::to_value(receipt)
                                                .expect("Period receipt serializes"),
                                        ),
                                    )
                                    .await
                            }
                            Err(_) => {
                                operations
                                    .retry(&lease, "NATIVE_PERIOD_REQUIRES_REVIEW", 3)
                                    .await
                            }
                        }
                    } else {
                        operations.retry(&lease, "INVALID_PERIODIC_JOB", 30).await
                    }
                } else if lease.kind == "finance.export" {
                    let finance = finance.as_ref().expect("served above");
                    let id = lease
                        .payload
                        .get("exportId")
                        .cloned()
                        .and_then(|v| serde_json::from_value::<Uuid>(v).ok());
                    if let Some(id) = id {
                        let generation = lease
                            .payload
                            .get("generation")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        match finance.process_export_at(id, generation).await {
                            Ok(
                                done @ (bank_finance::Progress::Done { .. }
                                | bank_finance::Progress::Superseded { .. }),
                            ) => {
                                operations
                                    .complete(
                                        &lease,
                                        Completion::Done(
                                            serde_json::to_value(done)
                                                .expect("Finance progress serializes"),
                                        ),
                                    )
                                    .await
                            }
                            Ok(bank_finance::Progress::Pending) => {
                                operations.retry(&lease, "GL_OUTCOME_PENDING", 3).await
                            }
                            Ok(bank_finance::Progress::Review { code }) => {
                                operations.complete(&lease, Completion::Review(code)).await
                            }
                            Err(_) => operations.retry(&lease, "GL_RECOVERY_PENDING", 3).await,
                        }
                    } else {
                        operations.retry(&lease, "INVALID_FINANCE_JOB", 30).await
                    }
                } else if lease.kind == "credit.allocate" {
                    let payments = payments.as_ref().expect("served above");
                    let id = lease
                        .payload
                        .get("movementId")
                        .cloned()
                        .and_then(|v| serde_json::from_value::<Uuid>(v).ok());
                    if let Some(id) = id {
                        match payments.process_credit(id).await {
                            Ok(done @ bank_payments::Progress::Done { .. }) => {
                                operations
                                    .complete(
                                        &lease,
                                        Completion::Done(
                                            serde_json::to_value(done)
                                                .expect("Credit progress serializes"),
                                        ),
                                    )
                                    .await
                            }
                            Ok(bank_payments::Progress::Pending) => {
                                operations.retry(&lease, "CREDIT_CONTROLS_PENDING", 3).await
                            }
                            Ok(bank_payments::Progress::Review { code }) => {
                                match payments.own_credit_exception(id).await {
                                    Ok(()) => {
                                        operations.complete(&lease, Completion::Review(code)).await
                                    }
                                    Err(e) => Err(e),
                                }
                            }
                            Err(_) => operations.retry(&lease, "CREDIT_RECOVERY_PENDING", 3).await,
                        }
                    } else {
                        operations.retry(&lease, "INVALID_CREDIT_JOB", 30).await
                    }
                } else if lease.kind == "payment.recover" {
                    let payments = payments.as_ref().expect("served above");
                    let id = lease
                        .payload
                        .get("requestId")
                        .cloned()
                        .and_then(|v| serde_json::from_value::<Uuid>(v).ok());
                    if let Some(id) = id {
                        match payments.process_recovery(id).await {
                            Ok(done @ bank_payments::Progress::Done { .. }) => {
                                operations
                                    .complete(
                                        &lease,
                                        Completion::Done(
                                            serde_json::to_value(done)
                                                .expect("Recovery progress primitives serialize"),
                                        ),
                                    )
                                    .await
                            }
                            Ok(bank_payments::Progress::Pending) => {
                                operations
                                    .retry(&lease, "ORIGINAL_PAYMENT_OUTCOME_PENDING", 3)
                                    .await
                            }
                            Ok(bank_payments::Progress::Review { code }) => {
                                operations.complete(&lease, Completion::Review(code)).await
                            }
                            Err(_) => {
                                operations
                                    .retry(&lease, "PAYMENT_RECOVERY_PENDING", 3)
                                    .await
                            }
                        }
                    } else {
                        operations.retry(&lease, "INVALID_RECOVERY_JOB", 30).await
                    }
                } else if lease.kind == "payment.execute" {
                    let payments = payments.as_ref().expect("served above");
                    let id = lease
                        .payload
                        .get("paymentId")
                        .cloned()
                        .and_then(|v| serde_json::from_value::<Uuid>(v).ok());
                    if let Some(id) = id {
                        match payments.process(id).await {
                            Ok(done @ bank_payments::Progress::Done { .. }) => {
                                operations
                                    .complete(
                                        &lease,
                                        Completion::Done(
                                            serde_json::to_value(done)
                                                .expect("Payment progress primitives serialize"),
                                        ),
                                    )
                                    .await
                            }
                            Ok(bank_payments::Progress::Pending) => {
                                operations
                                    .retry(&lease, "PAYMENT_CONTROLS_PENDING", 3)
                                    .await
                            }
                            Ok(bank_payments::Progress::Review { code }) => {
                                match payments.own_exception(id).await {
                                    Ok(()) => {
                                        operations.complete(&lease, Completion::Review(code)).await
                                    }
                                    Err(e) => Err(e),
                                }
                            }
                            Err(_) => {
                                operations
                                    .retry(&lease, "PAYMENT_RECOVERY_PENDING", 3)
                                    .await
                            }
                        }
                    } else {
                        operations.retry(&lease, "INVALID_PAYMENT_JOB", 30).await
                    }
                } else if lease.kind == "profile.contact" {
                    let journeys = journeys.as_ref().expect("served above");
                    let id = lease
                        .payload
                        .get("changeId")
                        .cloned()
                        .and_then(|v| serde_json::from_value::<Uuid>(v).ok());
                    if let Some(id) = id {
                        match journeys.process_contact(id).await {
                            Ok(done @ bank_journeys::Progress::Done { .. }) => {
                                operations
                                    .complete(
                                        &lease,
                                        Completion::Done(
                                            serde_json::to_value(done)
                                                .expect("Progress primitives serialize"),
                                        ),
                                    )
                                    .await
                            }
                            Ok(bank_journeys::Progress::Pending) => {
                                operations.retry(&lease, "CONTACT_PENDING", 3).await
                            }
                            Ok(bank_journeys::Progress::Review { code }) => {
                                match journeys.own_contact_exception(id, lease.operation_id).await {
                                    Ok(()) => {
                                        operations
                                            .complete(&lease, Completion::Review(code.into()))
                                            .await
                                    }
                                    Err(error) => Err(error),
                                }
                            }
                            Err(_) => {
                                operations
                                    .retry(&lease, "CONTACT_RECOVERY_PENDING", 3)
                                    .await
                            }
                        }
                    } else {
                        operations.retry(&lease, "INVALID_CONTACT_JOB", 30).await
                    }
                } else if lease.kind == "journey.onboard" {
                    let journeys = journeys.as_ref().expect("served above");
                    let application = lease
                        .payload
                        .get("applicationId")
                        .cloned()
                        .and_then(|v| serde_json::from_value::<Uuid>(v).ok());
                    let generation = lease
                        .payload
                        .get("generation")
                        .and_then(|v| v.as_i64())
                        .and_then(|v| i32::try_from(v).ok());
                    if let (Some(id), Some(generation)) = (application, generation) {
                        match journeys.process(id, generation).await {
                            Ok(done @ bank_journeys::Progress::Done { .. }) => {
                                operations
                                    .complete(
                                        &lease,
                                        Completion::Done(serde_json::to_value(done).expect(
                                            "Progress contains only serializable primitives",
                                        )),
                                    )
                                    .await
                            }
                            Ok(bank_journeys::Progress::Pending) => {
                                operations.retry(&lease, "CONTROLS_PENDING", 3).await
                            }
                            Ok(bank_journeys::Progress::Review { code }) => {
                                match journeys
                                    .own_exception(id, generation, lease.operation_id)
                                    .await
                                {
                                    Ok(()) => {
                                        operations
                                            .complete(&lease, Completion::Review(code.into()))
                                            .await
                                    }
                                    Err(error) => Err(error),
                                }
                            }
                            Err(_) => {
                                operations
                                    .retry(&lease, "ONBOARDING_RECOVERY_PENDING", 3)
                                    .await
                            }
                        }
                    } else {
                        operations.retry(&lease, "INVALID_JOB_PAYLOAD", 30).await
                    }
                } else {
                    operations.retry(&lease, "HANDLER_NOT_REGISTERED", 30).await
                };
                if result.is_err() {
                    tracing::warn!(operation_id=%lease.operation_id,code="JOB_RECOVERY_PENDING","job awaits lease recovery");
                }
            }
            Ok(None) => {}
            Err(_) => tracing::warn!(code = "JOB_STORE_PENDING", "job store unavailable"),
        }
        tokio::select! { _ = stop.changed() => return, _ = tokio::time::sleep(Duration::from_millis(200)) => {} }
    }
}
async fn control_work(checks: bank_controls::checks::Checks, mut stop: watch::Receiver<bool>) {
    let cases = bank_controls::cases::Cases::new(checks.pool.clone());
    loop {
        if *stop.borrow() {
            return;
        }
        if checks.poll_due().await.is_err() {
            tracing::warn!(
                code = "CONTROL_PENDING",
                "control request awaits safe retry or review"
            );
        }
        if checks.rescreen_due().await.is_err() {
            tracing::warn!(
                code = "RESCREEN_PENDING",
                "expired controls await reassessment"
            );
        }
        if cases.ensure_control_exceptions().await.is_err()
            || cases.escalate_overdue().await.is_err()
        {
            tracing::warn!(
                code = "CASE_MONITOR_PENDING",
                "case assignment or escalation awaits retry"
            );
        }
        tokio::select! {_=stop.changed()=>return,_=tokio::time::sleep(Duration::from_millis(250))=>{}}
    }
}
async fn onboarding_work(
    journeys: std::sync::Arc<bank_journeys::LocalJourneys>,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        if *stop.borrow() {
            return;
        }
        if journeys.recover_contacts().await.is_err()
            || journeys.recover_submissions().await.is_err()
            || journeys.resume_ready().await.is_err()
        {
            tracing::warn!(
                code = "ONBOARDING_SCHEDULE_PENDING",
                "saved onboarding intent awaits recovery"
            );
        }
        tokio::select! {_=stop.changed()=>return,_=tokio::time::sleep(Duration::from_secs(1))=>{}}
    }
}
async fn payment_work(
    payments: std::sync::Arc<bank_payments::Payments>,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        if *stop.borrow() {
            return;
        }
        // WP-36: seal queued batch entries into the outbound file once the daily cutoff passes.
        match payments.batch_cutoff_due().await {
            Ok(Some(file)) => {
                tracing::info!(entries = %file["entryCount"], "batch window closed at cutoff")
            }
            Ok(None) => {}
            Err(_) => tracing::warn!(
                code = "BATCH_CUTOFF_PENDING",
                "batch cutoff awaits recovery"
            ),
        }
        // WP-35: release holds for ATM authorizations the network never completed.
        if payments.atm_expire_due().await.is_err() {
            tracing::warn!(
                code = "ATM_EXPIRY_PENDING",
                "ATM authorization expiry awaits recovery"
            );
        }
        if payments.recover().await.is_err() {
            tracing::warn!(
                code = "PAYMENT_SCHEDULE_PENDING",
                "saved payment intent or audit awaits recovery"
            );
        }
        tokio::select! {_=stop.changed()=>return,_=tokio::time::sleep(Duration::from_secs(1))=>{}}
    }
}
/// Ledger service: consumer automation (recurring savings, round-ups) and savings interest (P5 split from Finance).
async fn ledger_work(mut stop: watch::Receiver<bool>) {
    loop {
        if *stop.borrow() {
            return;
        }
        let (consumer_result, savings_result) =
            match bank_platform::database::Module::Core.connect().await {
                Ok(pool) => {
                    let core = bank_core::Core::new(pool);
                    // Expired history snapshots are the ledger's (they ran with onboarding's work before P5 step 6D).
                    if core.cleanup_history().await.is_err() {
                        tracing::warn!(
                            code = "HISTORY_CLEANUP_PENDING",
                            "expired history snapshots await cleanup"
                        );
                    }
                    let consumer = core.consumer_tick().await.map(|_| ());
                    (consumer, core.savings_tick().await.map(|_| ()))
                }
                Err(error) => (Err(anyhow::anyhow!("{error}")), Err(error)),
            };
        if consumer_result.is_err() {
            tracing::warn!(
                code = "CONSUMER_RECOVERY_PENDING",
                "consumer automation awaits native recovery"
            );
        }
        if savings_result.is_err() {
            tracing::warn!(
                code = "SAVINGS_INTEREST_PENDING",
                "savings interest processing awaits native recovery"
            );
        }
        tokio::select! {_=stop.changed()=>return,_=tokio::time::sleep(Duration::from_secs(1))=>{}}
    }
}
async fn finance_work(
    finance: std::sync::Arc<bank_finance::Finance>,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        if *stop.borrow() {
            return;
        }
        if finance.forecast_tick().await.is_err() {
            tracing::warn!(
                code = "LIQUIDITY_FORECAST_PENDING",
                "scheduled liquidity forecast awaits recovery"
            );
        }
        if finance.recover().await.is_err() {
            tracing::warn!(
                code = "FINANCE_SCHEDULE_PENDING",
                "Finance discovery, scheduling or audit awaits recovery"
            );
        }
        tokio::select! {_=stop.changed()=>return,_=tokio::time::sleep(Duration::from_secs(1))=>{}}
    }
}
/// WP-26 operations loop: transaction monitoring and notifications every 5 s, data-quality scan every 30 s.
/// WP-37: incremental warehouse ingestion every 30 s (rows younger than the 30 s safe lag wait for the next pass).
/// Controls service: on-call paging and transaction monitoring every 5 s (P5 split from the data duties below).
/// Data reads controls' paging needs: data's open quality alerts, in process where this process runs data,
/// otherwise through data's internal API (P5).
enum QualityReads {
    Local(bank_data::alerts::Alerts),
    Remote(bank_identity::internal::ServiceClient),
}
impl QualityReads {
    async fn new(service: Service) -> anyhow::Result<Self> {
        Ok(if service.runs(Service::Data) {
            Self::Local(bank_data::alerts::Alerts::new(
                Module::Data.connect().await?,
            ))
        } else {
            Self::Remote(bank_identity::internal::ServiceClient::new()?)
        })
    }
    async fn open_alerts(&self) -> anyhow::Result<serde_json::Value> {
        match self {
            Self::Local(alerts) => alerts.open_quality_alerts().await,
            Self::Remote(client) => {
                client
                    .get(Service::Data, "/internal/v1/data/quality/open-alerts", None)
                    .await
            }
        }
    }
}
async fn monitoring_work(
    monitoring: bank_controls::monitoring::Monitoring,
    quality: QualityReads,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        if *stop.borrow() {
            return;
        }
        let paged = match quality.open_alerts().await {
            Ok(open) => monitoring.page_tick(&open).await.map(|_| ()),
            Err(error) => Err(error),
        };
        if paged.is_err() {
            tracing::warn!(code = "PAGING_PENDING", "on-call paging awaits recovery");
        }
        if monitoring.tick(500).await.is_err() {
            tracing::warn!(
                code = "MONITORING_PENDING",
                "transaction monitoring awaits recovery"
            );
        }
        tokio::select! {_=stop.changed()=>return,_=tokio::time::sleep(Duration::from_secs(5))=>{}}
    }
}
/// Data service: notifications every 5 s, data-quality scan and warehouse ingestion every 30 s.
async fn operations_work(
    alerts: bank_data::alerts::Alerts,
    warehouse: bank_data::analytics::Warehouse,
    sources: bank_data::quality::QualitySources,
    mut stop: watch::Receiver<bool>,
) {
    let mut pass: u64 = 0;
    loop {
        if *stop.borrow() {
            return;
        }
        if alerts.derive(200).await.is_err() || alerts.deliver(200).await.is_err() {
            tracing::warn!(
                code = "NOTIFICATION_PENDING",
                "notification work awaits recovery"
            );
        }
        if pass.is_multiple_of(6) && alerts.quality_scan(&sources).await.is_err() {
            tracing::warn!(
                code = "DATA_QUALITY_PENDING",
                "data-quality scan awaits recovery"
            );
        }
        if pass.is_multiple_of(6) && warehouse.ingest_due(30.0).await.is_err() {
            tracing::warn!(
                code = "ANALYTICS_INGESTION_PENDING",
                "warehouse ingestion awaits recovery"
            );
        }
        pass += 1;
        tokio::select! {_=stop.changed()=>return,_=tokio::time::sleep(Duration::from_secs(5))=>{}}
    }
}
/// WP-25 statement cycle: the latest closed month per account, only once its finance basis is ready.
async fn statement_work(
    records: bank_documents::statements::Records,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        if *stop.borrow() {
            return;
        }
        match records.generate_due(100).await {
            Ok(created) if created > 0 => {
                tracing::info!(created, "period statements published")
            }
            Ok(_) => {}
            Err(_) => tracing::warn!(
                code = "STATEMENT_CYCLE_PENDING",
                "statement cycle awaits recovery"
            ),
        }
        tokio::select! {_=stop.changed()=>return,_=tokio::time::sleep(Duration::from_secs(60))=>{}}
    }
}
/// WP-33 authenticated partner callbacks: drains due deliveries, then polls every 2 seconds.
async fn partner_callback_work(
    partners: bank_identity::consents::Partners,
    mut stop: watch::Receiver<bool>,
) {
    let http = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(client) => client,
        Err(_) => return,
    };
    loop {
        if *stop.borrow() {
            return;
        }
        loop {
            match partners.deliver_callback(&http).await {
                Ok(true) => continue,
                Ok(false) => break,
                Err(_) => {
                    tracing::warn!(
                        code = "PARTNER_CALLBACK_PENDING",
                        "partner callback delivery awaits recovery"
                    );
                    break;
                }
            }
        }
        tokio::select! {_=stop.changed()=>return,_=tokio::time::sleep(Duration::from_secs(2))=>{}}
    }
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    // P5 (ADR 0003): BANK_SERVICE selects one domain service's jobs, outboxes and consumers (default `all`).
    let service = Service::from_env()?;
    let config = Config::load(service.worker_port())?;
    let broker = Broker::connect(&config.broker_url).await?;
    // Every worker declares the whole consumer topology before relaying, so an event published by one service's
    // worker always has its queue even if the consuming service's worker has not started yet.
    broker.declare(&subscriptions()).await?;
    // A decoupled service connects only the modules it may use (P5, ADR 0003); the rest it never touches.
    let mut stores = Vec::new();
    for module in [
        Module::Platform,
        Module::Identity,
        Module::Core,
        Module::Controls,
        Module::Journeys,
        Module::Payments,
        Module::Finance,
        Module::Documents,
        Module::Data,
        Module::Simulator,
    ] {
        if service.may_use(module) {
            stores.push(EventStore::new(module.connect().await?, module));
        }
    }
    let store = |module: Module| stores.iter().find(|s| s.module == module).cloned();
    let platform = store(Module::Platform)
        .expect("every service uses the platform runtime")
        .pool;
    let jobs = |kinds: &[&str]| {
        service
            .job_kinds()
            .is_none_or(|own| kinds.iter().any(|k| own.iter().any(|o| o == k)))
    };
    let journeys =
        match service.runs(Service::Onboarding) || jobs(&["journey.onboard", "profile.contact"]) {
            true => Some(bank_journeys::local().await?),
            false => None,
        };
    let payments = match service.runs(Service::Payments) {
        true => Some(bank_payments::local().await?),
        false => None,
    };
    let finance = match service.runs(Service::Finance) {
        true => Some(bank_finance::local().await?),
        false => None,
    };
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    let (stop, receiver) = watch::channel(false);
    let mut tasks = JoinSet::new();
    if let (true, Some(journeys)) = (service.runs(Service::Onboarding), &journeys) {
        tasks.spawn(onboarding_work(journeys.clone(), receiver.clone()));
    }
    if let Some(payments) = &payments {
        tasks.spawn(payment_work(payments.clone(), receiver.clone()));
    }
    if let Some(finance) = &finance {
        tasks.spawn(finance_work(finance.clone(), receiver.clone()));
        let (finance, cases_broker, cases_stop) =
            (finance.clone(), broker.clone(), receiver.clone());
        tasks.spawn(async move {
            while finance_cases(finance.clone(), cases_broker.clone(), cases_stop.clone())
                .await
                .is_err()
                && !*cases_stop.borrow()
            {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }
    if service.runs(Service::Ledger) {
        tasks.spawn(ledger_work(receiver.clone()));
    }
    if service.runs(Service::Controls) {
        let controls = Module::Controls.connect().await?;
        tasks.spawn(control_work(
            bank_controls::checks::Checks::new(controls.clone())?,
            receiver.clone(),
        ));
        tasks.spawn(partner_callback_work(
            bank_identity::consents::Partners::new(Module::Identity.connect().await?),
            receiver.clone(),
        ));
        tasks.spawn(monitoring_work(
            bank_controls::monitoring::Monitoring::new(controls.clone()),
            QualityReads::new(service).await?,
            receiver.clone(),
        ));
        for index in [7, 9, 10] {
            let (pool, reaction_broker, reaction_stop) =
                (controls.clone(), broker.clone(), receiver.clone());
            tasks.spawn(async move {
                while controls_reaction(
                    pool.clone(),
                    reaction_broker.clone(),
                    reaction_stop.clone(),
                    index,
                )
                .await
                .is_err()
                    && !*reaction_stop.borrow()
                {
                    tracing::warn!(
                        code = "CONTROLS_CONSUMER_RECONNECT",
                        index,
                        "restarting controls reaction consumer"
                    );
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            });
        }
        let (monitoring, ledger, postings_broker, postings_stop) = (
            bank_controls::monitoring::Monitoring::new(controls),
            LedgerReads::new(service).await?,
            broker.clone(),
            receiver.clone(),
        );
        tasks.spawn(async move {
            while record_postings(
                monitoring.clone(),
                ledger.clone(),
                postings_broker.clone(),
                postings_stop.clone(),
            )
            .await
            .is_err()
                && !*postings_stop.borrow()
            {
                tracing::warn!(
                    code = "MONITORING_CONSUMER_RECONNECT",
                    "restarting monitoring projection consumer"
                );
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }
    if service.runs(Service::Documents) {
        let records = bank_documents::statements::Records::new(
            Module::Documents.connect().await?,
            LedgerReads::new(service).await?,
        );
        tasks.spawn(statement_work(records.clone(), receiver.clone()));
        let (accounts_broker, accounts_stop) = (broker.clone(), receiver.clone());
        tasks.spawn(async move {
            while record_accounts(
                records.clone(),
                accounts_broker.clone(),
                accounts_stop.clone(),
            )
            .await
            .is_err()
                && !*accounts_stop.borrow()
            {
                tracing::warn!(
                    code = "DOCUMENTS_CONSUMER_RECONNECT",
                    "restarting documents account projection consumer"
                );
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }
    let projections = service.runs(Service::Data);
    let mut core_data = None;
    let mut data = None;
    if projections {
        let pool = Module::Data.connect().await?;
        tasks.spawn(operations_work(
            bank_data::alerts::Alerts::new(pool.clone()),
            bank_data::analytics::Warehouse::new(pool.clone()),
            bank_data::quality::QualitySources::new(service).await?,
            receiver.clone(),
        ));
        let (alerts, security_broker, security_stop) = (
            bank_data::alerts::Alerts::new(pool.clone()),
            broker.clone(),
            receiver.clone(),
        );
        tasks.spawn(async move {
            while react_to_security(
                alerts.clone(),
                security_broker.clone(),
                security_stop.clone(),
            )
            .await
            .is_err()
                && !*security_stop.borrow()
            {
                tracing::warn!(
                    code = "SECURITY_CONSUMER_RECONNECT",
                    "restarting security reaction consumer"
                );
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        for index in [5, 6, 8] {
            let (alerts, reaction_broker, reaction_stop) = (
                bank_data::alerts::Alerts::new(pool.clone()),
                broker.clone(),
                receiver.clone(),
            );
            tasks.spawn(async move {
                while data_reaction(
                    alerts.clone(),
                    reaction_broker.clone(),
                    reaction_stop.clone(),
                    index,
                )
                .await
                .is_err()
                    && !*reaction_stop.borrow()
                {
                    tracing::warn!(
                        code = "DATA_CONSUMER_RECONNECT",
                        index,
                        "restarting data reaction consumer"
                    );
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            });
        }
        core_data = Some(std::sync::Arc::new(bank_data::Data::new(
            pool,
            // The ledger's records in process or through its internal API (P5).
            std::sync::Arc::new(LedgerReads::new(service).await?),
        )));
        data = store(Module::Data);
    }
    // Each worker relays only the outboxes of the modules its service owns.
    let owned: Vec<&str> = service.modules().iter().map(|m| m.name()).collect();
    let relayed: Vec<EventStore> = stores
        .iter()
        .filter(|s| owned.contains(&s.module.name()))
        .cloned()
        .collect();
    tasks.spawn(relay(relayed, broker.clone(), receiver.clone()));
    let kinds = service.job_kinds();
    if kinds.as_ref().is_none_or(|k| !k.is_empty()) {
        tasks.spawn(work(
            Operations::new(platform),
            payments,
            finance,
            broker.clone(),
            journeys,
            kinds,
            receiver.clone(),
        ));
    }
    let core_broker = broker.clone();
    let core_stop = receiver.clone();
    tasks.spawn(async move {
        let Some(core_data) = core_data else {
            return;
        };
        loop {
            if project_core(core_data.clone(), core_broker.clone(), core_stop.clone())
                .await
                .is_ok()
                || *core_stop.borrow()
            {
                break;
            }
            tracing::warn!(
                code = "CORE_CONSUMER_RECONNECT",
                "restarting Core projection consumer"
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    tasks.spawn(async move {
        let Some(data) = data else {
            return;
        };
        loop {
            if project(data.clone(), broker.clone(), receiver.clone())
                .await
                .is_ok()
                || *receiver.borrow()
            {
                break;
            }
            tracing::warn!(
                code = "CONSUMER_RECONNECT",
                "restarting durable projection consumer"
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    let name = if service == Service::All {
        "bank-worker"
    } else {
        service.deployable()
    };
    tracing::info!(address=%config.bind, service=name, "starting synthetic local worker");
    axum::serve(listener, health::router(config, name))
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            let _ = stop.send(true);
        })
        .await?;
    while tasks.join_next().await.is_some() {}
    Ok(())
}
