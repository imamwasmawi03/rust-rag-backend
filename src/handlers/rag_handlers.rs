use axum::{
    extract::{Multipart, Path, Query, State},
    http::{header, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    Json,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::dtos::dto_app_state::AppState;
use crate::dtos::dto_common::{PaginationMeta, ResponseOutput};
use crate::dtos::dto_rag::*;
use crate::services::error::ServiceError;
use crate::services::rag_chat_service::{event_to_sse, RagChatService};
use crate::services::rag_collection_service::RagCollectionService;
use crate::services::rag_conversation_service::RagConversationService;
use crate::services::rag_document_service::RagDocumentService;
use crate::services::rag_embedding_space_service::RagEmbeddingSpaceService;
use crate::services::rag_provider_service::RagProviderService;
use crate::services::rag_search_service::RagSearchService;
use crate::services::rag_usage_service::RagUsageService;

fn err_response(err: ServiceError) -> Response {
    err.to_app_error().into_response()
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::IntoParams, utoipa::ToSchema)]
#[into_params(parameter_in = Query)]
pub struct RagCollectionListQuery {
    pub page: Option<usize>,
    pub page_size: Option<usize>,
    pub search: Option<String>,
    pub status: Option<String>,
}

impl RagCollectionListQuery {
    pub fn page(&self) -> usize {
        self.page.unwrap_or(1).max(1)
    }

    pub fn page_size(&self) -> usize {
        self.page_size.unwrap_or(20).clamp(1, MAX_PAGE_SIZE)
    }
}

// =====================================================================
// COLLECTIONS
// =====================================================================

#[utoipa::path(
    post,
    path = "/api/web/rag/collections",
    security(("bearer_auth" = [])),
    request_body = CreateRagCollectionDto,
    responses(
        (status = 201, description = "Collection dibuat", body = RagCollectionResponse),
        (status = 400, description = "Validasi gagal"),
        (status = 401, description = "Unauthorized"),
    ),
    tag = "RAG Collections",
)]
pub async fn create_collection(
    State(state): State<AppState>,
    user: AuthUser,
    Json(payload): Json<CreateRagCollectionDto>,
) -> Response {
    match RagCollectionService::create(&state, &user, &payload).await {
        Ok(output) => (
            StatusCode::CREATED,
            Json(RagCollectionResponse {
                status: "success".to_string(),
                message: "Collection berhasil dibuat".to_string(),
                data: output,
            }),
        )
            .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    get,
    path = "/api/web/rag/collections",
    security(("bearer_auth" = [])),
    params(RagCollectionListQuery),
    responses(
        (status = 200, description = "Daftar collection", body = PaginatedCollectionOutput),
        (status = 401, description = "Unauthorized"),
    ),
    tag = "RAG Collections",
)]
pub async fn list_collections(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<RagCollectionListQuery>,
) -> Response {
    let page = query.page();
    let page_size = query.page_size();
    match RagCollectionService::list(
        &state,
        &user,
        page,
        page_size,
        query.search.as_deref(),
        query.status.as_deref(),
    )
    .await
    {
        Ok((items, pagination)) => Json(PaginatedCollectionOutput {
            status: "success".to_string(),
            data: items,
            pagination,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    get,
    path = "/api/web/rag/collections/{id}",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "ID collection")),
    responses(
        (status = 200, description = "Detail collection", body = RagCollectionResponse),
        (status = 404, description = "Tidak ditemukan"),
    ),
    tag = "RAG Collections",
)]
pub async fn get_collection(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Response {
    match RagCollectionService::get_detail(&state, &user, id).await {
        Ok(output) => Json(RagCollectionResponse {
            status: "success".to_string(),
            message: "OK".to_string(),
            data: output,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    patch,
    path = "/api/web/rag/collections/{id}",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "ID collection")),
    request_body = UpdateRagCollectionDto,
    responses(
        (status = 200, description = "Collection diperbarui", body = RagCollectionResponse),
        (status = 400, description = "Validasi gagal"),
        (status = 404, description = "Tidak ditemukan"),
    ),
    tag = "RAG Collections",
)]
pub async fn update_collection(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateRagCollectionDto>,
) -> Response {
    match RagCollectionService::update(&state, &user, id, &payload).await {
        Ok(output) => Json(RagCollectionResponse {
            status: "success".to_string(),
            message: "Collection berhasil diperbarui".to_string(),
            data: output,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    delete,
    path = "/api/web/rag/collections/{id}",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "ID collection")),
    responses(
        (status = 200, description = "Collection dihapus", body = ResponseOutput),
        (status = 404, description = "Tidak ditemukan"),
    ),
    tag = "RAG Collections",
)]
pub async fn delete_collection(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Response {
    match RagCollectionService::delete(&state, &user, id).await {
        Ok(()) => Json(ResponseOutput::success("Collection berhasil dihapus")).into_response(),
        Err(err) => err_response(err),
    }
}

// =====================================================================
// DOCUMENTS
// =====================================================================

#[utoipa::path(
    post,
    path = "/api/web/rag/documents/upload",
    security(("bearer_auth" = [])),
    request_body(content = inline(RagDocumentUploadForm), content_type = "multipart/form-data"),
    responses(
        (status = 201, description = "Dokumen diunggah & diantrekan", body = RagDocumentResponse),
        (status = 400, description = "Validasi gagal"),
        (status = 413, description = "File terlalu besar"),
    ),
    tag = "RAG Documents",
)]
pub async fn upload_document(
    State(state): State<AppState>,
    user: AuthUser,
    mut multipart: Multipart,
) -> Response {
    let mut collection_id: Option<Uuid> = None;
    let mut title: Option<String> = None;
    let mut file: Option<(String, Option<String>, Vec<u8>)> = None;

    loop {
        match multipart.next_field().await {
            Ok(Some(field)) => {
                let name = field.name().unwrap_or("").to_string();
                match name.as_str() {
                    "collection_id" => match field.text().await {
                        Ok(text) => {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                match Uuid::parse_str(trimmed) {
                                    Ok(id) => collection_id = Some(id),
                                    Err(_) => {
                                        return err_response(ServiceError::Validation(
                                            "collection_id harus UUID yang valid".to_string(),
                                        ))
                                    }
                                }
                            }
                        }
                        Err(_) => {
                            return err_response(ServiceError::Validation(
                                "Gagal membaca field collection_id".to_string(),
                            ))
                        }
                    },
                    "title" => {
                        if let Ok(text) = field.text().await {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                title = Some(trimmed.to_string());
                            }
                        }
                    }
                    "file" => {
                        let filename = field
                            .file_name()
                            .map(|value| value.to_string())
                            .unwrap_or_default();
                        let content_type = field.content_type().map(|value| value.to_string());
                        // Baca file secara streaming dengan batas ukuran agar
                        // memori tidak habis oleh upload raksasa. Batas tetap
                        // divalidasi di service (`RAG_UPLOAD_MAX_BYTES`).
                        let cap = state.config.upload_max_bytes;
                        let mut buf: Vec<u8> = Vec::new();
                        let mut too_large = false;
                        let mut field = field;
                        loop {
                            match field.chunk().await {
                                Ok(Some(chunk)) => {
                                    if buf.len().saturating_add(chunk.len()) > cap {
                                        too_large = true;
                                        break;
                                    }
                                    buf.extend_from_slice(&chunk);
                                }
                                Ok(None) => break,
                                Err(_) => {
                                    return err_response(ServiceError::Validation(
                                        "Gagal membaca isi file".to_string(),
                                    ))
                                }
                            }
                        }
                        if too_large {
                            return err_response(ServiceError::Validation(format!(
                                "Ukuran file melebihi batas maksimum ({cap} byte)"
                            )));
                        }
                        file = Some((filename, content_type, buf));
                    }
                    _ => {
                        // Abaikan field tak dikenal.
                        let _ = field.bytes().await;
                    }
                }
            }
            Ok(None) => break,
            Err(_) => {
                return err_response(ServiceError::Validation(
                    "Request multipart tidak valid".to_string(),
                ))
            }
        }
    }

    let Some(collection_id) = collection_id else {
        return err_response(ServiceError::Validation(
            "collection_id wajib diisi".to_string(),
        ));
    };
    let Some((filename, content_type, bytes)) = file else {
        return err_response(ServiceError::Validation("file wajib diisi".to_string()));
    };

    match RagDocumentService::upload(
        &state,
        &user,
        &filename,
        content_type.as_deref(),
        &bytes,
        collection_id,
        title.as_deref(),
    )
    .await
    {
        Ok(output) => (
            StatusCode::CREATED,
            Json(RagDocumentResponse {
                status: "success".to_string(),
                message: "Dokumen berhasil diunggah dan sedang diproses".to_string(),
                data: output,
            }),
        )
            .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    post,
    path = "/api/web/rag/documents/ingest-url",
    security(("bearer_auth" = [])),
    request_body = IngestRagUrlDto,
    responses(
        (status = 201, description = "URL diantrekan", body = RagDocumentResponse),
        (status = 400, description = "Validasi gagal / URL tidak diizinkan"),
    ),
    tag = "RAG Documents",
)]
pub async fn ingest_url(
    State(state): State<AppState>,
    user: AuthUser,
    Json(payload): Json<IngestRagUrlDto>,
) -> Response {
    match RagDocumentService::ingest_url(&state, &user, &payload).await {
        Ok(output) => (
            StatusCode::CREATED,
            Json(RagDocumentResponse {
                status: "success".to_string(),
                message: "URL berhasil diantrekan".to_string(),
                data: output,
            }),
        )
            .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    get,
    path = "/api/web/rag/documents",
    security(("bearer_auth" = [])),
    params(RagDocumentListQuery),
    responses(
        (status = 200, description = "Daftar dokumen", body = PaginatedDocumentOutput),
    ),
    tag = "RAG Documents",
)]
pub async fn list_documents(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<RagDocumentListQuery>,
) -> Response {
    let page = query.page();
    let page_size = query.page_size();
    match RagDocumentService::list(
        &state,
        &user,
        query.collection_id,
        query.search.as_deref(),
        query.status.as_deref(),
        page,
        page_size,
    )
    .await
    {
        Ok((items, pagination)) => Json(PaginatedDocumentOutput {
            status: "success".to_string(),
            data: items,
            pagination,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    get,
    path = "/api/web/rag/documents/{id}",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "ID dokumen")),
    responses(
        (status = 200, description = "Detail dokumen", body = RagDocumentResponse),
        (status = 404, description = "Tidak ditemukan"),
    ),
    tag = "RAG Documents",
)]
pub async fn get_document(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Response {
    match RagDocumentService::get_detail(&state, &user, id).await {
        Ok(output) => Json(RagDocumentResponse {
            status: "success".to_string(),
            message: "OK".to_string(),
            data: output,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    delete,
    path = "/api/web/rag/documents/{id}",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "ID dokumen")),
    responses(
        (status = 200, description = "Dokumen dihapus", body = ResponseOutput),
        (status = 404, description = "Tidak ditemukan"),
    ),
    tag = "RAG Documents",
)]
pub async fn delete_document(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Response {
    match RagDocumentService::delete(&state, &user, id).await {
        Ok(()) => Json(ResponseOutput::success("Dokumen berhasil dihapus")).into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    post,
    path = "/api/web/rag/documents/{id}/reindex",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "ID dokumen")),
    responses(
        (status = 200, description = "Dokumen diantrekan ulang", body = RagDocumentResponse),
        (status = 404, description = "Tidak ditemukan"),
    ),
    tag = "RAG Documents",
)]
pub async fn reindex_document(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Response {
    match RagDocumentService::reindex(&state, &user, id).await {
        Ok(output) => Json(RagDocumentResponse {
            status: "success".to_string(),
            message: "Dokumen diantrekan untuk re-index".to_string(),
            data: output,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

// =====================================================================
// PROVIDERS
// =====================================================================

#[utoipa::path(
    get,
    path = "/api/web/rag/providers",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Daftar provider config", body = RagProviderListOutput),
    ),
    tag = "RAG Providers",
)]
pub async fn list_providers(State(state): State<AppState>, user: AuthUser) -> Response {
    match RagProviderService::list(&state, &user).await {
        Ok(data) => Json(RagProviderListOutput {
            status: "success".to_string(),
            data,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    post,
    path = "/api/web/rag/providers",
    security(("bearer_auth" = [])),
    request_body = RagProviderConfigDto,
    responses(
        (status = 201, description = "Provider config dibuat", body = RagProviderResponse),
        (status = 400, description = "Validasi gagal"),
        (status = 409, description = "Duplikat"),
    ),
    tag = "RAG Providers",
)]
pub async fn create_provider(
    State(state): State<AppState>,
    user: AuthUser,
    Json(payload): Json<RagProviderConfigDto>,
) -> Response {
    match RagProviderService::create(&state, &user, &payload).await {
        Ok(output) => (
            StatusCode::CREATED,
            Json(RagProviderResponse {
                status: "success".to_string(),
                message: "Provider config berhasil dibuat".to_string(),
                data: output,
            }),
        )
            .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    put,
    path = "/api/web/rag/providers/{id}",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "ID provider config")),
    request_body = RagProviderConfigDto,
    responses(
        (status = 200, description = "Provider config diperbarui", body = RagProviderResponse),
        (status = 400, description = "Validasi gagal"),
        (status = 404, description = "Tidak ditemukan"),
        (status = 409, description = "Duplikat"),
    ),
    tag = "RAG Providers",
)]
pub async fn update_provider(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(payload): Json<RagProviderConfigDto>,
) -> Response {
    match RagProviderService::update(&state, &user, id, &payload).await {
        Ok(output) => Json(RagProviderResponse {
            status: "success".to_string(),
            message: "Provider config berhasil diperbarui".to_string(),
            data: output,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    delete,
    path = "/api/web/rag/providers/{id}",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "ID provider config")),
    responses(
        (status = 200, description = "Provider config dihapus", body = ResponseOutput),
        (status = 404, description = "Tidak ditemukan"),
    ),
    tag = "RAG Providers",
)]
pub async fn delete_provider(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Response {
    match RagProviderService::delete(&state, &user, id).await {
        Ok(()) => Json(ResponseOutput::success("Provider config berhasil dihapus")).into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    get,
    path = "/api/web/rag/providers/health",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Status kesehatan seluruh provider config tenant", body = RagProviderHealthListOutput),
        (status = 401, description = "Unauthorized"),
    ),
    tag = "RAG Providers",
)]
pub async fn providers_health(State(state): State<AppState>, user: AuthUser) -> Response {
    match RagProviderService::health(&state, &user).await {
        Ok(data) => Json(RagProviderHealthListOutput {
            status: "success".to_string(),
            data,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    post,
    path = "/api/web/rag/providers/test",
    security(("bearer_auth" = [])),
    request_body = RagProviderTestDto,
    responses(
        (status = 200, description = "Hasil uji koneksi provider", body = RagProviderHealthOutput),
        (status = 400, description = "Validasi gagal"),
        (status = 401, description = "Unauthorized"),
        (status = 404, description = "Provider config tidak ditemukan"),
    ),
    tag = "RAG Providers",
)]
pub async fn test_provider(
    State(state): State<AppState>,
    user: AuthUser,
    Json(payload): Json<RagProviderTestDto>,
) -> Response {
    match RagProviderService::test(&state, &user, payload.provider_config_id).await {
        Ok(output) => Json(output).into_response(),
        Err(err) => err_response(err),
    }
}

// =====================================================================
// EMBEDDING SPACES
// =====================================================================

#[utoipa::path(
    get,
    path = "/api/web/rag/embedding-spaces",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Daftar embedding space", body = RagEmbeddingSpaceListOutput),
    ),
    tag = "RAG Embedding Spaces",
)]
pub async fn list_embedding_spaces(State(state): State<AppState>, user: AuthUser) -> Response {
    match RagEmbeddingSpaceService::list(&state, &user).await {
        Ok(data) => Json(RagEmbeddingSpaceListOutput {
            status: "success".to_string(),
            data,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    post,
    path = "/api/web/rag/embedding-spaces",
    security(("bearer_auth" = [])),
    request_body = RagEmbeddingSpaceDto,
    responses(
        (status = 201, description = "Embedding space dibuat", body = RagEmbeddingSpaceResponse),
        (status = 400, description = "Validasi gagal"),
        (status = 409, description = "Duplikat"),
    ),
    tag = "RAG Embedding Spaces",
)]
pub async fn create_embedding_space(
    State(state): State<AppState>,
    user: AuthUser,
    Json(payload): Json<RagEmbeddingSpaceDto>,
) -> Response {
    match RagEmbeddingSpaceService::create(&state, &user, &payload).await {
        Ok(output) => (
            StatusCode::CREATED,
            Json(RagEmbeddingSpaceResponse {
                status: "success".to_string(),
                data: output,
            }),
        )
            .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    delete,
    path = "/api/web/rag/embedding-spaces/{id}",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "ID embedding space")),
    responses(
        (status = 200, description = "Embedding space dihapus", body = ResponseOutput),
        (status = 400, description = "Masih dipakai collection"),
        (status = 404, description = "Tidak ditemukan"),
    ),
    tag = "RAG Embedding Spaces",
)]
pub async fn delete_embedding_space(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Response {
    match RagEmbeddingSpaceService::delete(&state, &user, id).await {
        Ok(()) => Json(ResponseOutput::success("Embedding space berhasil dihapus")).into_response(),
        Err(err) => err_response(err),
    }
}

// =====================================================================
// USAGE
// =====================================================================

#[utoipa::path(
    get,
    path = "/api/web/rag/usage",
    security(("bearer_auth" = [])),
    params(RagUsageQuery),
    responses(
        (status = 200, description = "Riwayat usage", body = PaginatedUsageOutput),
    ),
    tag = "RAG Usage",
)]
pub async fn list_usage(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<RagUsageQuery>,
) -> Response {
    let page = query.page();
    let page_size = query.page_size();
    match RagUsageService::list(
        &state,
        &user,
        query.operation.as_deref(),
        query.collection_id,
        page,
        page_size,
    )
    .await
    {
        Ok((items, pagination)) => Json(PaginatedUsageOutput {
            status: "success".to_string(),
            data: items,
            pagination,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    get,
    path = "/api/web/rag/usage/summary",
    security(("bearer_auth" = [])),
    params(RagUsageSummaryQuery),
    responses(
        (status = 200, description = "Ringkasan usage", body = RagUsageSummaryResponse),
    ),
    tag = "RAG Usage",
)]
pub async fn usage_summary(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<RagUsageSummaryQuery>,
) -> Response {
    match RagUsageService::summary(&state, &user, query.days).await {
        Ok(data) => Json(RagUsageSummaryResponse {
            status: "success".to_string(),
            data,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

// =====================================================================
// CHAT & CONVERSATIONS
// =====================================================================

#[utoipa::path(
    post,
    path = "/api/web/rag/chat",
    security(("bearer_auth" = [])),
    request_body = RagChatDto,
    responses(
        (status = 200, description = "Jawaban RAG beserta sitasi", body = RagChatOutput),
        (status = 400, description = "Validasi gagal"),
        (status = 401, description = "Unauthorized"),
        (status = 404, description = "Conversation/collection tidak ditemukan"),
        (status = 502, description = "Provider LLM gagal"),
    ),
    tag = "RAG Chat",
)]
pub async fn chat(
    State(state): State<AppState>,
    user: AuthUser,
    Json(payload): Json<RagChatDto>,
) -> Response {
    match RagChatService::chat(&state, &user, &payload).await {
        Ok(output) => Json(output).into_response(),
        Err(err) => err_response(err),
    }
}

/// `POST /api/web/rag/chat/stream` — Server-Sent Events.
///
/// Event: `citations` (metadata + daftar sitasi), `delta` (potongan teks),
/// `done` (output final + usage tersimpan), `error` (kegagalan stream).
#[utoipa::path(
    post,
    path = "/api/web/rag/chat/stream",
    security(("bearer_auth" = [])),
    request_body = RagChatDto,
    responses(
        (status = 200, description = "Stream SSE jawaban RAG (text/event-stream)", body = String, content_type = "text/event-stream"),
        (status = 400, description = "Validasi gagal"),
        (status = 401, description = "Unauthorized"),
        (status = 404, description = "Conversation/collection tidak ditemukan"),
        (status = 502, description = "Provider LLM gagal"),
    ),
    tag = "RAG Chat",
)]
pub async fn chat_stream(
    State(state): State<AppState>,
    user: AuthUser,
    Json(payload): Json<RagChatDto>,
) -> Response {
    let (start_events, events) = match RagChatService::stream(&state, &user, &payload).await {
        Ok(parts) => parts,
        Err(err) => return err_response(err),
    };
    // Header anti-buffer untuk reverse proxy (SSE).
    use futures::stream::StreamExt as _;
    let start_stream = futures::stream::iter(start_events);
    let combined = start_stream.chain(events).filter_map(|event| async move {
        event_to_sse(&event).map(Ok::<Event, std::convert::Infallible>)
    });
    let mut response = Sse::new(combined)
        .keep_alive(KeepAlive::default())
        .into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
    headers.insert("x-accel-buffering", "no".parse().unwrap());
    response
}

#[utoipa::path(
    get,
    path = "/api/web/rag/conversations",
    security(("bearer_auth" = [])),
    params(RagConversationListQuery),
    responses(
        (status = 200, description = "Daftar percakapan tenant", body = PaginatedConversationOutput),
        (status = 401, description = "Unauthorized"),
    ),
    tag = "RAG Chat",
)]
pub async fn list_conversations(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<RagConversationListQuery>,
) -> Response {
    match RagConversationService::list(&state, &user, query.page(), query.page_size()).await {
        Ok((items, pagination)) => Json(PaginatedConversationOutput {
            status: "success".to_string(),
            data: items,
            pagination,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    get,
    path = "/api/web/rag/conversations/{id}",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "ID percakapan")),
    responses(
        (status = 200, description = "Detail percakapan", body = RagConversationResponse),
        (status = 404, description = "Tidak ditemukan"),
    ),
    tag = "RAG Chat",
)]
pub async fn get_conversation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Response {
    match RagConversationService::get(&state, &user, id).await {
        Ok(data) => Json(RagConversationResponse {
            status: "success".to_string(),
            data,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    get,
    path = "/api/web/rag/conversations/{id}/messages",
    security(("bearer_auth" = [])),
    params(
        ("id" = Uuid, Path, description = "ID percakapan"),
        RagConversationListQuery,
    ),
    responses(
        (status = 200, description = "Pesan dalam percakapan", body = RagConversationMessagesOutput),
        (status = 404, description = "Tidak ditemukan"),
    ),
    tag = "RAG Chat",
)]
pub async fn list_conversation_messages(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Query(query): Query<RagConversationListQuery>,
) -> Response {
    match RagConversationService::messages(&state, &user, id, query.page(), query.page_size()).await
    {
        Ok((items, pagination)) => Json(RagConversationMessagesOutput {
            status: "success".to_string(),
            data: items,
            pagination,
        })
        .into_response(),
        Err(err) => err_response(err),
    }
}

#[utoipa::path(
    delete,
    path = "/api/web/rag/conversations/{id}",
    security(("bearer_auth" = [])),
    params(("id" = Uuid, Path, description = "ID percakapan")),
    responses(
        (status = 200, description = "Percakapan dihapus", body = ResponseOutput),
        (status = 404, description = "Tidak ditemukan"),
    ),
    tag = "RAG Chat",
)]
pub async fn delete_conversation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Response {
    match RagConversationService::delete(&state, &user, id).await {
        Ok(()) => Json(ResponseOutput::success("Percakapan dihapus")).into_response(),
        Err(err) => err_response(err),
    }
}
// =====================================================================
// SEARCH
// =====================================================================

