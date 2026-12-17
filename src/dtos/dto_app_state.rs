use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use sea_orm::DatabaseConnection;

use crate::config::app_config::AppConfig;
use crate::middlewares::rate_limit::TenantRateLimiter;

/// State aplikasi tunggal. Tidak ada koneksi database kedua: seluruh layer
/// memakai `db` di sini (persis pola Trixora POS).
#[derive(Clone)]
pub struct AppState {
    pub db: DatabaseConnection,
    pub config: Arc<AppConfig>,
    pub http: reqwest::Client,
    pub started_at: DateTime<Utc>,
    /// Rate limiter per tenant (in-memory, fixed window 60 detik).
    pub rate_limiter: TenantRateLimiter,
}

impl AppState {
    pub fn new(db: DatabaseConnection, config: Arc<AppConfig>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(config.request_timeout_secs))
            .connect_timeout(Duration::from_secs(10))
            .user_agent("rag-engine/0.1")
            .build()
            .unwrap_or_default();
        let rate_limiter = TenantRateLimiter::new(config.rate_limit_per_minute, 60);

        Self {
            db,
            config,
            http,
            started_at: Utc::now(),
            rate_limiter,
        }
    }
}
