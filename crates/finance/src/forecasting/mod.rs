//! WP-40 liquidity forecasting. A forecast combines three recorded inputs: the WP-24 liquidity observation (only fresh
//! signed evidence against fresh Core positions counts as confirmed funds), the warehouse watermark, and daily
//! settlement outflow history from WP-37 facts at a fixed cut. `finance.forecast_compute` is pure, so a forecast is
//! reproduced by recomputing it from the stored inputs and the same fact cut. Each forecast is evaluated against the
//! active versioned policy: a breach restricts the policy's restricted actions and opens an owned Finance case; a
//! degraded forecast (no confirmed funds) escalates but can never justify an automated action.
//!
//! P5 step 7A: the history and watermark come from data (`bank_data::liquidity`), staff checks read the role facts
//! controls reports for one statement (`bank.actor_grants`), escalation cases are requested by event and their states
//! kept from controls' `case.changed` (`CASES_CONSUMER`).
use crate::Finance;
use anyhow::{Result, ensure};
use bank_platform::{
    database::Module,
    domain::{ActorContext, EventEnvelope, TrustContext},
    events::EventStore,
};
use serde_json::{Value, json};
use uuid::Uuid;

/// Controls' case states for finance's escalation cases.
pub const CASES_CONSUMER: &str = "finance-cases-v1";

/// Sets the actor's grants for the one statement that follows (`finance.actor_grants`).
pub(crate) fn granted(call: &str, grants: usize) -> String {
    format!(
        "WITH actor AS MATERIALIZED (SELECT set_config('bank.actor_grants',${grants},true)) SELECT {call} FROM actor"
    )
}

pub(crate) fn forecast_service_actor() -> ActorContext {
    ActorContext {
        issuer: "urn:piggybank:finance".into(),
        subject: "liquidity-forecast".into(),
        client_id: "bank-worker".into(),
        trust: TrustContext::Service,
        person_id: None,
        represented_party: None,
        roles: vec![],
    }
}

