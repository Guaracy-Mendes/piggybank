//! WP-26 transaction monitoring and operations reporting. Patterns are evaluated over durable projected
//! journal facts; alerts are scoped to one economic episode and dispositioned by independent people.
use crate::entitlements::Entitlements;
use anyhow::{Result, ensure};
use bank_platform::{
    database::Module,
    domain::{ActorContext, EventEnvelope, TrustContext},
    events::EventStore,
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

/// controls' queue for the ledger's journal.batch-posted events (P5: monitoring's own projection of postings).
pub const MONITORING_CONSUMER: &str = "controls-monitoring-v1";

/// controls' queue for data's quality alerts: their cases are opened and closed here (P5 step 5F).
pub const DATA_QUALITY_CONSUMER: &str = "controls-data-quality-v1";
/// Finance's liquidity escalations ask controls to open their cases (P5 step 7A).
pub const FINANCE_CASES_CONSUMER: &str = "controls-finance-cases-v1";

#[derive(Clone)]
pub struct Monitoring {
    pub pool: PgPool,
}
async fn staff(controls: &Entitlements, actor: &ActorContext) -> Result<(Value, Uuid)> {
    ensure!(actor.trust == TrustContext::Workforce, "Workforce required");
    Ok((
        serde_json::to_value(actor)?,
        controls.person(actor).await?.0,
    ))
}
impl Monitoring {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
    /// Worker: evaluate each newly projected fact once per current rule. Returns alerts created.
    pub async fn tick(&self, limit: i32) -> Result<i32> {
        Ok(sqlx::query_scalar("SELECT controls.monitoring_tick($1)")
            .bind(limit)
            .fetch_one(&self.pool)
            .await?)
    }
    pub async fn scan(
        &self,
        controls: &Entitlements,
        actor: &ActorContext,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Value> {
        let (a, p) = staff(controls, actor).await?;
        Ok(
            sqlx::query_scalar("SELECT controls.monitoring_scan($1,$2,$3,$4)")
                .bind(a)
                .bind(p)
                .bind(from)
                .bind(to)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    pub async fn alerts(&self, controls: &Entitlements, actor: &ActorContext) -> Result<Value> {
        let (a, p) = staff(controls, actor).await?;
        Ok(
            sqlx::query_scalar("SELECT controls.monitoring_alerts_view($1,$2)")
                .bind(a)
                .bind(p)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    pub async fn propose(
        &self,
        controls: &Entitlements,
        actor: &ActorContext,
        alert: Uuid,
        disposition: &str,
        rationale: &str,
    ) -> Result<Value> {
        let (a, p) = staff(controls, actor).await?;
        Ok(
            sqlx::query_scalar("SELECT controls.propose_monitoring_disposition($1,$2,$3,$4,$5)")
                .bind(a)
                .bind(p)
                .bind(alert)
                .bind(disposition)
                .bind(rationale)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    pub async fn approve(
        &self,
        controls: &Entitlements,
        actor: &ActorContext,
        alert: Uuid,
    ) -> Result<Value> {
        let (a, p) = staff(controls, actor).await?;
        Ok(
            sqlx::query_scalar("SELECT controls.approve_monitoring_disposition($1,$2,$3)")
                .bind(a)
                .bind(p)
                .bind(alert)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    /// One REPEATABLE READ transaction: every count observes the same committed snapshot.
    async fn access(&self, a: &Value, p: Uuid, kind: &str) -> Result<()> {
        sqlx::query("SELECT controls.operations_access($1,$2,$3)")
            .bind(a)
            .bind(p)
            .bind(kind)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    /// The operations report. `facts` gathers every module's operations facts (`bank_platform::facts`), and runs only
    /// after the caller is authorized. Each module's counts are consistent; the report records what was gathered.
    pub async fn snapshot<F>(
        &self,
        controls: &Entitlements,
        actor: &ActorContext,
        facts: F,
    ) -> Result<Value>
    where
        F: AsyncFnOnce() -> Result<Value>,
    {
        let (a, p) = staff(controls, actor).await?;
        self.access(&a, p, "SNAPSHOT").await?;
        let facts = facts().await?;
        Ok(
            sqlx::query_scalar("SELECT controls.operations_snapshot($1,$2,$3)")
                .bind(a)
                .bind(p)
                .bind(facts)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    /// The trace of a durable identifier. `parts` gathers the other modules' trace parts
    /// (`{"<module>": ...}`), and runs only after the caller is authorized.
    pub async fn trace<F>(
        &self,
        controls: &Entitlements,
        actor: &ActorContext,
        id: Uuid,
        parts: F,
    ) -> Result<Value>
    where
        F: AsyncFnOnce(Uuid) -> Result<Value>,
    {
        let (a, p) = staff(controls, actor).await?;
        self.access(&a, p, "TRACE").await?;
        let parts = parts(id).await?;
        Ok(
            sqlx::query_scalar("SELECT controls.operation_trace($1,$2,$3,$4)")
                .bind(a)
                .bind(p)
                .bind(id)
                .bind(parts)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    /// Worker: open pages for critical sources and escalate unacknowledged pages to the secondary. `quality` is
    /// data's open quality alerts (`data.open_quality_alerts`).
    pub async fn page_tick(&self, quality: &Value) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT controls.page_tick($1)")
            .bind(quality)
            .fetch_one(&self.pool)
            .await?)
    }
    pub async fn pages(&self, controls: &Entitlements, actor: &ActorContext) -> Result<Value> {
        let (a, p) = staff(controls, actor).await?;
        Ok(sqlx::query_scalar("SELECT controls.pages_view($1,$2)")
            .bind(a)
            .bind(p)
            .fetch_one(&self.pool)
            .await?)
    }
    pub async fn acknowledge(
        &self,
        controls: &Entitlements,
        actor: &ActorContext,
        page: Uuid,
    ) -> Result<Value> {
        let (a, p) = staff(controls, actor).await?;
        Ok(
            sqlx::query_scalar("SELECT controls.acknowledge_page($1,$2,$3)")
                .bind(a)
                .bind(p)
                .bind(page)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    pub async fn set_oncall(
        &self,
        controls: &Entitlements,
        actor: &ActorContext,
        person: Uuid,
        tier: &str,
        active: bool,
    ) -> Result<Value> {
        let (a, p) = staff(controls, actor).await?;
        Ok(
            sqlx::query_scalar("SELECT controls.set_oncall($1,$2,$3,$4,$5)")
                .bind(a)
                .bind(p)
                .bind(person)
                .bind(tier)
                .bind(active)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    /// Whether an event is one this projection records; anything else is quarantined by `record_journal`.
    pub fn records(event: &EventEnvelope) -> bool {
        event.schema_version == 1
            && event.producer == "core"
            && event.event_type == "journal.batch-posted"
    }
    /// Records the customer-account postings of one journal batch, exactly once per event. `batch` is what the ledger
    /// returns for the event's batch (`bank_core::Core::monitoring_batch`).
    pub async fn record_journal(&self, event: &EventEnvelope, batch: &Value) -> Result<bool> {
        let store = EventStore::new(self.pool.clone(), Module::Controls);
        if !Self::records(event) || batch["batchId"] != serde_json::json!(event.aggregate_id) {
            store
                .quarantine(
                    MONITORING_CONSUMER,
                    event,
                    "UNREGISTERED_OR_MISMATCHED_JOURNAL_EVENT",
                )
                .await?;
            return Ok(false);
        }
        let Some(mut consumption) = store.begin(MONITORING_CONSUMER, event).await? else {
            return Ok(true);
        };
        sqlx::query("SELECT controls.record_postings($1,$2)")
            .bind(event.event_id.0)
            .bind(batch)
            .execute(&mut *consumption.tx)
            .await?;
        consumption.finish().await?;
        Ok(true)
    }
    /// Opens the case for data's `data-quality.detected` and closes it for `data-quality.acknowledged`, exactly once
    /// per event. A close for a case not opened yet fails, so the consumer retries it in place.
    pub async fn data_quality(&self, event: &EventEnvelope) -> Result<bool> {
        let store = EventStore::new(self.pool.clone(), Module::Controls);
        let field = |name: &str| event.data.get(name).and_then(Value::as_str);
        let id = |name: &str| field(name).and_then(|v| Uuid::parse_str(v).ok());
        let registered = event.schema_version == 1 && event.producer == "data";
        let query = match event.event_type.as_str() {
            "data-quality.detected" if registered => match (
                id("caseId"),
                id("alertId"),
                id("resourceId"),
                field("nextAction"),
                field("severity"),
            ) {
                (Some(case), Some(alert), Some(resource), Some(next), Some(severity)) => {
                    sqlx::query("SELECT controls.open_data_case($1,$2,$3,$4,$5)")
                        .bind(case)
                        .bind(alert)
                        .bind(resource)
                        .bind(next)
                        .bind(severity)
                }
                _ => {
                    return self
                        .refuse(&store, event, "INVALID_DATA_QUALITY_FACT")
                        .await;
                }
            },
            "data-quality.acknowledged" if registered => match (
                id("caseId"),
                event.data.get("actor").filter(|v| v.is_object()),
                id("personId"),
            ) {
                (Some(case), Some(actor), Some(person)) => {
                    sqlx::query("SELECT controls.close_data_case($1,$2,$3)")
                        .bind(case)
                        .bind(actor)
                        .bind(person)
                }
                _ => {
                    return self
                        .refuse(&store, event, "INVALID_DATA_QUALITY_FACT")
                        .await;
                }
            },
            _ => return self.refuse(&store, event, "UNREGISTERED_DATA_EVENT").await,
        };
        let Some(mut consumption) = store.begin(DATA_QUALITY_CONSUMER, event).await? else {
            return Ok(true);
        };
        query.execute(&mut *consumption.tx).await?;
        consumption.finish().await?;
        Ok(true)
    }
    async fn refuse(&self, store: &EventStore, event: &EventEnvelope, code: &str) -> Result<bool> {
        store.quarantine(DATA_QUALITY_CONSUMER, event, code).await?;
        Ok(false)
    }
    /// Applies finance's `liquidity-case.requested`: opens the escalation case with the id finance chose, exactly once
    /// per event. Anything else is quarantined.
    pub async fn liquidity_case(&self, event: &EventEnvelope) -> Result<bool> {
        let store = EventStore::new(self.pool.clone(), Module::Controls);
        let field = |name: &str| event.data.get(name).and_then(Value::as_str);
        let id = |name: &str| field(name).and_then(|v| Uuid::parse_str(v).ok());
        let registered = event.schema_version == 1
            && event.producer == "finance"
            && event.event_type == "liquidity-case.requested";
        let facts = (
            id("caseId").filter(|case| *case == event.aggregate_id),
            id("originId"),
            field("queue"),
            field("nextAction"),
            field("severity"),
        );
        let (true, (Some(case), Some(origin), Some(queue), Some(next), Some(severity))) =
            (registered, facts)
        else {
            store
                .quarantine(FINANCE_CASES_CONSUMER, event, "UNREGISTERED_FINANCE_CASE")
                .await?;
            return Ok(false);
        };
        let Some(mut consumption) = store.begin(FINANCE_CASES_CONSUMER, event).await? else {
            return Ok(true);
        };
        sqlx::query("SELECT controls.open_liquidity_case($1,$2,$3,$4,$5)")
            .bind(case)
            .bind(origin)
            .bind(queue)
            .bind(next)
            .bind(severity)
            .execute(&mut *consumption.tx)
            .await?;
        consumption.finish().await?;
        Ok(true)
    }
}
