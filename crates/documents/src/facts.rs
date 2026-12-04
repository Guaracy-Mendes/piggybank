//! Owners' answers reported for one documents transaction (P5 step 9D, ADR 0003).
//!
//! Documents' periodic offers, enrollments and preview reviews check facts that belong to the ledger and to controls.
//! The documents service asks for them (in process or over the owners' internal APIs) and reports them to its SQL for
//! the transaction (`set_config(..., true)`):
//!  * `bank.periodic_account`: the ledger's facts of the account (`core.periodic_account_facts`);
//!  * `bank.periodic_disclosure`: the ledger's preview material for an account and policy;
//!  * `bank.periodic_activations`: `{"<consent>": activation receipt | null}`, the ledger's answer per consent;
//!  * `bank.withdrawal_clearance`: the consent whose activation the ledger blocked before the withdrawal;
//!  * `bank.documents_approval`: `{"kind", "change": ChangeRecord | null}`, controls' record of an offer approval;
//!  * `bank.finance_people`: `{"<person>": FinanceStanding}`, controls' current Finance standing of each person.
use anyhow::Result;
use bank_controls::authority::Authority;
use serde_json::{Map, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub(crate) async fn set(tx: &mut Transaction<'_, Postgres>, name: &str, value: &str) -> Result<()> {
    sqlx::query("SELECT set_config($1,$2,true)")
        .bind(name)
        .bind(value)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(crate) async fn json(
    tx: &mut Transaction<'_, Postgres>,
    name: &str,
    value: &Value,
) -> Result<()> {
    set(tx, name, &value.to_string()).await
}

/// Reports controls' current Finance standing of each person.
pub(crate) async fn people(
    tx: &mut Transaction<'_, Postgres>,
    controls: &Authority,
    people: &[Uuid],
) -> Result<()> {
    let mut standing = Map::new();
    for person in people {
        standing.insert(
            person.to_string(),
            serde_json::to_value(controls.finance_standing(*person).await?)?,
        );
    }
    json(tx, "bank.finance_people", &Value::Object(standing)).await
}

/// Records the ledger's published policy in documents' projection (idempotent; refused if it differs).
pub(crate) async fn policy(
    tx: &mut Transaction<'_, Postgres>,
    saved: &bank_core::accruals::PublishedPolicy,
) -> Result<()> {
    sqlx::query("SELECT documents.record_periodic_policy($1)")
        .bind(serde_json::json!({"policy": saved.policy, "digest": saved.digest}))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Whether the ledger's account facts list `person` as a current owner.
pub(crate) fn owns(facts: &Value, person: Uuid) -> bool {
    let person = person.to_string();
    facts["owners"]
        .as_array()
        .is_some_and(|owners| owners.iter().any(|o| o.as_str() == Some(&person)))
}
