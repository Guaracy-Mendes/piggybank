//! Operations facts (ADR 0003, P5 step 3): each module reports its own outbox, dead letters, gauges and report
//! sections (`<schema>.operations_facts()`) and its own part of a trace (`<schema>.trace_facts(id)`). A service serves
//! the merge of its modules' facts; the operations report and traces in controls, and every service's `/metrics`,
//! are composed from them instead of one function reading every schema.
//!
//! The same holds for a person's data export (P5 step 4C): each module that keeps personal data reports its own part
//! (`<schema>.personal_data(subject)`), and documents composes the export from the parts. Outcome KPIs likewise
//! (P5 step 5H): each owner counts its own records (`<schema>.kpi_facts(window)`), and data composes the KPIs.
use crate::{database::Module, service::Service};
use anyhow::Result;
use serde_json::{Map, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// Modules whose events and records a trace shows, in the order the trace lists events.
pub const TRACED: [Module; 8] = [
    Module::Platform,
    Module::Core,
    Module::Controls,
    Module::Journeys,
    Module::Payments,
    Module::Finance,
    Module::Documents,
    Module::Data,
];

/// One module's facts, read with that module's own role.
pub async fn module_facts(pool: &PgPool, module: Module) -> Result<Value> {
    // Only an enum-owned schema name is substituted.
    let sql = sqlx::AssertSqlSafe(format!("SELECT {}.operations_facts()", module.name()));
    Ok(sqlx::query_scalar(sql).fetch_one(pool).await?)
}

/// One module's part of the trace of a durable identifier, read with that module's own role.
pub async fn module_trace(pool: &PgPool, module: Module, id: Uuid) -> Result<Value> {
    let sql = sqlx::AssertSqlSafe(format!("SELECT {}.trace_facts($1)", module.name()));
    Ok(sqlx::query_scalar(sql).bind(id).fetch_one(pool).await?)
}

/// Modules that keep part of a person's data, in the order the export composes them: controls first, because its
/// identity links are part of the subject the others are asked about.
pub const PERSONAL: [Module; 4] = [
    Module::Controls,
    Module::Core,
    Module::Journeys,
    Module::Data,
];

/// One module's part of a person's data, read with that module's own role. `subject` is `{"personId", "links"}`.
pub async fn module_personal_data(pool: &PgPool, module: Module, subject: &Value) -> Result<Value> {
    let sql = sqlx::AssertSqlSafe(format!("SELECT {}.personal_data($1)", module.name()));
    Ok(sqlx::query_scalar(sql)
        .bind(subject)
        .fetch_one(pool)
        .await?)
}

/// The merged personal-data parts of the modules a service owns.
pub async fn service_personal_data(service: Service, subject: &Value) -> Result<Value> {
    let mut parts = Value::Object(Map::new());
    for module in service.modules() {
        if PERSONAL.contains(&module) {
            merge(
                &mut parts,
                module_personal_data(&module.connect().await?, module, subject).await?,
            );
        }
    }
    Ok(parts)
}

/// Modules that report outcome KPI facts (P5 step 5H): each counts its own records for a window `{from, to, at}`
/// (`<schema>.kpi_facts(window)`), and data composes the KPIs from the merge.
pub const KPI: [Module; 5] = [
    Module::Controls,
    Module::Core,
    Module::Journeys,
    Module::Payments,
    Module::Finance,
];

/// One module's KPI facts, read with that module's own role.
pub async fn module_kpi_facts(pool: &PgPool, module: Module, window: &Value) -> Result<Value> {
    let sql = sqlx::AssertSqlSafe(format!("SELECT {}.kpi_facts($1)", module.name()));
    Ok(sqlx::query_scalar(sql).bind(window).fetch_one(pool).await?)
}

/// The merged KPI facts of the modules a service owns.
pub async fn service_kpi_facts(service: Service, window: &Value) -> Result<Value> {
    let mut facts = Value::Object(Map::new());
    for module in service.modules() {
        if KPI.contains(&module) {
            merge(
                &mut facts,
                module_kpi_facts(&module.connect().await?, module, window).await?,
            );
        }
    }
    Ok(facts)
}

/// Deep merge of JSON objects: nested objects merge key by key, anything else is replaced.
pub fn merge(into: &mut Value, part: Value) {
    match (into, part) {
        (Value::Object(target), Value::Object(source)) => {
            for (key, value) in source {
                merge(target.entry(key).or_insert(Value::Null), value);
            }
        }
        (target, value) => *target = value,
    }
}

/// The merged facts of the modules a service owns (all modules for the co-located `all` process).
pub async fn service_facts(service: Service) -> Result<Value> {
    let mut facts = Value::Object(Map::new());
    for module in service.modules() {
        merge(
            &mut facts,
            module_facts(&module.connect().await?, module).await?,
        );
    }
    Ok(facts)
}

/// `{"<module>": trace part}` for the traced modules a service owns.
pub async fn service_trace(service: Service, id: Uuid) -> Result<Value> {
    let mut parts = Map::new();
    for module in service.modules() {
        if TRACED.contains(&module) {
            parts.insert(
                module.name().to_owned(),
                module_trace(&module.connect().await?, module, id).await?,
            );
        }
    }
    Ok(Value::Object(parts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn facts_merge_per_module_maps_and_sections() {
        let mut facts = json!({});
        merge(
            &mut facts,
            json!({"outbox": {"core": {"undelivered": 1}}, "gauges": {"journalBatches": 3}}),
        );
        merge(
            &mut facts,
            json!({"outbox": {"data": {"undelivered": 0}}, "report": {"dataQuality": {"openAlerts": 2}}}),
        );
        assert_eq!(
            facts,
            json!({"outbox": {"core": {"undelivered": 1}, "data": {"undelivered": 0}},
                   "gauges": {"journalBatches": 3}, "report": {"dataQuality": {"openAlerts": 2}}})
        );
    }
}
