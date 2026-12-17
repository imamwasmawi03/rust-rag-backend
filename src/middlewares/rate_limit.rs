use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::{
    http::{HeaderValue, Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

use crate::dtos::dto_app_state::AppState;
use crate::middlewares::jwt;

/// Rate limiter in-memory per tenant (fixed-window 60 detik).
///
/// Redis tidak wajib (GUIDE §20: Redis opsional). Untuk deployment
/// multi-replika, aktifkan Redis di belakang reverse proxy atau gunakan
/// rate limit di edge; limiter ini tetap menjadi lapisan dasar per proses.
#[derive(Clone)]
pub struct TenantRateLimiter {
    inner: Arc<Mutex<HashMap<String, Window>>>,
    limit: u32,
    window_secs: u64,
}

#[derive(Debug, Clone)]
struct Window {
    started_at: Instant,
    count: u32,
}

impl TenantRateLimiter {
    pub fn new(limit: u32, window_secs: u64) -> Self {
        Self {
            inner: Arc::new(Mutex::new(HashMap::new())),
            limit: limit.max(1),
            window_secs: window_secs.max(1),
        }
    }

    /// Kembalikan `Some(retry_after_secs)` bila limit terlampaui.
    fn check(&self, key: &str) -> Option<u64> {
        let now = Instant::now();
        let mut guard = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        // Bersihkan entri kedaluwarsa secara berkala agar memori tidak bocor.
        if guard.len() > 4096 {
            let window = self.window_secs;
            guard.retain(|_, w| now.duration_since(w.started_at).as_secs() < window);
        }
        let entry = guard.entry(key.to_string()).or_insert(Window {
            started_at: now,
            count: 0,
        });
        if now.duration_since(entry.started_at).as_secs() >= self.window_secs {
            entry.started_at = now;
            entry.count = 0;
        }
        if entry.count >= self.limit {
            let elapsed = now.duration_since(entry.started_at).as_secs();
            return Some(self.window_secs.saturating_sub(elapsed).max(1));
        }
        entry.count += 1;
        None
    }
}

/// Middleware rate limit per tenant untuk router RAG terproteksi.
/// Kunci = tenant id dari klaim JWT (fallback: IP/`anonymous`). Request tanpa
/// token tetap ditolak 401 oleh `role_guard`; tidak dihitung di sini.
pub async fn tenant_rate_limit(req: Request<axum::body::Body>, next: Next) -> Response {
    if req.method() == axum::http::Method::OPTIONS {
        return next.run(req).await;
    }
    let Some(state) = req.extensions().get::<AppState>().cloned() else {
        return next.run(req).await;
    };
    let limit = state.config.rate_limit_per_minute;
    if limit == 0 {
        return next.run(req).await;
    }
    let key = match jwt::extract_access_token(req.headers())
        .and_then(|token| jwt::decode_access_token(&state.config.jwt_secret, &token).ok())
    {
        Some(claims) => format!("tenant:{}", claims.id),
        None => "anonymous".to_string(),
    };
    let limiter = &state.rate_limiter;
    if let Some(retry_after) = limiter.check(&key) {
        let mut response = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "status": "error",
                "message": "Rate limit exceeded, coba lagi nanti",
                "error_code": 429,
            })),
        )
            .into_response();
        if let Ok(value) = HeaderValue::from_str(&retry_after.to_string()) {
            response.headers_mut().insert("retry-after", value);
        }
        return response;
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::TenantRateLimiter;

    #[test]
    fn limiter_allows_up_to_limit_then_rejects_with_retry_after() {
        let limiter = TenantRateLimiter::new(2, 60);
        assert!(limiter.check("tenant:a").is_none());
        assert!(limiter.check("tenant:a").is_none());
        let retry = limiter.check("tenant:a").expect("terblokir setelah limit");
        assert!((1..=60).contains(&retry));
        // Kunci tenant lain tidak terpengaruh.
        assert!(limiter.check("tenant:b").is_none());
    }

    #[test]
    fn limiter_window_is_reported_in_seconds() {
        let limiter = TenantRateLimiter::new(1, 5);
        assert!(limiter.check("k").is_none());
        let retry = limiter.check("k").expect("limit tercapai");
        assert!((1..=5).contains(&retry));
    }
}
