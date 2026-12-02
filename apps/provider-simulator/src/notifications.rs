//! Simulated email provider for the notification microservice (ADR 0003, P2). It speaks the notification service's
//! HTTP provider protocol (bearer token, JSON request, optional `providerReference`) and writes the synthetic mailbox
//! (`simulator.contact_outbox`) idempotently by message id. No real email is sent. Only EMAIL is simulated; SMS and
//! WhatsApp are refused until a provider is selected.
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    routing::post,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use subtle::ConstantTimeEq;
use uuid::Uuid;

#[derive(Clone)]
struct Provider {
    pool: PgPool,
    token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    message_id: Uuid,
    recipient: String,
    subject: Option<String>,
    body: String,
}

pub fn router(pool: PgPool) -> Router {
    let token = std::env::var("BANK_NOTIFICATION_PROVIDER_TOKEN")
        .unwrap_or_else(|_| "synthetic-notification-provider-only".into());
    Router::new()
        .route("/notifications/{channel}", post(deliver))
        .with_state(Provider { pool, token })
}

async fn deliver(
    State(provider): State<Provider>,
    Path(channel): Path<String>,
    headers: HeaderMap,
    Json(request): Json<Request>,
) -> Result<Json<Value>, StatusCode> {
    let presented = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if !bool::from(presented.as_bytes().ct_eq(provider.token.as_bytes())) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if channel != "email" {
        return Err(StatusCode::NOT_IMPLEMENTED);
    }
    sqlx::query_scalar::<_, bool>("SELECT simulator.deliver_notification($1,'EMAIL',$2,$3,$4)")
        .bind(request.message_id)
        .bind(&request.recipient)
        .bind(request.subject.as_deref().unwrap_or("PiggyBank"))
        .bind(&request.body)
        .fetch_one(&provider.pool)
        .await
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    Ok(Json(
        json!({"providerReference": format!("sim-email-{}", request.message_id)}),
    ))
}
