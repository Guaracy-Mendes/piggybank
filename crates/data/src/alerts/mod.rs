//! WP-26 data-quality alerts, projection repair and safe notifications. Everything here writes only the
//! Data schema (and owned cases); balances and journals stay Core-only.
use anyhow::{Result, ensure};
use bank_controls::entitlements::Entitlements;
use bank_platform::{
    database::Module,
    domain::{ActorContext, EventEnvelope, TrustContext},
    events::EventStore,
};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

/// data's queue for other services' decisions it applies to its own tables (P5): controls' `recovery.completed`
/// and documents' `data-request.restricted`.
pub const SECURITY_CONSUMER: &str = "data-security-v1";

#[derive(Clone)]
pub struct Alerts {
    pub pool: PgPool,
}
pub(crate) async fn actor_person(
    controls: &Entitlements,
    actor: &ActorContext,
    trust: TrustContext,
) -> Result<(Value, Uuid)> {
    ensure!(actor.trust == trust, "Trust context mismatch");
    Ok((
        serde_json::to_value(actor)?,
        controls.person(actor).await?.0,
    ))
}
impl Alerts {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
    /// Open quality alerts, as controls' paging needs them (P5: controls no longer reads data's tables).
    pub async fn open_quality_alerts(&self) -> Result<Value> {
        self.scalar("SELECT data.open_quality_alerts()").await
    }
    /// Applies an event from the security queue (`SECURITY_CONSUMER`); anything unregistered is quarantined.
    pub async fn security_event(&self, event: &EventEnvelope) -> Result<bool> {
        if event.producer == "documents" {
            self.restriction_decided(event).await
        } else {
            self.recovery_completed(event).await
        }
    }
    /// Applies documents' processing-restriction decision (`data-request.restricted`) to data's restrictions and
    /// preferences, exactly once per event.
    pub async fn restriction_decided(&self, event: &EventEnvelope) -> Result<bool> {
        let store = EventStore::new(self.pool.clone(), Module::Data);
        if event.schema_version != 1
            || event.producer != "documents"
            || event.event_type != "data-request.restricted"
        {
            store
                .quarantine(SECURITY_CONSUMER, event, "UNREGISTERED_DOCUMENTS_EVENT")
                .await?;
            return Ok(false);
        }
        let field = |name: &str| event.data.get(name).and_then(Value::as_str);
        let purposes: Option<Vec<String>> = event
            .data
            .get("purposes")
            .and_then(|v| serde_json::from_value(v.clone()).ok());
        let (Some(request), Some(person), Some(purposes), Some(applied), Some(actor)) = (
            field("requestId").and_then(|v| Uuid::parse_str(v).ok()),
            field("personId").and_then(|v| Uuid::parse_str(v).ok()),
            purposes,
            field("appliedAt").and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok()),
            event.data.get("actor").filter(|v| v.is_object()),
        ) else {
            store
                .quarantine(SECURITY_CONSUMER, event, "INVALID_RESTRICTION_FACT")
                .await?;
            return Ok(false);
        };
        let Some(mut consumption) = store.begin(SECURITY_CONSUMER, event).await? else {
            return Ok(true);
        };
        sqlx::query("SELECT data.apply_processing_restriction($1,$2,$3,$4,$5)")
            .bind(request)
            .bind(person)
            .bind(purposes)
            .bind(actor)
            .bind(applied)
            .execute(&mut *consumption.tx)
            .await?;
        consumption.finish().await?;
        Ok(true)
    }
    /// Queues the customer's recovery notice from controls' `recovery.completed`, exactly once per event.
    pub async fn recovery_completed(&self, event: &EventEnvelope) -> Result<bool> {
        let store = EventStore::new(self.pool.clone(), Module::Data);
        if event.schema_version != 1
            || event.producer != "controls"
            || event.event_type != "recovery.completed"
        {
            store
                .quarantine(SECURITY_CONSUMER, event, "UNREGISTERED_CONTROLS_EVENT")
                .await?;
            return Ok(false);
        }
        let field = |name: &str| event.data.get(name).and_then(Value::as_str);
        let (Some(recovery), Some(person), Some(kind)) = (
            field("recoveryId").and_then(|v| Uuid::parse_str(v).ok()),
            field("personId").and_then(|v| Uuid::parse_str(v).ok()),
            field("kind"),
        ) else {
            store
                .quarantine(SECURITY_CONSUMER, event, "INVALID_RECOVERY_FACT")
                .await?;
            return Ok(false);
        };
        let Some(mut consumption) = store.begin(SECURITY_CONSUMER, event).await? else {
            return Ok(true);
        };
        sqlx::query("SELECT data.recovery_completed($1,$2,$3)")
            .bind(recovery)
            .bind(person)
            .bind(kind)
            .execute(&mut *consumption.tx)
            .await?;
        consumption.finish().await?;
        Ok(true)
    }
    async fn scalar(&self, sql: &'static str) -> Result<Value> {
        Ok(sqlx::query_scalar(sql).fetch_one(&self.pool).await?)
    }
    /// Worker: open owned alerts/cases for current findings and clear resolved ones.
    pub async fn quality_scan(&self) -> Result<Value> {
        self.scalar("SELECT data.quality_scan()").await
    }
    /// Worker: queue deduplicated notifications from durable sources. Returns the number queued.
    pub async fn derive(&self, limit: i32) -> Result<i32> {
        Ok(sqlx::query_scalar("SELECT data.derive_notifications($1)")
            .bind(limit)
            .fetch_one(&self.pool)
            .await?)
    }
    /// Worker: synthetic capture with bounded retries.
    pub async fn deliver(&self, limit: i32) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT data.deliver_notifications($1)")
            .bind(limit)
            .fetch_one(&self.pool)
            .await?)
    }
    pub async fn quality_view(
        &self,
        controls: &Entitlements,
        actor: &ActorContext,
    ) -> Result<Value> {
        let (a, p) = actor_person(controls, actor, TrustContext::Workforce).await?;
        Ok(sqlx::query_scalar("SELECT data.quality_view($1,$2)")
            .bind(a)
            .bind(p)
            .fetch_one(&self.pool)
            .await?)
    }
    pub async fn repair(
        &self,
        controls: &Entitlements,
        actor: &ActorContext,
        batch: Uuid,
    ) -> Result<Value> {
        let (a, p) = actor_person(controls, actor, TrustContext::Workforce).await?;
        Ok(
            sqlx::query_scalar("SELECT data.repair_projection($1,$2,$3)")
                .bind(a)
                .bind(p)
                .bind(batch)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    pub async fn acknowledge(
        &self,
        controls: &Entitlements,
        actor: &ActorContext,
        alert: Uuid,
        note: &str,
    ) -> Result<Value> {
        let (a, p) = actor_person(controls, actor, TrustContext::Workforce).await?;
        Ok(
            sqlx::query_scalar("SELECT data.acknowledge_quality_alert($1,$2,$3,$4)")
                .bind(a)
                .bind(p)
                .bind(alert)
                .bind(note)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    pub async fn messages(&self, controls: &Entitlements, actor: &ActorContext) -> Result<Value> {
        let (a, p) = actor_person(controls, actor, TrustContext::Customer).await?;
        Ok(sqlx::query_scalar("SELECT data.customer_messages($1,$2)")
            .bind(a)
            .bind(p)
            .fetch_one(&self.pool)
            .await?)
    }
    pub async fn set_preference(
        &self,
        controls: &Entitlements,
        actor: &ActorContext,
        purpose: &str,
        enabled: bool,
    ) -> Result<Value> {
        let (a, p) = actor_person(controls, actor, TrustContext::Customer).await?;
        Ok(
            sqlx::query_scalar("SELECT data.set_notification_preference($1,$2,$3,$4)")
                .bind(a)
                .bind(p)
                .bind(purpose)
                .bind(enabled)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    pub async fn notifications(
        &self,
        controls: &Entitlements,
        actor: &ActorContext,
    ) -> Result<Value> {
        let (a, p) = actor_person(controls, actor, TrustContext::Workforce).await?;
        Ok(sqlx::query_scalar("SELECT data.staff_notifications($1,$2)")
            .bind(a)
            .bind(p)
            .fetch_one(&self.pool)
            .await?)
    }
    pub async fn set_channel(
        &self,
        controls: &Entitlements,
        actor: &ActorContext,
        channel: &str,
        available: bool,
        reason: &str,
    ) -> Result<Value> {
        let (a, p) = actor_person(controls, actor, TrustContext::Workforce).await?;
        Ok(
            sqlx::query_scalar("SELECT data.set_notification_channel($1,$2,$3,$4,$5)")
                .bind(a)
                .bind(p)
                .bind(channel)
                .bind(available)
                .bind(reason)
                .fetch_one(&self.pool)
                .await?,
        )
    }
}
