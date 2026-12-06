//! Published product terms (P5 step 6B, ADR 0003): documents' public reads, served by the documents service. The
//! public paths are unchanged; they were onboarding's routes.
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use bank_documents::{Terms, TermsDraft};
use std::sync::Arc;
use uuid::Uuid;
type App = Arc<Terms>;
pub fn router(terms: Terms) -> Router {
    Router::new()
        .route("/api/v1/products/{id}/terms", get(current_terms))
        .route("/api/v1/terms/{id}", get(terms_version))
        .with_state(Arc::new(terms))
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
    match e.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::RowNotFound) => StatusCode::NOT_FOUND,
        Some(_) => StatusCode::SERVICE_UNAVAILABLE,
        None => StatusCode::CONFLICT,
    }
}
async fn current_terms(
    State(terms): State<App>,
    Path(id): Path<Uuid>,
) -> Result<Json<TermsDraft>, StatusCode> {
    terms
        .current(id, chrono::Utc::now().date_naive())
        .await
        .map(Json)
        .map_err(error)
}
async fn terms_version(
    State(terms): State<App>,
    Path(id): Path<Uuid>,
) -> Result<Json<TermsDraft>, StatusCode> {
    terms.version(id).await.map(Json).map_err(error)
}
