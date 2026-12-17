use axum::{
    body::Body,
    http::{Request, StatusCode},
    middleware::Next,
    response::Response,
};
use futures::future::BoxFuture;
use sea_orm::EntityTrait;
use uuid::Uuid;

use super::{api_error::APIError, jwt};
use crate::dtos::dto_app_state::AppState;

pub const ROLE_OWNER: &str = "OWNER";
pub const ROLE_SUPER_ADMIN: &str = "SUPER_ADMIN";

/// Middleware role guard: verifikasi token, muat identitas terbaru dari DB,
/// lalu sisipkan `entity::users::Model` ke request extensions.
///
/// `SUPER_ADMIN` selalu lolos (sesuai konvensi Trixora), tetapi akses data
/// tetap dibatasi ke tenant miliknya pada layer service/repository.
pub fn role_guard(
    allowed_roles: Vec<&'static str>,
) -> impl Fn(Request<Body>, Next) -> BoxFuture<'static, Result<Response, APIError>>
       + Clone
       + Send
       + Sync
       + 'static {
    move |req, next| {
        let allowed_roles = allowed_roles.clone();
        Box::pin(async move {
            // Preflight CORS tidak membawa token.
            if req.method() == axum::http::Method::OPTIONS {
                return Ok(next.run(req).await);
            }

            let state = req
                .extensions()
                .get::<AppState>()
                .cloned()
                .ok_or_else(APIError::internal)?;

            let token = jwt::extract_access_token(req.headers()).ok_or_else(|| {
                APIError::new(StatusCode::UNAUTHORIZED, "No auth token found", Some(40))
            })?;

            let claims = jwt::decode_access_token(&state.config.jwt_secret, &token)?;

            let user_id =
                Uuid::parse_str(&claims.id).map_err(|_| APIError::unauthorized("Unauthorized"))?;

            let identity = entity::users::Entity::find_by_id(user_id)
                .one(&state.db)
                .await
                .map_err(|err| {
                    tracing::error!("[role_guard] lookup identity gagal: {err}");
                    APIError::internal()
                })?
                .ok_or_else(|| APIError::unauthorized("Unauthorized"))?;

            if !identity.email.eq_ignore_ascii_case(&claims.email) {
                return Err(APIError::unauthorized("Unauthorized"));
            }

            if !identity.status.eq_ignore_ascii_case("ACTIVE") {
                return Err(APIError::forbidden("Akun tidak aktif"));
            }

            let has_access = identity.role.eq_ignore_ascii_case(ROLE_SUPER_ADMIN)
                || allowed_roles
                    .iter()
                    .any(|role| identity.role.eq_ignore_ascii_case(role));

            if !has_access {
                return Err(APIError::forbidden("Forbidden: insufficient role"));
            }

            let mut req = req;
            req.extensions_mut().insert(identity);
            Ok(next.run(req).await)
        })
    }
}
