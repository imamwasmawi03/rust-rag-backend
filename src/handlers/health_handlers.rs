use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use chrono::Utc;
use serde::Serialize;
use utoipa::ToSchema;

use crate::dtos::dto_app_state::AppState;

#[derive(Debug, Serialize, ToSchema)]
pub struct HealthOutput {
    pub status: String,
    pub database: String,
    pub version: String,
    pub uptime_secs: i64,
}

#[utoipa::path(
    get,
    path = "/health",
    responses(
        (status = 200, description = "Layanan sehat", body = HealthOutput),
        (status = 503, description = "Database tidak dapat dihubungi", body = HealthOutput),
    ),
    tag = "System",
)]
pub async fn health_check(State(state): State<AppState>) -> Response {
    let database_ok = state.db.ping().await.is_ok();
    let output = HealthOutput {
        status: if database_ok { "ok" } else { "degraded" }.to_string(),
        database: if database_ok { "ok" } else { "down" }.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        uptime_secs: (Utc::now() - state.started_at).num_seconds().max(0),
    };

    if database_ok {
        (StatusCode::OK, Json(output)).into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, Json(output)).into_response()
    }
}
