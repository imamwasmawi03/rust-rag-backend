// =====================================================================
// DTO RAG ENGINE
//
// Semua request/response publik terpisah dari entity database. Ownership
// (`owner_id`) TIDAK pernah diterima dari payload; selalu dari AuthUser.
// =====================================================================

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;
use validator::Validate;

use crate::dtos::dto_common::{PaginationMeta, ResponseOutput};

pub const DEFAULT_CHUNK_SIZE: i32 = 700;
pub const DEFAULT_CHUNK_OVERLAP: i32 = 100;
pub const DEFAULT_TOP_K: i32 = 5;
pub const MAX_PAGE_SIZE: usize = 100;

// =====================================================================
// COLLECTIONS
// =====================================================================

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct CreateRagCollectionDto {
    #[validate(length(min = 2, max = 150, message = "nama collection 2-150 karakter"))]
    pub name: String,

    #[serde(default)]
    #[validate(length(max = 2000, message = "deskripsi maksimal 2000 karakter"))]
    pub description: Option<String>,

    /// Opsional: embedding space milik tenant. Default: embedding space
    /// default tenant.
    #[serde(default)]
    pub embedding_space_id: Option<Uuid>,

    /// Opsional: provider config LLM milik tenant untuk chat.
    #[serde(default)]
    pub llm_provider_config_id: Option<Uuid>,

    #[serde(default)]
    #[validate(range(min = 100, max = 8000, message = "chunk_size 100-8000 token"))]
    pub chunk_size: Option<i32>,

    #[serde(default)]
    #[validate(range(min = 0, max = 7999, message = "chunk_overlap 0-7999 token"))]
    pub chunk_overlap: Option<i32>,

    #[serde(default)]
    pub chunk_strategy: Option<String>,

    #[serde(default)]
    #[validate(range(min = 1, max = 50, message = "top_k 1-50"))]
    pub top_k: Option<i32>,

    #[serde(default)]
    #[validate(range(min = 0.0, max = 1.0, message = "similarity_threshold 0..1"))]
    pub similarity_threshold: Option<f64>,

    #[serde(default)]
    #[validate(range(min = 0.0, max = 1.0, message = "semantic_weight 0..1"))]
    pub semantic_weight: Option<f64>,

    #[serde(default)]
    #[validate(range(min = 0.0, max = 1.0, message = "keyword_weight 0..1"))]
    pub keyword_weight: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, Validate, ToSchema)]
pub struct UpdateRagCollectionDto {
    #[serde(default)]
    #[validate(length(min = 2, max = 150, message = "nama collection 2-150 karakter"))]
    pub name: Option<String>,

    #[serde(default)]
    #[validate(length(max = 2000, message = "deskripsi maksimal 2000 karakter"))]
    pub description: Option<String>,

    #[serde(default)]
    pub status: Option<String>,

    #[serde(default)]
    pub llm_provider_config_id: Option<Uuid>,

    #[serde(default)]
    #[validate(range(min = 100, max = 8000, message = "chunk_size 100-8000 token"))]
    pub chunk_size: Option<i32>,

    #[serde(default)]
    #[validate(range(min = 0, max = 7999, message = "chunk_overlap 0-7999 token"))]
    pub chunk_overlap: Option<i32>,

    #[serde(default)]
    pub chunk_strategy: Option<String>,

    #[serde(default)]
    #[validate(range(min = 1, max = 50, message = "top_k 1-50"))]
    pub top_k: Option<i32>,

    #[serde(default)]
    #[validate(range(min = 0.0, max = 1.0, message = "similarity_threshold 0..1"))]
    pub similarity_threshold: Option<f64>,

    #[serde(default)]
    #[validate(range(min = 0.0, max = 1.0, message = "semantic_weight 0..1"))]
    pub semantic_weight: Option<f64>,

