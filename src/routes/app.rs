use axum::{extract::DefaultBodyLimit, extract::Extension, middleware, routing::get, Router};
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;
use utoipa_swagger_ui::SwaggerUi;

use crate::config::openapi::ApiDoc;
use crate::dtos::dto_app_state::AppState;
use crate::handlers::health_handlers;
use crate::helpers::security::{cors_layer, security_headers};
use crate::middlewares::rate_limit::tenant_rate_limit;
use crate::routes;

pub fn build_app(state: AppState) -> Router {
    let (router, api) = OpenApiRouter::with_openapi(ApiDoc::openapi()).split_for_parts();
    let cors = cors_layer(&state.config.cors_allowed_origins);

    let mut api_router = router
        .route("/health", get(health_handlers::health_check))
        .merge(routes::auth_routes::auth_routes())
        .merge(routes::rag_routes::rag_routes());

    for header_layer in security_headers() {
        api_router = api_router.layer(header_layer);
    }

    // Limit JSON body global; route upload multipart meng-override di
    // route-level (lihat `rag_routes.rs`) dan dibatasi streaming di handler.
    api_router = api_router.layer(DefaultBodyLimit::max(state.config.max_request_body_bytes));

    api_router
        .layer(Extension(state.clone()))
        .with_state(state)
        .layer(cors)
        // Rate limit per tenant setelah state tersedia via Extension<AppState>.
        .layer(middleware::from_fn(tenant_rate_limit))
        .merge(SwaggerUi::new("/swagger-ui").url("/api-docs/openapi.json", api))
}