#[utoipa::path(
    post,
    path = "/api/web/rag/search",
    security(("bearer_auth" = [])),
    request_body = RagSearchDto,
    responses(
        (status = 200, description = "Hasil pencarian (semantic/keyword/hybrid)", body = RagSearchOutput),
        (status = 400, description = "Validasi gagal"),
        (status = 401, description = "Unauthorized"),
        (status = 404, description = "Collection tidak ditemukan"),
        (status = 502, description = "Provider embedding gagal"),
    ),
    tag = "RAG Search",
)]
pub async fn search(
    State(state): State<AppState>,
    user: AuthUser,
    Json(payload): Json<RagSearchDto>,
) -> Response {
    match RagSearchService::search(&state, user.tenant_id(), &payload).await {
        Ok(output) => Json(output).into_response(),
        Err(err) => err_response(err),
    }
}

/// Alias `POST /api/web/rag/search/hybrid` (GUIDE §17). Pipeline sama:
/// semantic (pgvector) + keyword (FTS) digabung dengan RRF.
#[utoipa::path(
    post,
    path = "/api/web/rag/search/hybrid",
    security(("bearer_auth" = [])),
    request_body = RagSearchDto,
    responses(
        (status = 200, description = "Hasil hybrid search (semantic + keyword, RRF)", body = RagSearchOutput),
        (status = 400, description = "Validasi gagal"),
        (status = 401, description = "Unauthorized"),
        (status = 404, description = "Collection tidak ditemukan"),
        (status = 502, description = "Provider embedding gagal"),
    ),
    tag = "RAG Search",
)]
pub async fn search_hybrid(
    State(state): State<AppState>,
    user: AuthUser,
    Json(payload): Json<RagSearchDto>,
) -> Response {
    match RagSearchService::search(&state, user.tenant_id(), &payload).await {
        Ok(output) => Json(output).into_response(),
        Err(err) => err_response(err),
    }
}

#[allow(dead_code)]
fn _pagination_meta(page: usize, page_size: usize, total: usize) -> PaginationMeta {
    PaginationMeta::new(page, page_size, total)
}
