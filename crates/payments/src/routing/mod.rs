//! WP-39 routing (template with two simulated providers, user decision 2026-11-18). Route decisions are made in SQL by
//! `payments.route_decide` from the active policy version (and recorded with the shadow policy's choice); measured
//! provider health comes from recorded decisions and attempt-scoped receipts. Fallback happens only after the current
//! provider's signed non-execution and Core's verification of it (see `submission::reroute`). Benefit against a real
//! baseline is not claimed: the shadow report labels its baseline as local simulator only.
use crate::Payments;
use anyhow::Result;
use bank_platform::domain::{ActorContext, TrustContext};
use serde_json::Value;

/// A routing statement run with the grants controls reported for it (P5 step 8A): `$n` carries them.
pub(crate) fn granted(call: &str, grants: usize) -> String {
    format!(
        "WITH actor AS MATERIALIZED (SELECT set_config('bank.actor_grants',${grants},true)) SELECT {call} FROM actor"
    )
}

impl Payments {
    /// The actor as payments' SQL records it, the person controls links to it, and the person's current unscoped
    /// role grants for the statement.
    pub(crate) async fn staff_identity(
        &self,
        actor: &ActorContext,
    ) -> Result<(Value, uuid::Uuid, String)> {
        anyhow::ensure!(
            actor.trust == TrustContext::Workforce,
            "Workforce context required"
        );
        let (person, roles) = self.controls.current_roles(actor).await?;
        Ok((
            serde_json::to_value(actor)?,
            person.0,
            serde_json::json!({"personId": person.0, "roles": roles}).to_string(),
        ))
    }
    /// Policies, head, pending changes, measured health, shadow comparison and recent decisions.
    pub async fn routing_view(&self, actor: &ActorContext) -> Result<Value> {
        let (a, p, g) = self.staff_identity(actor).await?;
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(granted(
            "payments.routing_view($1,$2)",
            3,
        )))
        .bind(a)
        .bind(p)
        .bind(g)
        .fetch_one(&self.pool)
        .await?)
    }
}
