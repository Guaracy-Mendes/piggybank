//! WP-41 outcome KPIs (local capacity template, user decision 2026-11-19). `analytics.kpi_snapshot` computes KPI-01..08
//! with explicit numerators, denominators, exclusions and segments from local synthetic records and stores an immutable,
//! digested snapshot. Every snapshot is labelled local synthetic: production outcomes and ratified targets need DEC-07
//! and DEC-12. KPI-07 is a sampled human review and is reported as `MANUAL_SAMPLE_REQUIRED`.
use crate::analytics::Warehouse;
use anyhow::Result;
use bank_controls::authority::Authority;
use bank_identity::internal::ServiceClient;
use bank_platform::{
    database::Module,
    domain::ActorContext,
    facts::{KPI, merge, module_kpi_facts, service_kpi_facts},
    service::Service,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KpiWindow {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
}

/// The owners' KPI facts (P5 step 5H): in process where this process runs the owner, otherwise through the owner's
/// `POST /internal/v1/<owner>/kpi-facts`. A fact that cannot be read fails the snapshot; none is assumed.
#[derive(Clone)]
pub enum KpiSources {
    /// Explicit module pools (tests and tools).
    Pools(Vec<(Module, PgPool)>),
    /// Every domain service that owns a KPI module.
    Services(Service, ServiceClient),
}

impl KpiSources {
    pub fn new(service: Service) -> Result<Self> {
        Ok(Self::Services(service, ServiceClient::new()?))
    }

    /// `{"at", ...the owners' merged facts}` for a window, computed at `at`.
    pub async fn facts(&self, window: &KpiWindow, at: DateTime<Utc>) -> Result<Value> {
        let request = json!({"from": window.from, "to": window.to, "at": at});
        let mut facts = json!({});
        match self {
            Self::Pools(modules) => {
                for (module, pool) in modules {
                    if KPI.contains(module) {
                        merge(&mut facts, module_kpi_facts(pool, *module, &request).await?);
                    }
                }
            }
            Self::Services(service, client) => {
                for owner in Service::DOMAIN {
                    if !owner.modules().iter().any(|m| KPI.contains(m)) {
                        continue;
                    }
                    let part = if service.runs(owner) {
                        service_kpi_facts(owner, &request).await?
                    } else {
                        let path = format!("/internal/v1/{}/kpi-facts", owner.name());
                        client.post(owner, &path, None, &request).await?
                    };
                    merge(&mut facts, part);
                }
            }
        }
        facts["at"] = json!(at);
        Ok(facts)
    }
}

impl Warehouse {
    /// The owners report their KPI facts for the window as of now; data composes and stores the snapshot.
    pub async fn kpi_snapshot(
        &self,
        controls: &Authority,
        sources: &KpiSources,
        actor: &ActorContext,
        window: &KpiWindow,
    ) -> Result<Value> {
        let (a, p, g) = self.staff(controls, actor).await?;
        anyhow::ensure!(
            window.from < window.to,
            "KPI window must be at most 93 days"
        );
        let facts = sources.facts(window, Utc::now()).await?;
        Ok(
            sqlx::query_scalar(
                "WITH actor AS MATERIALIZED (SELECT set_config('bank.actor_grants',$5,true)) SELECT analytics.kpi_snapshot($1,$2,$3,$4,$6) FROM actor",
            )
                .bind(a)
                .bind(p)
                .bind(window.from)
                .bind(window.to)
                .bind(&g)
                .bind(&facts)
                .fetch_one(&self.pool)
                .await?,
        )
    }
    pub async fn kpi_snapshots(&self, controls: &Authority, actor: &ActorContext) -> Result<Value> {
        let (a, p, g) = self.staff(controls, actor).await?;
        Ok(
            sqlx::query_scalar(
                "WITH actor AS MATERIALIZED (SELECT set_config('bank.actor_grants',$3,true)) SELECT analytics.kpi_snapshot_list($1,$2) FROM actor",
            )
                .bind(a)
                .bind(p)
                .bind(&g)
                .fetch_one(&self.pool)
                .await?,
        )
    }
}
