//! WP-26 data quality and notifications (data-service, P5): data-quality findings, repairs and acknowledgements, staff
//! notification channels, and the customer's notices and preferences, rendered in the reader's language (P6c).
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use bank_controls::authority::Authority;
use bank_data::alerts::Alerts;
use bank_identity::{IdentityService, Trust};
use bank_platform::domain::ActorContext;
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;
type App = Arc<(
    IdentityService,
    Alerts,
    Authority,
    bank_data::quality::QualitySources,
)>;
pub fn router(
    identity: IdentityService,
    alerts: Alerts,
    controls: Authority,
    sources: bank_data::quality::QualitySources,
) -> Router {
    Router::new()
        .route("/api/v1/staff/data-quality", get(quality))
        .route("/api/v1/staff/data-quality/repairs", post(repair))
        .route(
            "/api/v1/staff/data-quality/alerts/{id}/acknowledgement",
            post(acknowledge),
        )
        .route("/api/v1/staff/notifications", get(staff_notifications))
        .route("/api/v1/staff/notifications/channels", post(channel))
        .route("/api/v1/notifications", get(messages))
        .route("/api/v1/notifications/preferences", post(preference))
        .with_state(Arc::new((identity, alerts, controls, sources)))
}
fn error(e: anyhow::Error) -> StatusCode {
    // An owner's refusal through its internal API keeps its status (P5).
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
async fn customer(a: &App, h: &HeaderMap, write: bool) -> Result<ActorContext, StatusCode> {
    Ok(a.0.authenticate(h, Trust::Customer, write).await?.actor)
}
fn json(r: anyhow::Result<Value>) -> Result<Json<Value>, StatusCode> {
    r.map(Json).map_err(error)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Repair {
    batch_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    note: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Channel {
    channel: String,
    available: bool,
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preference {
    purpose: String,
    enabled: bool,
}

async fn quality(State(a): State<App>, h: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, false).await?;
    json(a.1.quality_view(&a.2, &actor, &a.3).await)
}

async fn repair(
    State(a): State<App>,
    h: HeaderMap,
    Json(r): Json<Repair>,
) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, true).await?;
    json(a.1.repair(&a.2, &actor, r.batch_id, &a.3).await)
}

async fn acknowledge(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(n): Json<Note>,
) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, true).await?;
    json(a.1.acknowledge(&a.2, &actor, id, &n.note).await)
}

async fn staff_notifications(
    State(a): State<App>,
    h: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, false).await?;
    json(a.1.notifications(&a.2, &actor).await)
}

async fn channel(
    State(a): State<App>,
    h: HeaderMap,
    Json(c): Json<Channel>,
) -> Result<Json<Value>, StatusCode> {
    let actor = staff(&a, &h, true).await?;
    json(
        a.1.set_channel(&a.2, &actor, &c.channel, c.available, &c.reason)
            .await,
    )
}

async fn messages(State(a): State<App>, h: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let actor = customer(&a, &h, false).await?;
    let locale = bank_service_kit::Locale::from_headers(&h);
    json(a.1.messages(&a.2, &actor).await).map(|Json(v)| Json(crate::notices::localize(v, locale)))
}

async fn preference(
    State(a): State<App>,
    h: HeaderMap,
    Json(p): Json<Preference>,
) -> Result<Json<Value>, StatusCode> {
    let actor = customer(&a, &h, true).await?;
    let locale = bank_service_kit::Locale::from_headers(&h);
    json(
        a.1.set_preference(&a.2, &actor, &p.purpose, p.enabled)
            .await,
    )
    .map(|Json(v)| Json(crate::notices::localize(v, locale)))
}
