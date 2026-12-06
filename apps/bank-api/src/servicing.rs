//! Contact changes (journeys' profile flow). Account servicing moved to the ledger service (`accounts`, P5 step 6A).
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use bank_identity::{IdentityService, Trust};
use bank_journeys::{LocalJourneys, profile::ContactStatus};
use serde::Deserialize;
use std::sync::Arc;
use uuid::Uuid;
type App = Arc<(IdentityService, Arc<LocalJourneys>)>;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Contact {
    email: String,
}
pub fn router(identity: IdentityService, journeys: Arc<LocalJourneys>) -> Router {
    Router::new()
        .route("/api/v1/profile/contact-changes", post(propose_contact))
        .route("/api/v1/profile/contact-changes/{id}", get(contact_status))
        .with_state(Arc::new((identity, journeys)))
}
fn error(e: anyhow::Error) -> StatusCode {
    // An owner's answer over its internal API keeps its status, and an unreachable owner is 503 (P8 drill S2). The
    // owner's 403 is its domain refusal (`ensure!`), which these routes answered as 409 when the owner ran in process.
    if let Some(status) = bank_platform::remote::status_of(&e) {
        return match status {
            403 => StatusCode::CONFLICT,
            _ => StatusCode::from_u16(status).unwrap_or(StatusCode::SERVICE_UNAVAILABLE),
        };
    }
    if e.downcast_ref::<bank_documents::periodic::ReviewInputError>()
        .is_some()
    {
        return StatusCode::UNPROCESSABLE_ENTITY;
    }
    if e.downcast_ref::<bank_core::accruals::disclosures::DisclosureLimit>()
        .is_some()
    {
        return StatusCode::UNPROCESSABLE_ENTITY;
    }

    match e.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::RowNotFound) => StatusCode::NOT_FOUND,
        Some(sqlx::Error::Database(db)) if db.code().as_deref() == Some("P0002") => {
            StatusCode::NOT_FOUND
        }
        Some(sqlx::Error::Database(db))
            if matches!(
                db.code().as_deref(),
                Some("P0001" | "23505" | "23514" | "23503")
            ) =>
        {
            StatusCode::CONFLICT
        }
        Some(_) => StatusCode::SERVICE_UNAVAILABLE,
        None => StatusCode::CONFLICT,
    }
}

async fn propose_contact(
    State(app): State<App>,
    headers: HeaderMap,
    Json(body): Json<Contact>,
) -> Result<(StatusCode, Json<ContactStatus>), StatusCode> {
    let identity = app.0.authenticate(&headers, Trust::Customer, true).await?;
    let key = headers
        .get("Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .ok_or(StatusCode::BAD_REQUEST)?;
    app.1
        .propose_contact(&identity.actor, key, body.email)
        .await
        .map(|v| (StatusCode::ACCEPTED, Json(v)))
        .map_err(error)
}

async fn contact_status(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<ContactStatus>, StatusCode> {
    let identity = app.0.authenticate(&headers, Trust::Customer, false).await?;
    app.1
        .contact_status(&identity.actor, id)
        .await
        .map(Json)
        .map_err(error)
}
