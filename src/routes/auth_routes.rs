use axum::{
    error_handling::HandleErrorLayer,
    http::StatusCode,
    middleware,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use serde_json::json;
use tower::limit::ConcurrencyLimitLayer;
use tower::ServiceBuilder;

use crate::dtos::dto_app_state::AppState;
use crate::handlers::auth_handlers;
use crate::middlewares::role::{role_guard, ROLE_OWNER, ROLE_SUPER_ADMIN};

pub fn auth_routes() -> Router<AppState> {
    let rate_limiter = ServiceBuilder::new()
        .layer(ConcurrencyLimitLayer::new(40))
        .layer(HandleErrorLayer::new(|_| async {
            (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "status": "error", "message": "Rate limit exceeded" })),
            )
                .into_response()
        }));

    let public_routes = Router::new()
        .route("/api/web/auth/register", post(auth_handlers::register))
        .route("/api/web/auth/login", post(auth_handlers::login));

    let protected_routes = Router::new()
        .route("/api/web/auth/me", get(auth_handlers::me))
        .layer(middleware::from_fn(role_guard(vec![
            ROLE_OWNER,
            ROLE_SUPER_ADMIN,
        ])));

    public_routes.merge(protected_routes).layer(rate_limiter)
}
