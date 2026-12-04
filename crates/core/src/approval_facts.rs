//! Controls' and finance's answers for one ledger transaction (P5 step 9B, ADR 0003).
//!
//! The ledger's Finance bookings re-check, at the balance authority, the approved change and the current Finance
//! standing of its maker and checker. Those facts belong to controls; the ledger asks for them (in process or over
//! controls' internal API) and reports them to its SQL for the transaction (`set_config(..., true)`):
//!  * `bank.ledger_approval`: `{"kind", "change": ChangeRecord | null}`, read by `core.approved_change_fact`;
//!  * `bank.finance_people`: `{"<person>": FinanceStanding}`, read by `core.finance_standing`;
//!  * `bank.liquidity_approval`: finance's approval of a liquidity action and its policy limits, presented by finance.
//!
//! A booking statement may wait for its locks after the facts were reported. So that authority lost during the wait
//! (an expired grant or approval) still prevents the booking, the caller reports the facts again once the statement
//! holds its locks and re-evaluates the same SQL predicates before committing (`still`).
use anyhow::Result;
use bank_controls::{authority::Authority, governance::ChangeKind};
use serde_json::{Map, Value, json};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub(crate) async fn set(
    tx: &mut Transaction<'_, Postgres>,
    name: &str,
    value: &Value,
) -> Result<()> {
    sqlx::query("SELECT set_config($1,$2,true)")
        .bind(name)
        .bind(value.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Reports controls' record of change `id` of `kind`.
pub(crate) async fn approval(
    tx: &mut Transaction<'_, Postgres>,
    controls: &Authority,
    id: Uuid,
    kind: ChangeKind,
) -> Result<()> {
    let change = controls.change_record(id, kind).await?;
    set(
        tx,
        "bank.ledger_approval",
        &json!({"kind": kind.code(), "change": change}),
    )
    .await
}

/// Reports the current Finance standing of each person.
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
    set(tx, "bank.finance_people", &Value::Object(standing)).await
}

/// Reports the change record (when there is one) and the people's standing.
pub(crate) async fn report(
    tx: &mut Transaction<'_, Postgres>,
    controls: &Authority,
    change: Option<(Uuid, ChangeKind)>,
    persons: &[Uuid],
) -> Result<()> {
    if let Some((id, kind)) = change {
        approval(tx, controls, id, kind).await?;
    }
    people(tx, controls, persons).await
}

/// After the booking statement: reports controls' current answers again and requires `predicate` (a bound boolean
/// query over the same fact functions) to still hold.
pub(crate) async fn still<'q>(
    tx: &mut Transaction<'_, Postgres>,
    controls: &Authority,
    change: Option<(Uuid, ChangeKind)>,
    persons: &[Uuid],
    predicate: sqlx::query::QueryScalar<'q, Postgres, bool, sqlx::postgres::PgArguments>,
    refusal: &'static str,
) -> Result<()> {
    report(tx, controls, change, persons).await?;
    anyhow::ensure!(predicate.fetch_one(&mut **tx).await?, refusal);
    Ok(())
}