    #[serde(default)]
    #[validate(range(min = 0.0, max = 1.0, message = "keyword_weight 0..1"))]
    pub keyword_weight: Option<f64>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagCollectionOutput {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub status: String,
    pub embedding_space_id: Uuid,
    pub embedding_model: Option<String>,
    pub embedding_dimensions: Option<i32>,
    pub llm_provider_config_id: Option<Uuid>,
    pub chunk_size: i32,
    pub chunk_overlap: i32,
    pub chunk_strategy: String,
    pub top_k: i32,
    pub similarity_threshold: f64,
    pub semantic_weight: f64,
    pub keyword_weight: f64,
    pub document_count: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RagCollectionResponse {
    pub status: String,
    pub message: String,
    pub data: RagCollectionOutput,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PaginatedCollectionOutput {
    pub status: String,
    pub data: Vec<RagCollectionOutput>,
    pub pagination: PaginationMeta,
}

// =====================================================================
// DOCUMENTS
// =====================================================================

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct UploadRagDocumentDto {
    /// Bila kosong, diambil dari multipart form field `collection_id`.
    #[serde(default)]
    pub collection_id: Option<Uuid>,
    #[serde(default)]
    #[validate(length(max = 300))]
    pub title: Option<String>,
}

/// Skema `multipart/form-data` untuk `POST /api/web/rag/documents/upload`.
/// Dipakai hanya agar OpenAPI/Swagger UI menampilkan input file (`binary`),
/// bukan body string. Handler membaca field secara streaming lewat
/// `axum::extract::Multipart`, bukan men-deserialize struct ini.
#[derive(Debug, Clone, ToSchema)]
pub struct RagDocumentUploadForm {
    /// UUID collection tujuan (milik tenant).
    #[schema(value_type = String, format = Uuid)]
    pub collection_id: String,

    /// Judul dokumen (opsional; default nama file).
    #[schema(nullable = true)]
    pub title: Option<String>,

    /// File dokumen: PDF, DOCX, TXT, MD, HTML, CSV, atau JSON.
    #[schema(value_type = String, format = Binary)]
    pub file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct IngestRagUrlDto {
    pub collection_id: Uuid,

    #[validate(url(message = "url tidak valid"), length(max = 2000))]
    pub url: String,

    #[serde(default)]
    #[validate(length(max = 300))]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct RagDocumentListQuery {
    pub page: Option<usize>,
    pub page_size: Option<usize>,
    pub search: Option<String>,
    pub status: Option<String>,
    pub collection_id: Option<Uuid>,
}

impl RagDocumentListQuery {
    pub fn page(&self) -> usize {
        self.page.unwrap_or(1).max(1)
    }

    pub fn page_size(&self) -> usize {
        self.page_size.unwrap_or(20).clamp(1, MAX_PAGE_SIZE)
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagDocumentOutput {
    pub id: Uuid,
    pub collection_id: Uuid,
    pub title: String,
    pub source_type: String,
    pub source_url: Option<String>,
    pub original_filename: Option<String>,
    pub mime_type: Option<String>,
    pub file_size: Option<i64>,
    pub checksum: Option<String>,
    pub page_count: Option<i32>,
    pub status: String,
    pub error_message: Option<String>,
    pub chunk_count: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RagDocumentResponse {
    pub status: String,
    pub message: String,
    pub data: RagDocumentOutput,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PaginatedDocumentOutput {
    pub status: String,
    pub data: Vec<RagDocumentOutput>,
    pub pagination: PaginationMeta,
}

// =====================================================================
// SEARCH
// =====================================================================

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct RagSearchDto {
    #[validate(length(min = 1, max = 2000, message = "query 1-2000 karakter"))]
    pub query: String,

    /// Opsional: batasi pencarian ke satu collection milik tenant.
    #[serde(default)]
    pub collection_id: Option<Uuid>,

    #[serde(default)]
    #[validate(range(min = 1, max = 50, message = "top_k 1-50"))]
    pub top_k: Option<i32>,

    #[serde(default)]
    #[validate(range(min = 0.0, max = 1.0, message = "similarity_threshold 0..1"))]
    pub similarity_threshold: Option<f64>,

    #[serde(default)]
    #[validate(range(min = 0.0, max = 1.0, message = "semantic_weight 0..1"))]
    pub semantic_weight: Option<f64>,

    #[serde(default)]
    #[validate(range(min = 0.0, max = 1.0, message = "keyword_weight 0..1"))]
    pub keyword_weight: Option<f64>,

    /// Rerank opsional (memerlukan provider reranker yang dikonfigurasi).
    #[serde(default)]
    pub rerank: Option<bool>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagSearchSource {
    pub document_id: Uuid,
    pub document_title: String,
    pub page_number: Option<i32>,
    pub chunk_index: i32,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagSearchHit {
    pub chunk_id: Uuid,
    pub document_id: Uuid,
    pub collection_id: Uuid,
    pub content: String,
    pub score: f64,
    pub semantic_score: Option<f64>,
    pub keyword_score: Option<f64>,
    pub page_number: Option<i32>,
    pub chunk_index: i32,
    pub source: RagSearchSource,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagSearchOutput {
    pub status: String,
    pub data: Vec<RagSearchHit>,
    pub total: usize,
    pub mode: String,
}

// =====================================================================
// CHAT
// =====================================================================

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct RagChatDto {
    #[validate(length(min = 1, max = 4000, message = "message 1-4000 karakter"))]
    pub message: String,

    #[serde(default)]
    pub conversation_id: Option<Uuid>,

    /// Opsional: collection untuk retrieval. Bila kosong memakai semua
    /// collection aktif milik tenant.
    #[serde(default)]
    pub collection_id: Option<Uuid>,

    #[serde(default)]
    #[validate(range(min = 0.0, max = 2.0, message = "temperature 0..2"))]
    pub temperature: Option<f32>,

    #[serde(default)]
    #[validate(range(min = 16, max = 8192, message = "max_tokens 16-8192"))]
    pub max_tokens: Option<i32>,

    #[serde(default)]
    pub top_k: Option<i32>,

    #[serde(default)]
    pub rerank: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RagCitation {
    pub index: usize,
    pub chunk_id: Uuid,
    pub document_id: Uuid,
    pub document_title: String,
    pub page_number: Option<i32>,
    pub chunk_index: i32,
    pub url: Option<String>,
    pub excerpt: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagChatOutput {
    pub status: String,
    pub conversation_id: Uuid,
    pub message_id: Uuid,
    pub answer: String,
    pub citations: Vec<RagCitation>,
    pub model: String,
    pub prompt_tokens: i32,
    pub completion_tokens: i32,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagConversationOutput {
    pub id: Uuid,
    pub title: Option<String>,
    pub collection_id: Option<Uuid>,
    pub llm_provider_config_id: Option<Uuid>,
    pub model: Option<String>,
    pub message_count: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RagConversationResponse {
    pub status: String,
    pub data: RagConversationOutput,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PaginatedConversationOutput {
    pub status: String,
    pub data: Vec<RagConversationOutput>,
    pub pagination: PaginationMeta,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagMessageOutput {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub role: String,
    pub content: String,
    pub citations: serde_json::Value,
    pub prompt_tokens: i32,
    pub completion_tokens: i32,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RagConversationMessagesOutput {
    pub status: String,
    pub data: Vec<RagMessageOutput>,
    pub pagination: PaginationMeta,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct RagConversationQuery {
    pub id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct RagConversationListQuery {
    pub page: Option<usize>,
    pub page_size: Option<usize>,
}

impl RagConversationListQuery {
    pub fn page(&self) -> usize {
        self.page.unwrap_or(1).max(1)
    }

    pub fn page_size(&self) -> usize {
        self.page_size.unwrap_or(20).clamp(1, MAX_PAGE_SIZE)
    }
}

// =====================================================================
// PROVIDERS
// =====================================================================

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct RagProviderConfigDto {
    /// llm | embedding | reranker
    #[validate(length(min = 2, max = 20))]
    pub kind: String,

    /// openai_compatible
    #[validate(length(min = 2, max = 40))]
    pub provider: String,

    #[serde(default)]
    pub label: Option<String>,

    #[validate(url(message = "base_url tidak valid"), length(max = 500))]
    pub base_url: String,

    /// API key (opsional untuk gateway yang tidak memerlukan auth). Disimpan
    /// terenkripsi, tidak pernah dikembalikan ke client.
    #[serde(default)]
    pub api_key: Option<String>,

    #[validate(length(min = 1, max = 150))]
    pub model: String,

    /// Wajib untuk embedding: dimensi output model (allowlist 384/768/1024/1536).
    #[serde(default)]
    pub dimensions: Option<i32>,

    #[serde(default)]
    #[validate(range(min = 5, max = 600, message = "timeout_secs 5-600"))]
    pub timeout_secs: Option<i32>,

    #[serde(default)]
    #[validate(range(min = 0, max = 10, message = "max_retries 0-10"))]
    pub max_retries: Option<i32>,

    #[serde(default)]
    pub is_default: Option<bool>,

    #[serde(default)]
    pub is_active: Option<bool>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagProviderConfigOutput {
    pub id: Uuid,
    pub kind: String,
    pub provider: String,
    pub label: Option<String>,
    pub base_url: String,
    pub model: String,
    pub dimensions: Option<i32>,
    pub timeout_secs: i32,
    pub max_retries: i32,
    pub is_default: bool,
    pub is_active: bool,
    /// `true` bila API key tersimpan; nilainya tidak pernah dikembalikan.
    pub has_api_key: bool,
    /// Hanya 4 karakter terakhir (untuk identifikasi di UI). Tidak pernah
    /// berisi secret lengkap.
    pub api_key_hint: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RagProviderListOutput {
    pub status: String,
    pub data: Vec<RagProviderConfigOutput>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RagProviderResponse {
    pub status: String,
    pub message: String,
    pub data: RagProviderConfigOutput,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct RagProviderTestDto {
    /// id provider config tersimpan yang akan diuji.
    pub provider_config_id: Uuid,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagProviderHealthOutput {
    pub provider_config_id: Uuid,
    pub kind: String,
    pub provider: String,
    pub model: String,
    pub healthy: bool,
    pub latency_ms: i64,
    pub message: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RagProviderHealthListOutput {
    pub status: String,
    pub data: Vec<RagProviderHealthOutput>,
}

// =====================================================================
// EMBEDDING SPACES
// =====================================================================

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct RagEmbeddingSpaceDto {
    #[validate(length(min = 2, max = 40))]
    pub provider: String,

    #[validate(length(min = 1, max = 150))]
    pub model: String,

    #[validate(range(min = 1, max = 4096))]
    pub dimensions: i32,

    #[serde(default)]
    pub distance_metric: Option<String>,

    #[serde(default)]
    pub version: Option<String>,

    /// Provider config embedding milik tenant yang dipakai space ini.
    #[serde(default)]
    pub provider_config_id: Option<Uuid>,

    #[serde(default)]
    pub is_active: Option<bool>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagEmbeddingSpaceOutput {
    pub id: Uuid,
    pub provider: String,
    pub model: String,
    pub dimensions: i32,
    pub distance_metric: String,
    pub version: String,
    pub provider_config_id: Option<Uuid>,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RagEmbeddingSpaceResponse {
    pub status: String,
    pub data: RagEmbeddingSpaceOutput,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RagEmbeddingSpaceListOutput {
    pub status: String,
    pub data: Vec<RagEmbeddingSpaceOutput>,
}

// =====================================================================
// USAGE
// =====================================================================

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagUsageOutput {
    pub id: Uuid,
    pub collection_id: Option<Uuid>,
    pub conversation_id: Option<Uuid>,
    pub operation: String,
    pub provider: String,
    pub model: String,
    pub prompt_tokens: i32,
    pub completion_tokens: i32,
    pub embedding_tokens: i32,
    pub vector_count: i32,
    pub latency_ms: i32,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PaginatedUsageOutput {
    pub status: String,
    pub data: Vec<RagUsageOutput>,
    pub pagination: PaginationMeta,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagUsageSummaryOutput {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub total_requests: i64,
    pub total_prompt_tokens: i64,
    pub total_completion_tokens: i64,
    pub total_embedding_tokens: i64,
    pub total_vector_count: i64,
    pub avg_latency_ms: f64,
    pub by_operation: Vec<RagUsageOperationSummary>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RagUsageOperationSummary {
    pub operation: String,
    pub requests: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub embedding_tokens: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RagUsageSummaryResponse {
    pub status: String,
    pub data: RagUsageSummaryOutput,
}

#[derive(Debug, Clone, Serialize, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct RagUsageQuery {
    pub page: Option<usize>,
    pub page_size: Option<usize>,
    pub operation: Option<String>,
    pub collection_id: Option<Uuid>,
}

impl RagUsageQuery {
    pub fn page(&self) -> usize {
        self.page.unwrap_or(1).max(1)
    }

    pub fn page_size(&self) -> usize {
        self.page_size.unwrap_or(20).clamp(1, MAX_PAGE_SIZE)
    }

    pub fn offset(&self) -> u64 {
        ((self.page() - 1) * self.page_size()) as u64
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct RagUsageSummaryQuery {
    /// Jumlah hari ke belakang (default 30, maksimal 365).
    pub days: Option<i64>,
}

// =====================================================================
// PAGINATED OUTPUT GENERIC
// =====================================================================

#[derive(Debug, Serialize, ToSchema)]
pub struct PaginatedOutput<T: ToSchema> {
    pub status: String,
    pub data: Vec<T>,
    pub pagination: PaginationMeta,
}

// =====================================================================
// MAPPERS
// =====================================================================

impl From<&entity::rag_provider_configs::Model> for RagProviderConfigOutput {
    fn from(model: &entity::rag_provider_configs::Model) -> Self {
        let has_api_key = model
            .api_key_encrypted
            .as_ref()
            .is_some_and(|value| !value.is_empty());

        // Hint dari ciphertext tidak berguna (acak); `has_api_key` sudah cukup
        // untuk UI. Turunan secret tidak pernah keluar dari server.
        Self {
            id: model.id,
            kind: model.kind.clone(),
            provider: model.provider.clone(),
            label: model.label.clone(),
            base_url: model.base_url.clone(),
            model: model.model.clone(),
            dimensions: model.dimensions,
            timeout_secs: model.timeout_secs,
            max_retries: model.max_retries,
            is_default: model.is_default,
            is_active: model.is_active,
            has_api_key,
            api_key_hint: None,
            created_at: model.created_at.with_timezone(&Utc),
            updated_at: model.updated_at.with_timezone(&Utc),
        }
    }
}

impl From<&entity::rag_embedding_spaces::Model> for RagEmbeddingSpaceOutput {
    fn from(model: &entity::rag_embedding_spaces::Model) -> Self {
        Self {
            id: model.id,
            provider: model.provider.clone(),
            model: model.model.clone(),
            dimensions: model.dimensions,
            distance_metric: model.distance_metric.clone(),
            version: model.version.clone(),
            provider_config_id: model.provider_config_id,
            is_active: model.is_active,
            created_at: model.created_at.with_timezone(&Utc),
        }
    }
}

impl From<entity::rag_collections::Model> for RagCollectionOutput {
    fn from(model: entity::rag_collections::Model) -> Self {
        Self {
            id: model.id,
            name: model.name,
            slug: model.slug,
            description: model.description,
            status: model.status,
            embedding_space_id: model.embedding_space_id,
            embedding_model: None,
            embedding_dimensions: None,
            llm_provider_config_id: model.llm_provider_config_id,
            chunk_size: model.chunk_size,
            chunk_overlap: model.chunk_overlap,
            chunk_strategy: model.chunk_strategy,
            top_k: model.top_k,
            similarity_threshold: model.similarity_threshold,
            semantic_weight: model.semantic_weight,
            keyword_weight: model.keyword_weight,
            document_count: 0,
            created_at: model.created_at.with_timezone(&Utc),
            updated_at: model.updated_at.with_timezone(&Utc),
        }
    }
}

impl From<&entity::rag_documents::Model> for RagDocumentOutput {
    fn from(model: &entity::rag_documents::Model) -> Self {
        Self {
            id: model.id,
            collection_id: model.collection_id,
            title: model.title.clone(),
            source_type: model.source_type.clone(),
            source_url: model.source_url.clone(),
            original_filename: model.original_filename.clone(),
            mime_type: model.mime_type.clone(),
            file_size: model.file_size,
            checksum: model.checksum.clone(),
            page_count: model.page_count,
            status: model.status.clone(),
            error_message: model.error_message.clone(),
            chunk_count: 0,
            created_at: model.created_at.with_timezone(&Utc),
            updated_at: model.updated_at.with_timezone(&Utc),
        }
    }
}

impl From<entity::rag_usage_logs::Model> for RagUsageOutput {
    fn from(model: entity::rag_usage_logs::Model) -> Self {
        Self {
            id: model.id,
            collection_id: model.collection_id,
            conversation_id: model.conversation_id,
            operation: model.operation,
            provider: model.provider,
            model: model.model,
            prompt_tokens: model.prompt_tokens,
            completion_tokens: model.completion_tokens,
            embedding_tokens: model.embedding_tokens,
            vector_count: model.vector_count,
            latency_ms: model.latency_ms,
            status: model.status,
            created_at: model.created_at.with_timezone(&Utc),
        }
    }
}

impl From<entity::rag_messages::Model> for RagMessageOutput {
    fn from(model: entity::rag_messages::Model) -> Self {
        Self {
            id: model.id,
            conversation_id: model.conversation_id,
            role: model.role,
            content: model.content,
            citations: model.citations,
            prompt_tokens: model.prompt_tokens,
            completion_tokens: model.completion_tokens,
            created_at: model.created_at.with_timezone(&Utc),
        }
    }
}

pub type RagDeleteResponse = ResponseOutput;
