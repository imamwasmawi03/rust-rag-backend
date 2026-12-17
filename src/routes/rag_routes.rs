use axum::{
    error_handling::HandleErrorLayer,
    extract::DefaultBodyLimit,
    http::{header, HeaderValue, StatusCode},
    middleware,
    response::IntoResponse,
    routing::{get, post, put},
    Json, Router,
};
use serde_json::json;
use tower::limit::ConcurrencyLimitLayer;
use tower::ServiceBuilder;

use crate::dtos::dto_app_state::AppState;
use crate::handlers::rag_handlers;
use crate::middlewares::rate_limit::tenant_rate_limit;
use crate::middlewares::role::{role_guard, ROLE_OWNER, ROLE_SUPER_ADMIN};

pub fn rag_routes() -> Router<AppState> {
    let rate_limiter = ServiceBuilder::new()
        .layer(ConcurrencyLimitLayer::new(64))
        .layer(HandleErrorLayer::new(|_| async {
            let mut response = (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "status": "error", "message": "Rate limit exceeded" })),
            )
                .into_response();
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
            response
        }));

    let protected = Router::new()
        // Collections
        .route(
            "/api/web/rag/collections",
            post(rag_handlers::create_collection).get(rag_handlers::list_collections),
        )
        .route(
            "/api/web/rag/collections/{id}",
            get(rag_handlers::get_collection)
                .patch(rag_handlers::update_collection)
                .delete(rag_handlers::delete_collection),
        )
        // Documents
        .route("/api/web/rag/documents", get(rag_handlers::list_documents))
        .route(
            "/api/web/rag/documents/upload",
            // Limit multipart lebih besar dari batas JSON default; ukuran file
            // sebenarnya divalidasi `RAG_UPLOAD_MAX_BYTES` di service.
            post(rag_handlers::upload_document).layer(DefaultBodyLimit::disable()),
        )
        .route("/api/web/rag/documents/url", post(rag_handlers::ingest_url))
        .route(
            "/api/web/rag/documents/ingest-url",
            post(rag_handlers::ingest_url),
        )
        .route(
            "/api/web/rag/documents/{id}",
            get(rag_handlers::get_document).delete(rag_handlers::delete_document),
        )
        .route(
            "/api/web/rag/documents/{id}/reindex",
            post(rag_handlers::reindex_document),
        )
        // Search
        .route("/api/web/rag/search", post(rag_handlers::search))
        // Alias hybrid (GUIDE 17): pipeline sama (semantic + keyword RRF).
        .route(
            "/api/web/rag/search/hybrid",
            post(rag_handlers::search_hybrid),
        )
        // Chat
        .route("/api/web/rag/chat", post(rag_handlers::chat))
        .route("/api/web/rag/chat/stream", post(rag_handlers::chat_stream))
        // Conversations
        .route(
            "/api/web/rag/conversations",
            get(rag_handlers::list_conversations),
        )
        .route(
            "/api/web/rag/conversations/{id}",
            get(rag_handlers::get_conversation).delete(rag_handlers::delete_conversation),
        )
        .route(
            "/api/web/rag/conversations/{id}/messages",
            get(rag_handlers::list_conversation_messages),
        )
        // Providers
        .route(
            "/api/web/rag/providers",
            get(rag_handlers::list_providers).post(rag_handlers::create_provider),
        )
        .route(
            "/api/web/rag/providers/{id}",
            put(rag_handlers::update_provider).delete(rag_handlers::delete_provider),
        )
        .route(
            "/api/web/rag/providers/health",
            get(rag_handlers::providers_health),
        )
        .route(
            "/api/web/rag/providers/test",
            post(rag_handlers::test_provider),
        )
        // Embedding spaces
        .route(
            "/api/web/rag/embedding-spaces",
            get(rag_handlers::list_embedding_spaces).post(rag_handlers::create_embedding_space),
        )
        .route(
            "/api/web/rag/embedding-spaces/{id}",
            axum::routing::delete(rag_handlers::delete_embedding_space),
        )
        // Usage
        .route("/api/web/rag/usage", get(rag_handlers::list_usage))
        .route(
            "/api/web/rag/usage/summary",
            get(rag_handlers::usage_summary),
        )
        .layer(middleware::from_fn(role_guard(vec![
            ROLE_OWNER,
            ROLE_SUPER_ADMIN,
        ])))
        .layer(middleware::from_fn(tenant_rate_limit));

    protected.layer(rate_limiter)
}