impl Finance {
    /// The actor as finance's SQL records it, the person controls links to it, and the grants for the statement.
    pub(crate) async fn liquidity_identity(
        &self,
        actor: &ActorContext,
    ) -> Result<(Value, Uuid, String)> {
        ensure!(
            actor.trust == TrustContext::Workforce,
            "Workforce context required"
        );
        let (person, roles) = self.controls.current_roles(actor).await?;
        Ok((
            serde_json::to_value(actor)?,
            person.0,
            json!({"personId": person.0, "roles": roles}).to_string(),
        ))
    }
    async fn record_forecast(
        &self,
        actor: Value,
        person: Option<Uuid>,
        grants: String,
    ) -> Result<Value> {
        let positions = self.core.positions().await?;
        let observation = self.observe_liquidity(&positions).await?.view;
        let plan: Value = sqlx::query_scalar("SELECT finance.forecast_plan()")
            .fetch_one(&self.pool)
            .await?;
        let mut facts = self.liquidity.facts(&json!([plan])).await?;
        let facts = json!({
            "observedAt": facts["observedAt"].take(),
            "history": facts["histories"][0].take(),
            "watermark": facts["watermark"].take(),
        });
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(granted(
            "finance.record_forecast($1,$2,$3,$4)",
            5,
        )))
        .bind(actor)
        .bind(person)
        .bind(serde_json::to_value(&observation)?)
        .bind(facts)
        .bind(grants)
        .fetch_one(&self.pool)
        .await?)
    }
    /// A Finance maker or approver runs a forecast now.
    pub async fn run_forecast(&self, actor: &ActorContext) -> Result<Value> {
        let (a, p, g) = self.liquidity_identity(actor).await?;
        self.record_forecast(a, Some(p), g).await
    }
    /// Worker: records a forecast only when the active policy schedules them and the last one is old enough.
    pub async fn forecast_tick(&self) -> Result<bool> {
        let due: Option<bool> = sqlx::query_scalar("SELECT finance.forecast_due()")
            .fetch_one(&self.pool)
            .await?;
        if !due.unwrap_or(false) {
            return Ok(false);
        }
        self.record_forecast(
            serde_json::to_value(forecast_service_actor())?,
            None,
            String::new(),
        )
        .await?;
        Ok(true)
    }
    pub async fn forecast(&self, actor: &ActorContext, id: Uuid) -> Result<Value> {
        let (a, p, g) = self.liquidity_identity(actor).await?;
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(granted(
            "finance.forecast($1,$2,$3)",
            4,
        )))
        .bind(a)
        .bind(p)
        .bind(id)
        .bind(g)
        .fetch_one(&self.pool)
        .await?)
    }
    /// Recomputes forecast `id` from its stored inputs and data's history at the forecast's own fact cut.
    pub async fn reproduce_forecast(&self, actor: &ActorContext, id: Uuid) -> Result<Value> {
        let (a, p, g) = self.liquidity_identity(actor).await?;
        let request: Value = sqlx::query_scalar("SELECT finance.forecast_history_request($1)")
            .bind(id)
            .fetch_one(&self.pool)
            .await?;
        let mut facts = self.liquidity.facts(&json!([request])).await?;
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(granted(
            "finance.reproduce_forecast($1,$2,$3,$4)",
            5,
        )))
        .bind(a)
        .bind(p)
        .bind(id)
        .bind(facts["histories"][0].take())
        .bind(g)
        .fetch_one(&self.pool)
        .await?)
    }
    /// Policies, recent forecasts, restrictions, automated actions and outcomes against actual outflow.
    pub async fn liquidity_view(&self, actor: &ActorContext) -> Result<Value> {
        let (a, p, g) = self.liquidity_identity(actor).await?;
        let requests: Value = sqlx::query_scalar("SELECT finance.outcome_requests()")
            .fetch_one(&self.pool)
            .await?;
        let mut actuals = serde_json::Map::new();
        if let Some(list) = requests.as_array().filter(|list| !list.is_empty()) {
            let windows: Vec<Value> = list
                .iter()
                .map(|r| json!({"businessDate": r["businessDate"], "days": r["days"], "kinds": r["kinds"]}))
                .collect();
            let facts = self.liquidity.facts(&Value::Array(windows)).await?;
            for (request, history) in list
                .iter()
                .zip(facts["histories"].as_array().into_iter().flatten())
            {
                if let (Some(id), Some(outflow)) = (
                    request["forecastId"].as_str(),
                    history["series"][0]["outflowMinor"].as_str(),
                ) {
                    actuals.insert(id.to_owned(), json!(outflow));
                }
            }
        }
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(granted(
            "finance.liquidity_view($1,$2,$3)",
            4,
        )))
        .bind(a)
        .bind(p)
        .bind(Value::Object(actuals))
        .bind(g)
        .fetch_one(&self.pool)
        .await?)
    }
    pub async fn propose_liquidity_policy(
        &self,
        actor: &ActorContext,
        document: &Value,
    ) -> Result<Value> {
        let (a, p, g) = self.liquidity_identity(actor).await?;
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(granted(
            "finance.propose_liquidity_policy($1,$2,$3)",
            4,
        )))
        .bind(a)
        .bind(p)
        .bind(document)
        .bind(g)
        .fetch_one(&self.pool)
        .await?)
    }
    pub async fn decide_liquidity_policy(
        &self,
        actor: &ActorContext,
        version: i32,
        approve: bool,
    ) -> Result<Value> {
        let (a, p, g) = self.liquidity_identity(actor).await?;
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(granted(
            "finance.decide_liquidity_policy($1,$2,$3,$4)",
            5,
        )))
        .bind(a)
        .bind(p)
        .bind(version)
        .bind(approve)
        .bind(g)
        .fetch_one(&self.pool)
        .await?)
    }
    /// Keeps controls' state of finance's own escalation cases (`case.changed`), newest version first; other cases
    /// are ignored and anything unregistered is quarantined. Idempotent, so redelivery is harmless.
    pub async fn case_changed(&self, event: &EventEnvelope) -> Result<bool> {
        let store = EventStore::new(self.pool.clone(), Module::Finance);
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
            sqlx::query_scalar("SELECT finance.record_case_state($1,$2,$3)")
                .bind(case)
                .bind(state)
                .bind(event.aggregate_version)
                .fetch_one(&self.pool)
                .await?,
        )
    }
}
