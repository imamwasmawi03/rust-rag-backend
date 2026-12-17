use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};

use crate::auth::AuthUser;
use crate::dtos::dto_app_state::AppState;
use crate::dtos::dto_auth::{AuthOutput, LoginDto, MeOutput, RegisterDto};
use crate::services::auth_service::AuthService;

#[utoipa::path(
    post,
    path = "/api/web/auth/register",
    request_body = RegisterDto,
    responses(
        (status = 201, description = "Akun OWNER dibuat", body = AuthOutput),
        (status = 400, description = "Validasi gagal"),
        (status = 409, description = "Email sudah terdaftar"),
    ),
    tag = "Auth",
)]
pub async fn register(State(state): State<AppState>, Json(payload): Json<RegisterDto>) -> Response {
    match AuthService::register(&state.db, &state.config, &payload).await {
        Ok(output) => (StatusCode::CREATED, Json(output)).into_response(),
        Err(err) => err.to_app_error().into_response(),
    }
}

#[utoipa::path(
    post,
    path = "/api/web/auth/login",
    request_body = LoginDto,
    responses(
        (status = 200, description = "Login berhasil", body = AuthOutput),
        (status = 400, description = "Validasi gagal"),
        (status = 401, description = "Kredensial salah"),
    ),
    tag = "Auth",
)]
pub async fn login(State(state): State<AppState>, Json(payload): Json<LoginDto>) -> Response {
    match AuthService::login(&state.db, &state.config, &payload).await {
        Ok(output) => (StatusCode::OK, Json(output)).into_response(),
        Err(err) => err.to_app_error().into_response(),
    }
}

#[utoipa::path(
    get,
    path = "/api/web/auth/me",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Profil pemanggil", body = MeOutput),
        (status = 401, description = "Unauthorized"),
    ),
    tag = "Auth",
)]
pub async fn me(user: AuthUser) -> Response {
    Json(AuthService::me(&user)).into_response()
}
