use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// Error standar API. Bentuk response sama dengan Trixora POS:
/// `{ "status": "error", "message": "...", "error_code": ... }`.
///
/// Pesan internal (SQL/provider) hanya masuk log; client menerima pesan aman.
#[derive(Debug, Clone)]
pub struct APIError {
    pub message: String,
    pub status_code: StatusCode,
    pub error_code: Option<i16>,
}

impl APIError {
    pub fn new(
        status_code: StatusCode,
        message: impl Into<String>,
        error_code: Option<i16>,
    ) -> Self {
        Self {
            message: message.into(),
            status_code,
            error_code,
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message, Some(10))
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, message, Some(41))
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message, Some(43))
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message, Some(20))
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, message, Some(21))
    }

    pub fn unprocessable(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, message, Some(22))
    }

    pub fn too_many_requests(message: impl Into<String>) -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, message, Some(429))
    }

    pub fn payload_too_large(message: impl Into<String>) -> Self {
        Self::new(StatusCode::PAYLOAD_TOO_LARGE, message, Some(13))
    }

    pub fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal server error",
            Some(50),
        )
    }

    pub fn bad_gateway(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, message, Some(60))
    }

    pub fn service_unavailable(message: impl Into<String>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, message, Some(503))
    }
}

impl IntoResponse for APIError {
    fn into_response(self) -> Response {
        (
            self.status_code,
            Json(json!({
                "status": "error",
                "message": self.message,
                "error_code": self.error_code,
            })),
        )
            .into_response()
    }
}

impl std::fmt::Display for APIError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.status_code)
    }
}

impl std::error::Error for APIError {}
