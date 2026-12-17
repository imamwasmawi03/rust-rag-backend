use axum::http::StatusCode;

use crate::middlewares::api_error::APIError;

/// Error domain layer service. Detail internal disimpan untuk log, sedangkan
/// pesan ke client selalu aman (tanpa SQL, URL provider, atau rahasia).
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("{0}")]
    Validation(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    Unauthorized(String),
    #[error("provider error: {0}")]
    Provider(String),
    #[error("embedding error: {0}")]
    Embedding(String),
    #[error("retrieval error: {0}")]
    Retrieval(String),
    #[error("internal error: {0}")]
    Internal(String),
}

impl ServiceError {
    pub fn to_app_error(&self) -> APIError {
        match self {
            Self::Validation(message) => APIError::bad_request(message.clone()),
            Self::NotFound(message) => APIError::not_found(message.clone()),
            Self::Conflict(message) => APIError::conflict(message.clone()),
            Self::Forbidden(message) => APIError::forbidden(message.clone()),
            Self::Unauthorized(message) => APIError::unauthorized(message.clone()),
            Self::Provider(message) => {
                tracing::error!("[service] provider error: {message}");
                APIError::bad_gateway("Layanan AI gagal memproses permintaan")
            }
            Self::Embedding(message) => {
                tracing::error!("[service] embedding error: {message}");
                APIError::bad_gateway("Layanan embedding gagal memproses permintaan")
            }
            Self::Retrieval(message) => {
                tracing::error!("[service] retrieval error: {message}");
                APIError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Pencarian gagal diproses",
                    Some(62),
                )
            }
            Self::Internal(message) => {
                tracing::error!("[service] internal error: {message}");
                APIError::internal()
            }
        }
    }

    /// Bungkus error database. Detail hanya ke log.
    pub fn db(err: sea_orm::DbErr) -> Self {
        Self::Internal(format!("database: {err}"))
    }

    pub fn internal(err: impl std::fmt::Display) -> Self {
        Self::Internal(err.to_string())
    }
}
