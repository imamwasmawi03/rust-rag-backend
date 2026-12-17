use axum::http::{header, HeaderMap};
use chrono::{Duration, Utc};
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::middlewares::api_error::APIError;

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub id: String,
    pub email: String,
    pub role: String,
    /// Selalu `false` untuk access token; dipakai menolak refresh token.
    pub is_refresh: bool,
    pub iat: usize,
    pub exp: usize,
}

/// Buat access token HS256.
pub fn encode_access_token(
    secret: &str,
    user_id: Uuid,
    email: &str,
    role: &str,
    expiry_hours: i64,
) -> Result<String, APIError> {
    let now = Utc::now();
    let claims = Claims {
        id: user_id.to_string(),
        email: email.to_ascii_lowercase(),
        role: role.to_string(),
        is_refresh: false,
        iat: now.timestamp() as usize,
        exp: (now + Duration::hours(expiry_hours.max(1))).timestamp() as usize,
    };

    encode(
        &Header::new(Algorithm::HS256),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|err| {
        tracing::error!("[jwt] encode gagal: {err}");
        APIError::internal()
    })
}

/// Decode & validasi access token. Menolak token kedaluwarsa, signature salah,
/// dan token bertipe refresh.
pub fn decode_access_token(secret: &str, token: &str) -> Result<Claims, APIError> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.leeway = 5;

    let data = decode::<Claims>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &validation,
    )
    .map_err(|_| APIError::unauthorized("Unauthorized"))?;

    if data.claims.is_refresh {
        return Err(APIError::unauthorized("Unauthorized"));
    }

    Ok(data.claims)
}

/// Ambil access token dari header `Authorization: Bearer <token>`.
pub fn extract_access_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            let (scheme, token) = value.split_once(' ')?;
            scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
        })
        .filter(|token| !token.is_empty())
        .map(|token| token.to_string())
}

pub fn normalize_email(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}
