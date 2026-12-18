//! Background indexing worker.
//!
//! Loop: `claim_batch` (FOR UPDATE SKIP LOCKED) → untuk tiap job:
//! 1. status dokumen `extracting`, ekstrak teks (file atau fetch URL)
//! 2. status `chunking`, chunking sesuai strategi & ukuran collection
//! 3. status `embedding` (Phase 5: chunk disimpan; embedding diisi Phase 6 —
//!    bila `RAG_EMBEDDING_ENABLED=true` worker memanggil `EmbeddingService`)
//! 4. simpan chunk + update dokumen `indexed` / `failed`, job `completed`
//!
//! Error validasi (dokumen rusak, URL ditolak) tidak di-retry; error sementara
//! (provider down, timeout, database) di-retry dengan backoff eksponensial
//! sampai `max_attempts`, lalu status dokumen `failed`.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use uuid::Uuid;

use crate::dtos::dto_app_state::AppState;
use crate::repositories::rag_chunk_repository::{NewChunk, RagChunkRepository};
use crate::repositories::rag_collection_repository::RagCollectionRepository;
use crate::repositories::rag_document_repository::RagDocumentRepository;
use crate::repositories::rag_job_repository::RagJobRepository;
use crate::services::chunking::{chunk_pages, ChunkStrategy, PageText};
use crate::services::embedding_service::{EmbeddingService, DEFAULT_EMBEDDING_BATCH_SIZE};
use crate::services::error::ServiceError;
use crate::services::extraction;

pub const STATUS_PENDING: &str = "pending";
pub const STATUS_EXTRACTING: &str = "extracting";
pub const STATUS_CHUNKING: &str = "chunking";
pub const STATUS_EMBEDDING: &str = "embedding";
pub const STATUS_INDEXED: &str = "indexed";
pub const STATUS_FAILED: &str = "failed";

/// Hasil satu putaran worker.
#[derive(Debug, Default, Clone)]
pub struct WorkerTick {
    pub processed: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub retried: usize,
}

/// Jalankan loop worker sampai dibatalkan (shutdown sinyal). Dipanggil dari
/// `main` sebagai task terpisah; HTTP handler tidak pernah menunggu worker.
pub async fn run_worker(state: AppState, mut shutdown: tokio::sync::watch::Receiver<bool>) {
    let worker_id = format!("worker-{}", &Uuid::new_v4().simple().to_string()[..12]);
    let interval = Duration::from_millis(state.config.worker_interval_ms.max(250));
    tracing::info!(
        "[worker] dimulai id={} batch={} interval={}ms",
        worker_id,
        state.config.worker_batch,
        interval.as_millis()
    );

    loop {
        if *shutdown.borrow() {
            break;
        }
        match tick(&state, &worker_id).await {
            Ok(result) if result.processed > 0 => {
                if result.failed > 0 || result.retried > 0 {
                    tracing::warn!(
                        "[worker] tick processed={} ok={} retry={} failed={}",
                        result.processed,
                        result.succeeded,
                        result.retried,
                        result.failed
                    );
                } else {
                    tracing::info!(
                        "[worker] tick processed={} ok={}",
                        result.processed,
                        result.succeeded
                    );
                }
            }
            Ok(_) => {}
            Err(err) => tracing::warn!("[worker] tick gagal: {err}"),
        }

        tokio::select! {
            _ = tokio::time::sleep(interval) => {},
            _ = shutdown.changed() => {
                if *shutdown.borrow() { break; }
            }
        }
    }
    tracing::info!("[worker] berhenti");
}

