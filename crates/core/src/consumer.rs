//! Owner-scoped consumer workspaces. All balances, orders and receipts are native Core facts.
//!
//! Controls' answers reach the SQL as facts (P5 step 9A): the person link it reports is recorded in core's projection
//! before each request, a new authorization's approval challenge is registered with controls once the statement has
//! recorded it, and the customer's step-up proof is bound (for a command) or checked (for a status read) by controls
//! and reported for the statement in `bank.step_up`.
use crate::Core;
use anyhow::{Result, ensure};
use bank_controls::ledger_port::{IntentChallenge, LedgerControls};
use bank_platform::domain::{ActorContext, TrustContext};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

/// A step-up fact for one statement: `WITH facts AS MATERIALIZED (SELECT set_config('bank.step_up',$1,true))`.
fn with_step_up(call: &str) -> String {
    format!(
        "WITH facts AS MATERIALIZED (SELECT set_config('bank.step_up',$1,true)) SELECT {call} FROM facts"
    )
}

impl Core {
    async fn record_link(&self, a: &ActorContext, person: Uuid) -> Result<()> {
        sqlx::query("SELECT core.record_identity_person($1,$2,$3)")
            .bind(&a.issuer)
            .bind(&a.subject)
            .bind(person)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    async fn consumer_read_person(
        &self,
        c: &LedgerControls,
        a: &ActorContext,
    ) -> Result<Option<Uuid>> {
        ensure!(
            a.trust == TrustContext::Customer,
            "Customer channel required"
        );
        let Some(person) = c.linked_person(a).await? else {
            return Ok(None);
        };
        self.record_link(a, person.0).await?;
        Ok(Some(person.0))
    }
    pub async fn consumer_token_read(&self, secret: &str, scope: &str) -> Result<Value> {
        Ok(sqlx::query_scalar("SELECT core.consumer_token_read($1,$2)")
            .bind(secret)
            .bind(scope)
            .fetch_one(&self.pool)
            .await?)
    }
    async fn consumer_person(
        &self,
        controls: &LedgerControls,
        actor: &ActorContext,
    ) -> Result<Uuid> {
        ensure!(
            actor.trust == TrustContext::Customer,
            "Customer channel required"
        );
        let person = controls.person(actor).await?.0;
        self.record_link(actor, person).await?;
        Ok(person)
    }
    /// The authorization's challenge, intent digest and expiry, when it is this customer's.
    async fn authorization_scope(
        &self,
        person: Uuid,
        id: Uuid,
    ) -> Result<Option<(Uuid, String, DateTime<Utc>)>> {
        Ok(sqlx::query("SELECT challenge_id,digest,expires_at FROM core.consumer_authorizations WHERE id=$1 AND person_id=$2")
            .bind(id).bind(person).fetch_optional(&self.pool).await?
            .map(|r| (r.get("challenge_id"), r.get("digest"), r.get("expires_at"))))
    }
    /// Registers with controls the approval challenge of an authorization the statement just recorded.
    async fn register_challenge(
        &self,
        c: &LedgerControls,
        a: &ActorContext,
        person: Uuid,
        result: Value,
    ) -> Result<Value> {
        let id = result
            .get("approvalUrl")
            .and(result.get("id"))
            .and_then(Value::as_str)
            .and_then(|v| Uuid::parse_str(v).ok());
        if let Some(id) = id
            && let Some((challenge, digest, expires_at)) =
                self.authorization_scope(person, id).await?
        {
            c.intent_challenge(
                a,
                &IntentChallenge {
                    id: challenge,
                    operation_id: id,
                    intent_digest: digest,
                    expires_at,
                },
            )
            .await?;
        }
        Ok(result)
    }
    /// Controls' binding of the customer's step-up proof to the authorization the command executes, if it names one.
    async fn bound_step_up(
        &self,
        c: &LedgerControls,
        a: &ActorContext,
        person: Uuid,
        input: &Value,
    ) -> Result<Value> {
        let id = input
            .get("authorizationId")
            .and_then(Value::as_str)
            .and_then(|v| Uuid::parse_str(v).ok());
        let Some(id) = id else {
            return Ok(Value::Null);
        };
        let Some((challenge, digest, _)) = self.authorization_scope(person, id).await? else {
            return Ok(Value::Null);
        };
        Ok(match c.bind_step_up(a, challenge, id, &digest).await? {
            Some(until) => {
                json!({"operationId":id,"challengeId":challenge,"digest":digest,"state":"BOUND","until":until})
            }
            None => Value::Null,
        })
    }
    pub async fn consumer_snapshot(&self, c: &LedgerControls, a: &ActorContext) -> Result<Value> {
        let Some(person) = self.consumer_read_person(c, a).await? else {
            let day = chrono::Utc::now().date_naive().to_string();
            return Ok(
                serde_json::json!({"needsOnboarding":true,"preferences":{},"accounts":[],"activity":[],"vaults":[],"cards":[],"budgets":[],"links":[],"bills":[],"notifications":[],"tokens":[],"requests":[],"groupWithdrawals":[],"statements":[],"roundups":null,"analytics":{"from":day,"to":day,"incomeMinor":"0","spentMinor":"0","categories":[],"merchants":[]}}),
            );
        };
        Ok(sqlx::query_scalar("SELECT core.consumer_snapshot($1,$2)")
            .bind(serde_json::to_value(a)?)
            .bind(person)
            .fetch_one(&self.pool)
            .await?)
    }
    pub async fn wealth_snapshot(&self, c: &LedgerControls, a: &ActorContext) -> Result<Value> {
        let Some(person) = self.consumer_read_person(c, a).await? else {
            let assets: Value=sqlx::query_scalar("SELECT jsonb_agg(jsonb_build_object('symbol',symbol,'name',name,'class',class,'sector',sector,'priceMinor',price_minor::text,'dividendBps',dividend_bps,'description',description,'watched',false,'drip',false,'alertMinor',NULL) ORDER BY symbol) FROM core.wealth_assets").fetch_one(&self.pool).await?;
            return Ok(
                serde_json::json!({"account":null,"assets":assets,"positions":[],"orders":[],"observations":[],"schedules":[],"dividends":[],"notice":"Complete account onboarding to use simulated investments. TST has no monetary value.","dataSource":"SYNTHETIC_PRICE_FIXTURE","quoteObservedAt":chrono::Utc::now()}),
            );
        };
        Ok(sqlx::query_scalar("SELECT core.wealth_snapshot($1,$2)")
            .bind(serde_json::to_value(a)?)
            .bind(person)
            .fetch_one(&self.pool)
            .await?)
    }
    pub async fn consumer_command(
        &self,
        c: &LedgerControls,
        a: &ActorContext,
        key: Uuid,
        action: &str,
        input: &Value,
    ) -> Result<Value> {
        let person = self.consumer_person(c, a).await?;
        let wealth = matches!(
            action,
            "BROKER_OPEN"
                | "BROKER_DEPOSIT"
                | "BROKER_WITHDRAW"
                | "TRADE_EXECUTE"
                | "ORDER_CANCEL"
                | "WATCHLIST"
                | "SCHEDULE_CREATE"
                | "SCHEDULE_UPDATE"
        );
        let query = with_step_up(if wealth {
            "core.wealth_command($2,$3,$4,$5,$6)"
        } else {
            "core.consumer_command($2,$3,$4,$5,$6)"
        });
        let step_up = self.bound_step_up(c, a, person, input).await?;
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(query))
            .bind(step_up.to_string())
            .bind(serde_json::to_value(a)?)
            .bind(person)
            .bind(key)
            .bind(action)
            .bind(input)
            .fetch_one(&self.pool)
            .await?)
    }
    pub async fn consumer_review(
        &self,
        c: &LedgerControls,
        a: &ActorContext,
        action: &str,
        input: &Value,
    ) -> Result<Value> {
        let person = self.consumer_person(c, a).await?;
        let result = sqlx::query_scalar("SELECT core.consumer_review($1,$2,$3,$4)")
            .bind(serde_json::to_value(a)?)
            .bind(person)
            .bind(action)
            .bind(input)
            .fetch_one(&self.pool)
            .await?;
        self.register_challenge(c, a, person, result).await
    }
    pub async fn consumer_authorization(
        &self,
        c: &LedgerControls,
        a: &ActorContext,
        id: Uuid,
    ) -> Result<Value> {
        let person = self.consumer_person(c, a).await?;
        let mut step_up = Value::Null;
        if let Some((challenge, digest, _)) = self.authorization_scope(person, id).await?
            && c.step_up_ready(a, challenge, id, &digest).await?
        {
            step_up =
                json!({"operationId":id,"challengeId":challenge,"digest":digest,"state":"READY"});
        }
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(with_step_up(
            "core.consumer_authorization($2,$3,$4)",
        )))
        .bind(step_up.to_string())
        .bind(serde_json::to_value(a)?)
        .bind(person)
        .bind(id)
        .fetch_one(&self.pool)
        .await?)
    }
    pub async fn wealth_quote(
        &self,
        c: &LedgerControls,
        a: &ActorContext,
        input: &Value,
    ) -> Result<Value> {
        let person = self.consumer_person(c, a).await?;
        let result = sqlx::query_scalar("SELECT core.wealth_quote($1,$2,$3)")
            .bind(serde_json::to_value(a)?)
            .bind(person)
            .bind(input)
            .fetch_one(&self.pool)
            .await?;
        self.register_challenge(c, a, person, result).await
    }
    pub async fn consumer_tick(&self) -> Result<i32> {
        Ok(sqlx::query_scalar("SELECT core.consumer_tick()")
            .fetch_one(&self.pool)
            .await?)
    }
    /// Savings interest (schema 80): finalizes and credits closed months, settles the one-off challenge and pays
    /// qualified referrals. Each credit is keyed by a deterministic operation, so concurrent ticks pay once. The
    /// worker runs it separately from `consumer_tick`, so a savings failure never blocks automatic savings.
    pub async fn savings_tick(&self) -> Result<i32> {
        Ok(sqlx::query_scalar("SELECT core.savings_tick()")
            .fetch_one(&self.pool)
            .await?)
    }
    pub async fn consumer_statement(
        &self,
        c: &LedgerControls,
        a: &ActorContext,
        id: Uuid,
    ) -> Result<Value> {
        let person = self.consumer_person(c, a).await?;
        Ok(
            sqlx::query_scalar("SELECT core.consumer_statement($1,$2,$3)")
                .bind(serde_json::to_value(a)?)
                .bind(person)
                .bind(id)
                .fetch_one(&self.pool)
                .await?,
        )
    }
}
