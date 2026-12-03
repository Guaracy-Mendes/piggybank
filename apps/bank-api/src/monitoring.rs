//! WP-26 transaction monitoring, operations reporting, correlation trace, paging and on-call (controls-service).
//! Data quality and notifications are data-service routes (`notifications.rs`).
use crate::remote::Operations;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use bank_controls::{entitlements::Entitlements, monitoring::Monitoring};
use bank_identity::{IdentityService, Trust};
use bank_platform::domain::ActorContext;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;
type App = Arc<(IdentityService, Monitoring, Entitlements, Operations)>;
pub fn router(
    identity: IdentityService,
    monitoring: Monitoring,
    controls: Entitlements,
    operations: Operations,
) -> Router {
    Router::new()
        .route("/api/v1/staff/monitoring/alerts", get(monitoring_alerts))
        .route("/api/v1/staff/monitoring/scans", post(scan))
        .route(
            "/api/v1/staff/monitoring/alerts/{id}/disposition",
            post(propose),
        )
        .route(
            "/api/v1/staff/monitoring/alerts/{id}/approval",
            post(approve),
        )
        .route("/api/v1/staff/operations-report", get(snapshot))
        .route("/api/v1/staff/traces/{id}", get(trace))
        .route("/api/v1/staff/pages", get(pages))
        .route(
            "/api/v1/staff/pages/{id}/acknowledgement",
            post(acknowledge_page),
        )
        .route("/api/v1/staff/oncall", post(oncall))
        .with_state(Arc::new((identity, monitoring, controls, operations)))
}
fn error(e: anyhow::Error) -> StatusCode {
    if let Some(status) = bank_platform::remote::status_of(&e) {
        return StatusCode::from_u16(status).unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
    }
    match e.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::RowNotFound) => StatusCode::NOT_FOUND,
        Some(sqlx::Error::Database(d)) => match d.code().as_deref() {
            Some("P0002") => StatusCode::NOT_FOUND,
            Some("P0001" | "23505" | "23514" | "23502" | "23503") => StatusCode::CONFLICT,
            Some(code) if code.starts_with("22") => StatusCode::BAD_REQUEST,
            _ => StatusCode::SERVICE_UNAVAILABLE,
        },
        Some(_) => StatusCode::SERVICE_UNAVAILABLE,
        None => StatusCode::FORBIDDEN,
    }
}
async fn staff(a: &App, h: &HeaderMap, write: bool) -> Result<ActorContext, StatusCode> {
    Ok(a.0.authenticate(h, Trust::Workforce, write).await?.actor)
}
fn json(r: anyhow::Result<Value>) -> Result<Json<Value>, StatusCode> {
    r.map(Json).map_err(error)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Window {
    from: DateTime<Utc>,
    to: DateTime<Utc>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    disposition: String,
    rationale: String,
}
async fn monitoring_alerts(State(a): State<App>, h: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, false).await?;
    json(a.1.alerts(&a.2, &actor).await)
}
async fn scan(
    State(a): State<App>,
    h: HeaderMap,
    Json(w): Json<Window>,
) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, true).await?;
    json(a.1.scan(&a.2, &actor, w.from, w.to).await)
}
async fn propose(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(p): Json<Proposal>,
) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, true).await?;
    json(
        a.1.propose(&a.2, &actor, id, &p.disposition, &p.rationale)
            .await,
    )
}
async fn approve(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, true).await?;
    json(a.1.approve(&a.2, &actor, id).await)
}
async fn snapshot(State(a): State<App>, h: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, false).await?;
    json(a.1.snapshot(&a.2, &actor, async || a.3.facts().await).await)
}
async fn trace(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, false).await?;
    json(
        a.1.trace(&a.2, &actor, id, async |id| a.3.trace(id).await)
            .await,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OnCall {
    person_id: Uuid,
    tier: String,
    active: bool,
}
async fn pages(State(a): State<App>, h: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, false).await?;
    json(a.1.pages(&a.2, &actor).await)
}
async fn acknowledge_page(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, true).await?;
    json(a.1.acknowledge(&a.2, &actor, id).await)
}
async fn oncall(
    State(a): State<App>,
    h: HeaderMap,
    Json(o): Json<OnCall>,
) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, true).await?;
    json(
        a.1.set_oncall(&a.2, &actor, o.person_id, &o.tier, o.active)
            .await,
    )
}