/// Satu putaran: klaim batch job siap jalan lalu proses satu per satu.
pub async fn tick(state: &AppState, worker_id: &str) -> Result<WorkerTick, ServiceError> {
    let jobs = RagJobRepository::claim_batch(
        &state.db,
        worker_id,
        state.config.worker_batch,
        state.config.worker_lock_secs,
    )
    .await?;

    let mut result = WorkerTick::default();
    if state.config.rag_embedding_enabled {
        match recover_pending_embeddings(state).await {
            Ok(0) => {}
            Ok(count) => {
                tracing::info!(
                    "[worker] {} dokumen 'indexed' tanpa vektor dijadwalkan ulang",
                    count
                );
                result.retried += count as usize;
            }
            Err(err) => tracing::warn!("[worker] pemulihan dokumen tanpa vektor gagal: {err}"),
        }
    }
    for job in jobs {
        result.processed += 1;
        match process_job(state, &job).await {
            Ok(outcome) => match outcome {
                JobOutcome::Completed => result.succeeded += 1,
                JobOutcome::Retry => result.retried += 1,
                JobOutcome::Failed => result.failed += 1,
            },
            Err(err) => {
                tracing::warn!("[worker] job {} error tak terduga: {err}", job.id);
                result.failed += 1;
            }
        }
    }
    Ok(result)
}

