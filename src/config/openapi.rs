use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};

use crate::dtos::dto_auth::{AuthOutput, LoginDto, MeOutput, RegisterDto, UserOutput};
use crate::dtos::dto_common::{PaginationMeta, QueryParams, ResponseOutput};
use crate::dtos::dto_rag::*;
use crate::handlers::{auth_handlers, health_handlers, rag_handlers};

struct SecurityAddon;

impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "bearer_auth",
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("JWT")
                        .build(),
                ),
            );
        }
    }
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Trixora RAG Engine API",
        version = "0.1.0",
        description = "Multi-tenant RAG Engine (Axum + SeaORM + PostgreSQL + pgvector)."
    ),
    paths(
        health_handlers::health_check,
        auth_handlers::register,
        auth_handlers::login,
        auth_handlers::me,
        rag_handlers::create_collection,
        rag_handlers::list_collections,
        rag_handlers::get_collection,
        rag_handlers::update_collection,
        rag_handlers::delete_collection,
        rag_handlers::upload_document,
        rag_handlers::ingest_url,
        rag_handlers::list_documents,
        rag_handlers::get_document,
        rag_handlers::delete_document,
        rag_handlers::reindex_document,
        rag_handlers::search,
        rag_handlers::search_hybrid,
        rag_handlers::chat,
        rag_handlers::chat_stream,
        rag_handlers::list_conversations,
        rag_handlers::get_conversation,
        rag_handlers::list_conversation_messages,
        rag_handlers::delete_conversation,
        rag_handlers::list_providers,
        rag_handlers::create_provider,
        rag_handlers::update_provider,
        rag_handlers::delete_provider,
        rag_handlers::providers_health,
        rag_handlers::test_provider,
        rag_handlers::list_embedding_spaces,
        rag_handlers::create_embedding_space,
        rag_handlers::delete_embedding_space,
        rag_handlers::list_usage,
        rag_handlers::usage_summary,
    ),
    components(schemas(
        RegisterDto,
        LoginDto,
        UserOutput,
        AuthOutput,
        MeOutput,
        ResponseOutput,
        PaginationMeta,
        QueryParams,
        health_handlers::HealthOutput,
        CreateRagCollectionDto,
        UpdateRagCollectionDto,
        rag_handlers::RagCollectionListQuery,
        RagCollectionOutput,
        RagCollectionResponse,
        PaginatedCollectionOutput,
        UploadRagDocumentDto,
        IngestRagUrlDto,
        RagDocumentListQuery,
        RagDocumentOutput,
        RagDocumentResponse,
        PaginatedDocumentOutput,
        RagProviderConfigDto,
        RagProviderConfigOutput,
        RagProviderListOutput,
        RagProviderResponse,
        RagProviderTestDto,
        RagProviderHealthOutput,
        RagProviderHealthListOutput,
        RagEmbeddingSpaceDto,
        RagEmbeddingSpaceOutput,
        RagEmbeddingSpaceResponse,
        RagEmbeddingSpaceListOutput,
        RagUsageOutput,
        PaginatedUsageOutput,
        RagUsageSummaryOutput,
        RagUsageOperationSummary,
        RagUsageSummaryResponse,
        RagUsageQuery,
        RagUsageSummaryQuery,
        RagSearchDto,
        RagSearchSource,
        RagSearchHit,
        RagSearchOutput,
        RagChatDto,
        RagCitation,
        RagChatOutput,
        RagConversationOutput,
        RagConversationResponse,
        PaginatedConversationOutput,
        RagMessageOutput,
        RagConversationMessagesOutput,
        RagConversationQuery,
        RagConversationListQuery,
    )),
    tags(
        (name = "System", description = "Kesehatan layanan"),
        (name = "Auth", description = "Registrasi dan login OWNER"),
        (name = "RAG Collections", description = "Kelola collection RAG"),
        (name = "RAG Documents", description = "Unggah dan kelola dokumen"),
        (name = "RAG Search", description = "Pencarian semantic, keyword, dan hybrid"),
        (name = "RAG Chat", description = "Chat RAG dengan sitasi dan riwayat percakapan"),
        (name = "RAG Providers", description = "Konfigurasi provider AI"),
        (name = "RAG Embedding Spaces", description = "Ruang embedding"),
        (name = "RAG Usage", description = "Riwayat dan ringkasan usage"),
    ),
    modifiers(&SecurityAddon),
)]
pub struct ApiDoc;
