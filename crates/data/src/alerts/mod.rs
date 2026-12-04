//! WP-26 data-quality alerts, projection repair and safe notifications. Everything here writes only the
//! Data schema (and owned cases); balances and journals stay Core-only.
use anyhow::{Result, ensure};
use bank_controls::authority::Authority;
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

/// data's queue for controls' `person.linked` (its identity projection, P5 step 5C).
pub const IDENTITY_CONSUMER: &str = "data-identity-v1";

/// data's queue for documents' announcements it turns into customer notices (P5 step 5D).
pub const NOTICES_CONSUMER: &str = "data-notices-v1";

/// data's queue for controls' `case.changed`: the state of its quality alerts' cases (P5 step 5F).
pub const CASES_CONSUMER: &str = "data-cases-v1";

#[derive(Clone)]
pub struct Alerts {
    pub pool: PgPool,
}
/// The actor as data's SQL records it, the person controls links to it, and the facts the SQL checks for one
/// statement (`bank.actor_grants`, P5 step 5B): that person and their current unscoped role grants from controls.
pub(crate) async fn actor_person(
    controls: &Authority,
    actor: &ActorContext,
    trust: TrustContext,
) -> Result<(Value, Uuid, String)> {
    ensure!(actor.trust == trust, "Trust context mismatch");
    let (person, roles) = match trust {
        TrustContext::Workforce => controls.roles(actor).await?,
        _ => (controls.person(actor).await?, Vec::new()),
    };
    let grants = serde_json::json!({"personId": person.0, "roles": roles}).to_string();
    Ok((serde_json::to_value(actor)?, person.0, grants))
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
    /// Queues the notices for documents' `statement.published` and `data-request.completed`, exactly once per event.
    pub async fn document_notice(&self, event: &EventEnvelope) -> Result<bool> {
        let store = EventStore::new(self.pool.clone(), Module::Data);
        let field = |name: &str| event.data.get(name).and_then(Value::as_str);
        let id = |name: &str| field(name).and_then(|v| Uuid::parse_str(v).ok());
        let registered = event.schema_version == 1 && event.producer == "documents";
        let statement = (
            id("versionId"),
            id("accountId"),
            field("periodStart").and_then(|v| v.parse::<chrono::NaiveDate>().ok()),
            event
                .data
                .get("owners")
                .and_then(|v| serde_json::from_value::<Vec<Uuid>>(v.clone()).ok())
                .filter(|o| !o.is_empty()),
        );
        let request = (id("requestId"), id("personId"), field("kind"));
        let query = match (event.event_type.as_str(), statement, request) {
            (
                "statement.published",
                (Some(version), Some(account), Some(period), Some(owners)),
                _,
            ) if registered => sqlx::query("SELECT data.statement_published($1,$2,$3,$4)")
                .bind(version)
                .bind(account)
                .bind(period)
                .bind(owners),
            ("data-request.completed", _, (Some(request), Some(person), Some(kind)))
                if registered =>
            {
                sqlx::query("SELECT data.data_request_completed($1,$2,$3)")
                    .bind(request)
                    .bind(person)
                    .bind(kind.to_owned())
            }
            _ => {
                store
                    .quarantine(NOTICES_CONSUMER, event, "INVALID_DOCUMENTS_NOTICE")
                    .await?;
                return Ok(false);
            }
        };
        let Some(mut consumption) = store.begin(NOTICES_CONSUMER, event).await? else {
            return Ok(true);
        };
        query.execute(&mut *consumption.tx).await?;
        consumption.finish().await?;
        Ok(true)
    }
    /// Records controls' `person.linked` in data's identity projection (P5 step 5C), exactly once per link.
    pub async fn person_linked(&self, event: &EventEnvelope) -> Result<bool> {
        let store = EventStore::new(self.pool.clone(), Module::Data);
        let field = |name: &str| event.data.get(name).and_then(Value::as_str);
        let fact = (
            field("issuer").filter(|v| !v.is_empty()),
            field("subject").filter(|v| !v.is_empty()),
            field("personId").and_then(|v| Uuid::parse_str(v).ok()),
        );
        let (Some(issuer), Some(subject), Some(person)) = fact else {
            store
                .quarantine(IDENTITY_CONSUMER, event, "INVALID_PERSON_LINK")
                .await?;
            return Ok(false);
        };
        if event.schema_version != 1
            || event.producer != "controls"
            || event.event_type != "person.linked"
        {
            store
                .quarantine(IDENTITY_CONSUMER, event, "UNREGISTERED_CONTROLS_EVENT")
                .await?;
            return Ok(false);
        }
        let Some(mut consumption) = store.begin(IDENTITY_CONSUMER, event).await? else {
            return Ok(true);
        };
        sqlx::query("SELECT data.record_identity_person($1,$2,$3)")
            .bind(issuer)
            .bind(subject)
            .bind(person)
            .execute(&mut *consumption.tx)
            .await?;
        consumption.finish().await?;
        Ok(true)
    }
    /// Keeps the state of a quality alert's case from controls' `case.changed`. Only a newer case version replaces it,
    /// so redelivery and reordering are harmless; cases of other kinds are ignored.
    pub async fn case_changed(&self, event: &EventEnvelope) -> Result<bool> {
        let store = EventStore::new(self.pool.clone(), Module::Data);
        if event.schema_version != 1
            || event.producer != "controls"
            || event.event_type != "case.changed"
        {
            store
                .quarantine(CASES_CONSUMER, event, "UNREGISTERED_CONTROLS_EVENT")
                .await?;
            return Ok(false);
        }
        let state = event.data.get("state").and_then(Value::as_str);
        let case = event
            .data
            .get("caseId")
            .and_then(Value::as_str)
            .and_then(|v| Uuid::parse_str(v).ok());
        let (Some(case), Some(state)) = (case.filter(|c| *c == event.aggregate_id), state) else {
            store
                .quarantine(CASES_CONSUMER, event, "INVALID_CASE_FACT")
                .await?;
            return Ok(false);
        };
        Ok(
            sqlx::query_scalar("SELECT data.record_case_state($1,$2,$3)")
                .bind(case)
                .bind(state)
                .bind(event.aggregate_version)
                .fetch_one(&self.pool)
                .await?,
        )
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
    /// Opens and clears alerts by comparing the owners' facts with data's projections (P5 step 5E).
    pub async fn quality_scan(&self, sources: &crate::quality::QualitySources) -> Result<Value> {
        let candidates = self.scalar("SELECT data.quality_candidates()").await?;
        let facts = sources.facts(&candidates).await?;
        Ok(sqlx::query_scalar("SELECT data.quality_scan($1)")
            .bind(facts)
            .fetch_one(&self.pool)
            .await?)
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
    /// The quality view: freshness from the ledger's facts, alerts and repairs from data's tables.
    pub async fn quality_view(
        &self,
        controls: &Authority,
        actor: &ActorContext,
        sources: &crate::quality::QualitySources,
    ) -> Result<Value> {
        let (a, p, g) = actor_person(controls, actor, TrustContext::Workforce).await?;
        let candidates = self.scalar("SELECT data.quality_candidates()").await?;
        let facts = serde_json::json!({"ledger": sources.ledger(&candidates).await?});
        Ok(sqlx::query_scalar(
            "WITH actor AS MATERIALIZED (SELECT set_config('bank.actor_grants',$4,true)) SELECT data.quality_view($1,$2,$3) FROM actor",
        )
        .bind(a)
        .bind(p)
        .bind(facts)
        .bind(&g)
        .fetch_one(&self.pool)
        .await?)
    }
    /// Rebuilds a batch's projected rows from the ledger's repair source; never writes balances.
    pub async fn repair(
        &self,
        controls: &Authority,
        actor: &ActorContext,
        batch: Uuid,
        sources: &crate::quality::QualitySources,
    ) -> Result<Value> {
        let (a, p, g) = actor_person(controls, actor, TrustContext::Workforce).await?;
        let source = sources.repair_source(batch).await?;
        Ok(sqlx::query_scalar(
            "WITH actor AS MATERIALIZED (SELECT set_config('bank.actor_grants',$5,true)) SELECT data.repair_projection($1,$2,$3,$4) FROM actor",
        )
        .bind(a)
        .bind(p)
        .bind(batch)
        .bind(source)
        .bind(&g)
        .fetch_one(&self.pool)
        .await?)
    }
    pub async fn acknowledge(
        &self,
        controls: &Authority,
        actor: &ActorContext,
        alert: Uuid,
        note: &str,
    ) -> Result<Value> {
        let (a, p, g) = actor_person(controls, actor, TrustContext::Workforce).await?;
        Ok(
            sqlx::query_scalar(
                "WITH actor AS MATERIALIZED (SELECT set_config('bank.actor_grants',$5,true)) SELECT data.acknowledge_quality_alert($1,$2,$3,$4) FROM actor",
            )
                .bind(a)
                .bind(p)
                .bind(alert)
                .bind(note)
                .bind(&g)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    pub async fn messages(&self, controls: &Authority, actor: &ActorContext) -> Result<Value> {
        let (a, p, g) = actor_person(controls, actor, TrustContext::Customer).await?;
        Ok(sqlx::query_scalar(
                "WITH actor AS MATERIALIZED (SELECT set_config('bank.actor_grants',$3,true)) SELECT data.customer_messages($1,$2) FROM actor",
            )
            .bind(a)
            .bind(p)
            .bind(&g)
                .fetch_one(&self.pool)
            .await?)
    }
    pub async fn set_preference(
        &self,
        controls: &Authority,
        actor: &ActorContext,
        purpose: &str,
        enabled: bool,
    ) -> Result<Value> {
        let (a, p, g) = actor_person(controls, actor, TrustContext::Customer).await?;
        Ok(
            sqlx::query_scalar(
                "WITH actor AS MATERIALIZED (SELECT set_config('bank.actor_grants',$5,true)) SELECT data.set_notification_preference($1,$2,$3,$4) FROM actor",
            )
                .bind(a)
                .bind(p)
                .bind(purpose)
                .bind(enabled)
                .bind(&g)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    pub async fn notifications(&self, controls: &Authority, actor: &ActorContext) -> Result<Value> {
        let (a, p, g) = actor_person(controls, actor, TrustContext::Workforce).await?;
        Ok(sqlx::query_scalar(
                "WITH actor AS MATERIALIZED (SELECT set_config('bank.actor_grants',$3,true)) SELECT data.staff_notifications($1,$2) FROM actor",
            )
            .bind(a)
            .bind(p)
            .bind(&g)
                .fetch_one(&self.pool)
            .await?)
    }
    pub async fn set_channel(
        &self,
        controls: &Authority,
        actor: &ActorContext,
        channel: &str,
        available: bool,
        reason: &str,
    ) -> Result<Value> {
        let (a, p, g) = actor_person(controls, actor, TrustContext::Workforce).await?;
        Ok(
            sqlx::query_scalar(
                "WITH actor AS MATERIALIZED (SELECT set_config('bank.actor_grants',$6,true)) SELECT data.set_notification_channel($1,$2,$3,$4,$5) FROM actor",
            )
                .bind(a)
                .bind(p)
                .bind(channel)
                .bind(available)
                .bind(reason)
                .bind(&g)
                .fetch_one(&self.pool)
                .await?,
        )
    }
}