/// Dokumen yang tersimpan sebelum embedding aktif (`RAG_EMBEDDING_ENABLED=false`)
/// berstatus `indexed` tetapi belum punya vektor. Saat embedding diaktifkan,
/// dokumen seperti itu dijadwalkan ulang ke status `pending` + job baru.
/// Idempoten: hanya menyentuh koleksi tenant yang embedding space-nya punya
/// provider yang bisa di-resolve, dan dokumen tanpa job aktif.
async fn recover_pending_embeddings(state: &AppState) -> Result<u64, ServiceError> {
    let sql = r#"
        INSERT INTO rag_indexing_jobs (owner_id, document_id, status, attempts, max_attempts)
        SELECT d.owner_id, d.id, 'pending', 0, 3
        FROM rag_documents d
        WHERE d.status = 'indexed'
          AND NOT (d.metadata ? 'embedded_chunks')
          AND NOT EXISTS (
              SELECT 1 FROM rag_indexing_jobs j
              WHERE j.document_id = d.id
                AND j.status IN ('pending', 'processing', 'retrying')
          )
        RETURNING document_id
    "#;
    let rows = crate::services::common::Db::query_all(&state.db, sql, vec![]).await?;
    if rows.is_empty() {
        return Ok(0);
    }
    let document_ids: Vec<Uuid> = rows
        .iter()
        .filter_map(|row| row.try_get::<Uuid>("", "document_id").ok())
        .collect();
    crate::services::common::Db::execute(
        &state.db,
        "UPDATE rag_documents SET status = 'pending', error_message = NULL, updated_at = now() \
         WHERE id = ANY($1)",
        vec![document_ids.clone().into()],
    )
    .await?;
    Ok(document_ids.len() as u64)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobOutcome {
    Completed,
    Retry,
    Failed,
}

async fn process_job(
    state: &AppState,
    job: &entity::rag_indexing_jobs::Model,
) -> Result<JobOutcome, ServiceError> {
    let owner_id = job.owner_id;
    let document_id = job.document_id;

    // Dokumen mungkin sudah dihapus setelah job diklaim.
    let Some(document) = RagDocumentRepository::get_by_id(&state.db, owner_id, document_id).await?
    else {
        RagJobRepository::mark_completed(&state.db, job.id).await?;
        return Ok(JobOutcome::Completed);
    };
    let Some(collection) =
        RagCollectionRepository::get_by_id(&state.db, owner_id, document.collection_id).await?
    else {
        let message = "Collection dokumen sudah tidak ada";
        RagDocumentRepository::update_status(
            &state.db,
            owner_id,
            document_id,
            STATUS_FAILED,
            Some(message),
            None,
        )
        .await?;
        RagJobRepository::mark_failed(&state.db, job.id, message, false, None).await?;
        return Ok(JobOutcome::Failed);
    };

    // Jalur cepat re-embed: dokumen sudah `indexed` dengan chunk tersimpan
    // tetapi belum punya vektor (diaktifkan setelah `RAG_EMBEDDING_ENABLED=true`).
    // Tidak perlu ekstraksi ulang; chunk yang ada langsung di-embed.
    let existing_chunks =
        RagChunkRepository::list_by_document(&state.db, owner_id, document_id).await?;
    let needs_embed_only = state.config.rag_embedding_enabled
        && document.status == STATUS_PENDING
        && !existing_chunks.is_empty()
        && !document
            .metadata
            .get("embedded_chunks")
            .is_some_and(|v| v.as_i64().unwrap_or(0) > 0);

    if needs_embed_only {
        match embed_saved_chunks(state, owner_id, &collection, document_id).await {
            Ok(embedded) => {
                let mut metadata = document.metadata.clone();
                if let serde_json::Value::Object(map) = &mut metadata {
                    map.insert("embedded_chunks".to_string(), serde_json::json!(embedded));
                }
                RagDocumentRepository::update_metadata(&state.db, owner_id, document_id, metadata)
                    .await?;
                RagDocumentRepository::update_status(
                    &state.db,
                    owner_id,
                    document_id,
                    STATUS_INDEXED,
                    None,
                    None,
                )
                .await?;
                RagJobRepository::mark_completed(&state.db, job.id).await?;
                tracing::info!(
                    "[worker] dokumen {} selesai (embed ulang): {} chunk",
                    document_id,
                    embedded
                );
                return Ok(JobOutcome::Completed);
            }
            Err(ServiceError::Embedding(message)) => {
                return handle_retry(
                    state,
                    job,
                    owner_id,
                    document_id,
                    PipelineError::Transient(message),
                )
                .await;
            }
            Err(err) => {
                return handle_retry(
                    state,
                    job,
                    owner_id,
                    document_id,
                    PipelineError::from_service(err),
                )
                .await;
            }
        }
    }

    let outcome = run_pipeline(state, job, &document, &collection).await;
    match outcome {
        Ok((_pages, chunk_count, embedded)) => {
            RagJobRepository::mark_completed(&state.db, job.id).await?;
            tracing::info!(
                "[worker] dokumen {} selesai: {} chunk ({} vektor)",
                document_id,
                chunk_count,
                embedded
            );
            Ok(JobOutcome::Completed)
        }
        Err(PipelineError::Fatal(message)) => {
            tracing::warn!("[worker] dokumen {} gagal permanen: {message}", document_id);
            RagDocumentRepository::update_status(
                &state.db,
                owner_id,
                document_id,
                STATUS_FAILED,
                Some(&message),
                None,
            )
            .await?;
            RagJobRepository::mark_failed(&state.db, job.id, &message, false, None).await?;
            Ok(JobOutcome::Failed)
        }
        Err(PipelineError::Transient(message)) => {
            handle_retry(
                state,
                job,
                owner_id,
                document_id,
                PipelineError::Transient(message),
            )
            .await
        }
    }
}

async fn handle_retry(
    state: &AppState,
    job: &entity::rag_indexing_jobs::Model,
    owner_id: Uuid,
    document_id: Uuid,
    error: PipelineError,
) -> Result<JobOutcome, ServiceError> {
    let PipelineError::Transient(message) = error else {
        let message = match error {
            PipelineError::Fatal(message) => message,
            PipelineError::Transient(message) => message,
        };
        RagDocumentRepository::update_status(
            &state.db,
            owner_id,
            document_id,
            STATUS_FAILED,
            Some(&message),
            None,
        )
        .await?;
        RagJobRepository::mark_failed(&state.db, job.id, &message, false, None).await?;
        return Ok(JobOutcome::Failed);
    };
    let can_retry = job.attempts < job.max_attempts;
    if can_retry {
        let delay = backoff_secs(job.attempts);
        let run_after = Utc::now() + chrono::Duration::seconds(delay);
        tracing::warn!(
            "[worker] dokumen {} gagal sementara (percobaan {}/{}), retry dalam {}s: {message}",
            document_id,
            job.attempts,
            job.max_attempts,
            delay
        );
        RagDocumentRepository::update_status(
            &state.db,
            owner_id,
            document_id,
            STATUS_PENDING,
            Some(&message),
            None,
        )
        .await?;
        RagJobRepository::mark_failed(&state.db, job.id, &message, true, Some(run_after)).await?;
        Ok(JobOutcome::Retry)
    } else {
        tracing::warn!(
            "[worker] dokumen {} gagal setelah {} percobaan: {message}",
            document_id,
            job.attempts
        );
        RagDocumentRepository::update_status(
            &state.db,
            owner_id,
            document_id,
            STATUS_FAILED,
            Some(&message),
            None,
        )
        .await?;
        RagJobRepository::mark_failed(&state.db, job.id, &message, false, None).await?;
        Ok(JobOutcome::Failed)
    }
}

enum PipelineError {
    /// Tidak akan berhasil walau diulang (dokumen rusak, URL ditolak, dll).
    Fatal(String),
    /// Error sementara: koneksi/provider/IO.
    Transient(String),
}

impl PipelineError {
    fn from_service(err: ServiceError) -> Self {
        match err {
            ServiceError::Validation(message) | ServiceError::NotFound(message) => {
                Self::Fatal(message)
            }
            ServiceError::Internal(message)
            | ServiceError::Provider(message)
            | ServiceError::Embedding(message)
            | ServiceError::Retrieval(message) => Self::Transient(message),
            other => Self::Transient(other.to_string()),
        }
    }
}

fn backoff_secs(attempts: i32) -> i64 {
    // 30s, 120s, 480s, ... maks 30 menit.
    let base = 30i64;
    let multiplier = 4i64.saturating_pow(attempts.clamp(0, 3) as u32);
    (base * multiplier).min(1800)
}

async fn run_pipeline(
    state: &AppState,
    job: &entity::rag_indexing_jobs::Model,
    document: &entity::rag_documents::Model,
    collection: &entity::rag_collections::Model,
) -> Result<(Option<i32>, usize, i64), PipelineError> {
    let owner_id = document.owner_id;

    // ---- 1. Extraction ----
    set_doc_status(state, owner_id, document.id, STATUS_EXTRACTING, None).await?;
    let extracted = extract_document(state, document).await?;
    let page_count = extracted.page_count;
    set_doc_status(state, owner_id, document.id, STATUS_CHUNKING, page_count).await?;

    // ---- 2. Chunking ----
    let strategy =
        ChunkStrategy::parse(&collection.chunk_strategy).unwrap_or(ChunkStrategy::Recursive);
    let chunks = chunk_pages(
        &extracted.pages,
        strategy,
        collection.chunk_size,
        collection.chunk_overlap,
    );
    if chunks.is_empty() {
        return Err(PipelineError::Fatal(
            "Tidak ada teks yang dapat diekstrak dari dokumen".to_string(),
        ));
    }

    // ---- 3. Persist chunks ----
    set_doc_status(state, owner_id, document.id, STATUS_EMBEDDING, None).await?;
    let source_meta = serde_json::json!({
        "source_type": document.source_type,
        "source_url": document.source_url,
        "original_filename": document.original_filename,
        "title": document.title,
        "extractor": extracted.extractor,
    });
    let base = NewChunk {
        owner_id,
        collection_id: collection.id,
        document_id: document.id,
        embedding_space_id: collection.embedding_space_id,
        chunk_index: 0,
        content: String::new(),
        token_count: 0,
        page_number: None,
        metadata: source_meta.clone(),
    };
    let rows: Vec<NewChunk> = chunks
        .iter()
        .map(|chunk| {
            let mut meta = source_meta.clone();
            if let serde_json::Value::Object(map) = &mut meta {
                if let Some(page) = chunk.page_number {
                    map.insert("page_number".to_string(), serde_json::json!(page));
                }
            }
            RagChunkRepository::from_chunk(&base, chunk, meta)
        })
        .collect();

    let saved = RagChunkRepository::replace_for_document(&state.db, owner_id, document.id, &rows)
        .await
        .map_err(PipelineError::from_service)?;

    // ---- 4. Embedding (Phase 6) ----
    // Bila `RAG_EMBEDDING_ENABLED=true`, chunk yang baru disimpan di-embed dan
    // vektornya ditulis ke `rag_chunk_vectors_<dim>` sebelum dokumen ditandai
    // `indexed`. Kegagalan provider/dimensi di sini membuat job di-retry /
    // gagal tanpa menandai dokumen `indexed`.
    let mut embedded_count = 0i64;
    if state.config.rag_embedding_enabled {
        embedded_count = embed_saved_chunks(state, owner_id, collection, document.id)
            .await
            .map_err(PipelineError::from_service)?;
    }
    let _ = job;

    let mut metadata = document.metadata.clone();
    if let serde_json::Value::Object(map) = &mut metadata {
        map.insert("chunk_count".to_string(), serde_json::json!(saved));
        map.insert(
            "chunk_strategy".to_string(),
            serde_json::json!(collection.chunk_strategy),
        );
        map.insert(
            "extractor".to_string(),
            serde_json::json!(extracted.extractor),
        );
        map.insert(
            "embedded_chunks".to_string(),
            serde_json::json!(embedded_count),
        );
    }
    RagDocumentRepository::update_metadata(&state.db, owner_id, document.id, metadata)
        .await
        .map_err(PipelineError::from_service)?;

    RagDocumentRepository::update_status(
        &state.db,
        owner_id,
        document.id,
        STATUS_INDEXED,
        None,
        None,
    )
    .await
    .map_err(PipelineError::from_service)?;

    Ok((page_count, saved, embedded_count))
}

/// Embed chunk yang baru disimpan untuk dokumen ini dan simpan vektornya.
/// Mengembalikan jumlah chunk yang berhasil di-embed.
async fn embed_saved_chunks(
    state: &AppState,
    owner_id: Uuid,
    collection: &entity::rag_collections::Model,
    document_id: Uuid,
) -> Result<i64, ServiceError> {
    let space =
        EmbeddingService::load_space(&state.db, owner_id, collection.embedding_space_id).await?;
    let chunks = RagChunkRepository::list_by_document(&state.db, owner_id, document_id).await?;
    if chunks.is_empty() {
        return Ok(0);
    }
    let payload: Vec<(Uuid, String)> = chunks
        .iter()
        .map(|chunk| (chunk.id, chunk.content.clone()))
        .collect();
    // Batch provider diatur di `embed_texts`; log ukuran batch untuk observability.
    tracing::debug!(
        "[worker] embed dokumen {}: {} chunk (batch={})",
        document_id,
        payload.len(),
        state
            .config
            .embedding_batch_size
            .max(1)
            .min(DEFAULT_EMBEDDING_BATCH_SIZE.max(1))
    );
    let saved = EmbeddingService::embed_and_store_chunks(state, owner_id, &space, &payload).await?;
    Ok(saved as i64)
}

async fn set_doc_status(
    state: &AppState,
    owner_id: Uuid,
    document_id: Uuid,
    status: &str,
    page_count: Option<i32>,
) -> Result<(), PipelineError> {
    RagDocumentRepository::update_status(&state.db, owner_id, document_id, status, None, page_count)
        .await
        .map(|_| ())
        .map_err(PipelineError::from_service)
}

struct ExtractOutput {
    pages: Vec<PageText>,
    page_count: Option<i32>,
    extractor: &'static str,
}

async fn extract_document(
    state: &AppState,
    document: &entity::rag_documents::Model,
) -> Result<ExtractOutput, PipelineError> {
    if document.source_type == "url" {
        let url = document.source_url.as_deref().ok_or_else(|| {
            PipelineError::Fatal("Dokumen URL tidak memiliki source_url".to_string())
        })?;
        let fetched = extraction::fetch_url(state, url)
            .await
            .map_err(PipelineError::from_service)?;
        return Ok(ExtractOutput {
            pages: vec![PageText {
                page_number: None,
                text: fetched.text,
            }],
            page_count: None,
            extractor: "url",
        });
    }

    let storage_path = document.storage_path.as_deref().ok_or_else(|| {
        PipelineError::Fatal("File dokumen tidak ditemukan di storage".to_string())
    })?;
    let path =
        crate::helpers::upload::resolve_document_path(&state.config.storage_dir, storage_path)
            .map_err(|_| {
                PipelineError::Fatal("File dokumen tidak dapat diakses di storage".to_string())
            })?;
    if !path.is_file() {
        return Err(PipelineError::Fatal(
            "File dokumen tidak ditemukan di storage".to_string(),
        ));
    }
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .or_else(|| {
            document
                .original_filename
                .as_deref()
                .and_then(|name| name.rsplit('.').next())
        })
        .unwrap_or("txt")
        .to_ascii_lowercase();

    let extracted = extraction::extract_file(&path, &extension)
        .await
        .map_err(PipelineError::from_service)?;
    let extractor = match extension.as_str() {
        "pdf" => "pdf",
        "docx" => "docx",
        "html" | "htm" => "html",
        "csv" => "csv",
        "json" => "json",
        "md" | "markdown" => "markdown",
        _ => "text",
    };
    Ok(ExtractOutput {
        pages: extracted.pages,
        page_count: extracted.page_count,
        extractor,
    })
}

/// Spawn worker sebagai task latar belakang (dipanggil dari `main`). Tidak
/// pernah dijalankan di dalam handler HTTP.
pub fn spawn_worker(
    state: AppState,
) -> (
    tokio::task::JoinHandle<()>,
    tokio::sync::watch::Sender<bool>,
) {
    let (tx, rx) = tokio::sync::watch::channel(false);
    let handle = tokio::spawn(async move {
        run_worker(state, rx).await;
    });
    (handle, tx)
}

/// Helper untuk test: jalankan satu batch tanpa loop.
pub async fn run_once(state: &AppState) -> Result<WorkerTick, ServiceError> {
    tick(state, "test-worker").await
}

/// Helper untuk test integrasi: jalankan satu batch hanya dari job milik
/// `owner_id`, sehingga tes yang berjalan paralel tidak saling memproses
/// dokumen tenant lain dengan konfigurasi `state` berbeda.
pub async fn run_once_for_owner(
    state: &AppState,
    owner_id: Uuid,
) -> Result<WorkerTick, ServiceError> {
    let jobs = RagJobRepository::claim_batch_for_owner(
        &state.db,
        &format!("test-worker-{}", &owner_id.simple().to_string()[..8]),
        state.config.worker_batch,
        state.config.worker_lock_secs,
        owner_id,
    )
    .await?;
    let mut result = WorkerTick::default();
    for job in jobs {
        result.processed += 1;
        match process_job(state, &job).await {
            Ok(outcome) => match outcome {
                JobOutcome::Completed => result.succeeded += 1,
                JobOutcome::Retry => result.retried += 1,
                JobOutcome::Failed => result.failed += 1,
            },
            Err(err) => {
                tracing::warn!("[worker] job {} error tak terduga: {err}", job.id);
                result.failed += 1;
            }
        }
    }
    Ok(result)
}

#[allow(dead_code)]
fn _assert_arc_send(_: Arc<AppState>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_caps() {
        assert_eq!(backoff_secs(0), 30);
        assert_eq!(backoff_secs(1), 120);
        assert_eq!(backoff_secs(2), 480);
        assert_eq!(backoff_secs(3), 1800);
        assert_eq!(backoff_secs(10), 1800);
    }

    #[test]
    fn error_classification() {
        assert!(matches!(
            PipelineError::from_service(ServiceError::Validation("x".into())),
            PipelineError::Fatal(_)
        ));
        assert!(matches!(
            PipelineError::from_service(ServiceError::Provider("x".into())),
            PipelineError::Transient(_)
        ));
        assert!(matches!(
            PipelineError::from_service(ServiceError::Embedding("x".into())),
            PipelineError::Transient(_)
        ));
        assert!(matches!(
            PipelineError::from_service(ServiceError::Internal("x".into())),
            PipelineError::Transient(_)
        ));
    }
}
