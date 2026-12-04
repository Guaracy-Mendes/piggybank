//! WP-33 customer delegations (FR-ACC-08): bounded authority a customer grants another person on an account. A ledger
//! feature (P5): the delegation records are Core's, so these routes belong to ledger-service.
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use bank_controls::authority::Authority;
use bank_core::Core;
use bank_identity::{IdentityService, Trust};
use bank_platform::domain::{ActorContext, PartyId};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

struct AppState {
    identity: IdentityService,
    core: Core,
    controls: Authority,
}
type App = Arc<AppState>;

pub fn router(identity: IdentityService, core: Core, controls: Authority) -> Router {
    Router::new()
        .route(
            "/api/v1/delegations",
            get(delegations).post(grant_delegation),
        )
        .route("/api/v1/delegations/reference", post(delegate_reference))
        .route(
            "/api/v1/delegations/{id}/revocation",
            post(revoke_delegation),
        )
        .with_state(Arc::new(AppState {
            identity,
            core,
            controls,
        }))
}
fn error(e: anyhow::Error) -> StatusCode {
    // An owner's answer over its internal API keeps its status; an unreachable owner is 503 (P8 drill S2).
    if let Some(status) = bank_platform::remote::status_of(&e) {
        return StatusCode::from_u16(status).unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
    }
    match e.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::RowNotFound) => StatusCode::NOT_FOUND,
        Some(sqlx::Error::Database(d)) => match d.code().as_deref() {
            Some("P0002") => StatusCode::NOT_FOUND,
            Some("42501") => StatusCode::FORBIDDEN,
            Some("P0001" | "23505" | "23514" | "23502" | "23503") => StatusCode::CONFLICT,
            Some(code) if code.starts_with("22") => StatusCode::BAD_REQUEST,
            _ => StatusCode::SERVICE_UNAVAILABLE,
        },
        Some(_) => StatusCode::SERVICE_UNAVAILABLE,
        None => StatusCode::FORBIDDEN,
    }
}
fn key(h: &HeaderMap) -> Result<Uuid, StatusCode> {
    h.get("Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| Uuid::parse_str(s).ok())
        .filter(|id| !id.is_nil())
        .ok_or(StatusCode::BAD_REQUEST)
}
async fn customer(
    a: &App,
    h: &HeaderMap,
    write: bool,
) -> Result<(ActorContext, PartyId), StatusCode> {
    let actor = a
        .identity
        .authenticate(h, Trust::Customer, write)
        .await?
        .actor;
    let person = a.controls.person(&actor).await.map_err(error)?;
    Ok((actor, person))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reason {
    reason: String,
}
async fn delegations(State(a): State<App>, h: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let (_, person) = customer(&a, &h, false).await?;
    a.core
        .delegations_for(person)
        .await
        .map(Json)
        .map_err(error)
}
async fn delegate_reference(State(a): State<App>, h: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let (_, person) = customer(&a, &h, true).await?;
    a.core
        .delegate_reference(person)
        .await
        .map(Json)
        .map_err(error)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DelegationInput {
    account_id: Uuid,
    reference: String,
    authority: String,
    payment_limit_minor: Option<i64>,
    duration_days: i32,
}
async fn grant_delegation(
    State(a): State<App>,
    h: HeaderMap,
    Json(b): Json<DelegationInput>,
) -> Result<(StatusCode, Json<Value>), StatusCode> {
    let (_, person) = customer(&a, &h, true).await?;
    let mut data = json!({"accountId": b.account_id, "reference": b.reference, "authority": b.authority, "durationDays": b.duration_days});
    if let Some(limit) = b.payment_limit_minor {
        data["paymentLimitMinor"] = json!(limit);
    }
    a.core
        .grant_delegation(person, key(&h)?, &data)
        .await
        .map(|v| (StatusCode::CREATED, Json(v)))
        .map_err(error)
}
async fn revoke_delegation(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(b): Json<Reason>,
) -> Result<Json<Value>, StatusCode> {
    let (_, person) = customer(&a, &h, true).await?;
    a.core
        .revoke_delegation(person, id, &b.reason)
        .await
        .map(Json)
        .map_err(error)
}
