use sha2::{Digest, Sha256};
use uuid::Uuid;
use validator::Validate;

use crate::auth::AuthUser;
use crate::dtos::dto_app_state::AppState;
use crate::dtos::dto_common::{validation_message, PaginationMeta};
use crate::dtos::dto_rag::{IngestRagUrlDto, RagDocumentOutput, UploadRagDocumentDto};
use crate::helpers::upload::{process_upload_with, UploadError, UploadPolicy};
use crate::repositories::rag_collection_repository::RagCollectionRepository;
use crate::repositories::rag_document_repository::{NewDocument, RagDocumentRepository};
use crate::repositories::rag_job_repository::RagJobRepository;
use crate::services::common::try_audit;
use crate::services::error::ServiceError;
use crate::services::rag_collection_service::STATUS_ACTIVE;

/// Batas jumlah job gagal sebelum disentuh ulang (tidak ada retry otomatis
/// tanpa batas).
pub const DEFAULT_JOB_MAX_ATTEMPTS: i32 = 3;

/// Ekstensi yang diterima:
/// wajib konsisten dengan extraction di Phase 5.
pub const ALLOWED_EXTENSIONS: [&str; 7] = ["pdf", "docx", "txt", "md", "markdown", "html", "htm"];
pub const ALLOWED_CSV_JSON_EXTENSIONS: [&str; 2] = ["csv", "json"];

pub struct RagDocumentService;

#[derive(Debug)]
pub struct ValidatedUpload {
    pub filename: String,
    pub extension: String,
    pub bytelen: usize,
}

/// Validasi nama file unggahan: ekstensi allowlist, tidak ada path traversal.
pub fn validate_filename(filename: &str) -> Result<ValidatedUpload, ServiceError> {
    let cleaned = filename.trim().replace('\\', "/");
    let base = cleaned.rsplit('/').next().unwrap_or("").trim();
    if base.is_empty() || base.len() > 255 {
        return Err(ServiceError::Validation(
            "Nama file tidak valid atau terlalu panjang".to_string(),
        ));
    }
    if base.contains("..") || base.chars().any(|ch| ch == '\0') {
        return Err(ServiceError::Validation(
            "Nama file tidak valid".to_string(),
        ));
    }

    let extension = base
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .filter(|ext| !ext.is_empty())
        .ok_or_else(|| {
            ServiceError::Validation("File harus memiliki ekstensi yang didukung".to_string())
        })?;

    if !ALLOWED_EXTENSIONS.contains(&extension.as_str())
        && !ALLOWED_CSV_JSON_EXTENSIONS.contains(&extension.as_str())
    {
        return Err(ServiceError::Validation(format!(
            "Tipe file tidak didukung: .{extension}. Didukung: pdf, docx, txt, md, html, csv, json"
        )));
    }

    Ok(ValidatedUpload {
        filename: base.to_string(),
        extension,
        bytelen: base.len(),
    })
}

/// Validasi MIME (bila tersedia) terhadap ekstensi.
pub fn validate_mime(extension: &str, content_type: Option<&str>) -> Result<(), ServiceError> {
    let Some(content_type) = content_type else {
        return Ok(());
    };
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if mime.is_empty() || mime == "application/octet-stream" {
        return Ok(());
    }
    let allowed: &[&str] = match extension {
        "pdf" => &["application/pdf"],
        "docx" => &[
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "application/zip",
        ],
        "txt" | "md" | "markdown" | "csv" => {
            &["text/plain", "text/markdown", "text/csv", "application/csv"]
        }
        "html" | "htm" => &["text/html"],
        "json" => &["application/json", "text/json", "text/plain"],
        _ => return Ok(()),
    };
    if allowed.contains(&mime.as_str()) {
        Ok(())
    } else {
        Err(ServiceError::Validation(format!(
            "MIME type {mime} tidak sesuai dengan ekstensi .{extension}"
        )))
    }
}

/// Validasi magic bytes untuk tipe biner. Mengembalikan error bila isi file
/// tidak cocok dengan ekstensinya.
pub fn validate_magic_bytes(extension: &str, bytes: &[u8]) -> Result<(), ServiceError> {
    match extension {
        "pdf" => {
            if !bytes.starts_with(b"%PDF-") {
                return Err(ServiceError::Validation(
                    "Isi file bukan PDF yang valid".to_string(),
                ));
            }
        }
        "docx" if !bytes.starts_with(b"PK\x03\x04") && !bytes.starts_with(b"PK\x05\x06") => {
            return Err(ServiceError::Validation(
                "Isi file bukan DOCX yang valid".to_string(),
            ));
        }
        _ => {}
    }
    Ok(())
}

pub fn checksum_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

/// Petakan error helper upload ke ServiceError. Status dari helper
/// dipertahankan (400/413/415/500), pesan internal tidak pernah dibocorkan.
fn upload_error_to_service(err: UploadError) -> ServiceError {
    match err.status() {
        400 | 413 | 415 | 422 => ServiceError::Validation(err.to_string()),
        _ => ServiceError::internal(err.to_string()),
    }
}

impl RagDocumentService {
    /// Simpan dokumen unggahan dan antrekan job indexing.
    ///
    /// Pipeline: validasi → simpan file → buat record dokumen → buat job
    /// (status `pending`). Ekstraksi/embedding dikerjakan worker Phase 5.
    #[allow(clippy::too_many_arguments)]
    pub async fn upload(
        state: &AppState,
        user: &AuthUser,
        filename: &str,
        content_type: Option<&str>,
        bytes: &[u8],
        collection_id: Uuid,
        title: Option<&str>,
    ) -> Result<RagDocumentOutput, ServiceError> {
        let owner_id = user.tenant_id();

        let uploaded = validate_filename(filename)?;
        validate_mime(&uploaded.extension, content_type)?;
        validate_magic_bytes(&uploaded.extension, bytes)?;

        let dto = UploadRagDocumentDto {
            collection_id: Some(collection_id),
            title: None,
        };
        dto.validate()
            .map_err(|err| ServiceError::Validation(validation_message(&err)))?;

        let collection = Self::require_collection(state, owner_id, collection_id).await?;

        let doc_title = title
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| uploaded.filename.clone());
        if doc_title.len() > 300 {
            return Err(ServiceError::Validation(
                "Judul dokumen maksimal 300 karakter".to_string(),
            ));
        }

        let checksum = checksum_sha256(bytes);

        // Semua upload dokumen melewati helper terpusat `helpers::upload`
        // (validasi ekstensi/MIME/magic bytes/ukuran + penulisan file aman).
        let policy = UploadPolicy::document(state.config.upload_max_bytes);
        let stored_name = process_upload_with(
            bytes::Bytes::copy_from_slice(bytes),
            filename.to_string(),
            content_type.unwrap_or("").to_string(),
            &policy,
        )
        .await
        .map_err(upload_error_to_service)?;

        let storage_path =
            crate::helpers::upload::resolve_document_path(&state.config.storage_dir, &stored_name)
                .map_err(upload_error_to_service)?
                .to_string_lossy()
                .to_string();

        let created =
            RagDocumentRepository::create_document(
                &state.db,
                NewDocument {
                    owner_id,
                    collection_id,
                    title: doc_title,
                    source_type: "file".to_string(),
                    source_url: None,
                    original_filename: Some(uploaded.filename.clone()),
                    storage_path: Some(storage_path.clone()),
                    mime_type: Some(content_type.map(|value| value.to_string()).unwrap_or_else(
                        || {
                            mime_guess::from_path(&storage_path)
                                .first()
                                .map(|m| m.to_string())
                                .unwrap_or_else(|| "application/octet-stream".to_string())
                        },
                    )),
                    file_size: Some(bytes.len() as i64),
                    checksum: Some(checksum),
                    metadata: serde_json::json!({
                        "extension": uploaded.extension,
                        "collection_embedding_space_id": collection.embedding_space_id,
                    }),
                },
            )
            .await;

        let created = match created {
            Ok(model) => model,
            Err(err) => {
                // Hapus file yatim bila insert gagal (mis. duplikat checksum).
                let _ = tokio::fs::remove_file(&storage_path).await;
                return Err(err);
            }
        };

        // Antrekan indexing job; bila gagal, bersihkan record + file agar
        // tidak ada dokumen tanpa job.
        if let Err(err) =
            RagJobRepository::enqueue(&state.db, owner_id, created.id, DEFAULT_JOB_MAX_ATTEMPTS)
                .await
        {
            let _ = RagDocumentRepository::delete_document(&state.db, owner_id, created.id).await;
            let _ = tokio::fs::remove_file(&storage_path).await;
            return Err(err);
        }

        try_audit(
            state,
            owner_id,
            Some(user.id),
            "document.upload",
            "document",
            Some(created.id),
            serde_json::json!({
                "collection_id": collection_id,
                "filename": uploaded.filename,
                "file_size": bytes.len(),
            }),
        )
        .await;

        Ok(RagDocumentOutput::from(&created))
    }

    /// Validasi URL sebelum ingestion (SSRF). Detail resolusi DNS & fetch ada
    /// di Phase 5 (`rag::extraction`).
    pub fn validate_url_format(raw: &str) -> Result<url_parts::UrlParts, ServiceError> {
        url_parts::parse_and_validate(raw)
    }

    /// Antrekan ingestion URL. Fetch & ekstraksi dilakukan worker Phase 5.
    pub async fn ingest_url(
        state: &AppState,
        user: &AuthUser,
        payload: &IngestRagUrlDto,
    ) -> Result<RagDocumentOutput, ServiceError> {
        if payload.url.trim().is_empty() {
            return Err(ServiceError::Validation("url wajib diisi".to_string()));
        }
        if payload.url.chars().count() > 2000 {
            return Err(ServiceError::Validation(
                "URL maksimal 2000 karakter".to_string(),
            ));
        }
        if let Some(title) = payload.title.as_deref() {
            if title.trim().len() > 300 {
                return Err(ServiceError::Validation(
                    "Judul dokumen maksimal 300 karakter".to_string(),
                ));
            }
        }

        let owner_id = user.tenant_id();
        let _ = Self::require_collection(state, owner_id, payload.collection_id).await?;

        let parts = url_parts::parse_and_validate_with_allowlist(
            &payload.url,
            &state.config.url_ingestion_extra_hosts,
        )?;

        // Dedup by checksum URL (normalized) di collection yang sama.
        let checksum = checksum_sha256(parts.normalized.as_bytes());

        let title = payload
            .title
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.to_string())
            .unwrap_or_else(|| parts.host.clone());
        if title.len() > 300 {
            return Err(ServiceError::Validation(
                "Judul dokumen maksimal 300 karakter".to_string(),
            ));
        }

        let created = RagDocumentRepository::create_document(
            &state.db,
            NewDocument {
                owner_id,
                collection_id: payload.collection_id,
                title,
                source_type: "url".to_string(),
                source_url: Some(parts.normalized.clone()),
                original_filename: None,
                storage_path: None,
                mime_type: None,
                file_size: None,
                checksum: Some(checksum),
                metadata: serde_json::json!({ "host": parts.host }),
            },
        )
        .await?;

        if let Err(err) =
            RagJobRepository::enqueue(&state.db, owner_id, created.id, DEFAULT_JOB_MAX_ATTEMPTS)
                .await
        {
            let _ = RagDocumentRepository::delete_document(&state.db, owner_id, created.id).await;
            return Err(err);
        }

        try_audit(
            state,
            owner_id,
            Some(user.id),
            "document.ingest_url",
            "document",
            Some(created.id),
            serde_json::json!({ "collection_id": payload.collection_id, "url": parts.normalized }),
        )
        .await;

        Ok(RagDocumentOutput::from(&created))
    }

    async fn require_collection(
        state: &AppState,
        owner_id: Uuid,
        collection_id: Uuid,
    ) -> Result<entity::rag_collections::Model, ServiceError> {
        let collection = RagCollectionRepository::get_by_id(&state.db, owner_id, collection_id)
            .await?
            .ok_or_else(|| ServiceError::NotFound("Collection tidak ditemukan".to_string()))?;
        if collection.status != STATUS_ACTIVE {
            return Err(ServiceError::Validation(
                "Collection tidak aktif".to_string(),
            ));
        }
        Ok(collection)
    }

    pub async fn list(
        state: &AppState,
        user: &AuthUser,
        collection_id: Option<Uuid>,
        search: Option<&str>,
        status: Option<&str>,
        page: usize,
        page_size: usize,
    ) -> Result<(Vec<RagDocumentOutput>, PaginationMeta), ServiceError> {
        let owner_id = user.tenant_id();
        let offset = ((page.max(1) - 1) * page_size) as u64;
        let (items, total) = RagDocumentRepository::get_all(
            &state.db,
            owner_id,
            collection_id,
            search,
            status,
            page_size as u64,
            offset,
        )
        .await?;

        let mut outputs = Vec::with_capacity(items.len());
        for item in items {
            let mut out = RagDocumentOutput::from(&item);
            out.chunk_count =
                crate::repositories::rag_chunk_repository::RagChunkRepository::count_by_document(
                    &state.db, owner_id, item.id,
                )
                .await?;
            outputs.push(out);
        }

        Ok((
            outputs,
            PaginationMeta::new(page, page_size, total as usize),
        ))
    }

    pub async fn get_detail(
        state: &AppState,
        user: &AuthUser,
        document_id: Uuid,
    ) -> Result<RagDocumentOutput, ServiceError> {
        let owner_id = user.tenant_id();
        let model = RagDocumentRepository::get_by_id(&state.db, owner_id, document_id)
            .await?
            .ok_or_else(|| ServiceError::NotFound("Dokumen tidak ditemukan".to_string()))?;

        let mut out = RagDocumentOutput::from(&model);
        out.chunk_count =
            crate::repositories::rag_chunk_repository::RagChunkRepository::count_by_document(
                &state.db, owner_id, model.id,
            )
            .await?;
        Ok(out)
    }

    pub async fn delete(
        state: &AppState,
        user: &AuthUser,
        document_id: Uuid,
    ) -> Result<(), ServiceError> {
        let owner_id = user.tenant_id();
        let document = RagDocumentRepository::get_by_id(&state.db, owner_id, document_id)
            .await?
            .ok_or_else(|| ServiceError::NotFound("Dokumen tidak ditemukan".to_string()))?;

        // Hapus job aktif lalu dokumen (chunks + vektor ikut cascade).
        RagJobRepository::cancel_for_document(&state.db, owner_id, document_id).await?;

        let affected =
            RagDocumentRepository::delete_document(&state.db, owner_id, document_id).await?;
        if affected == 0 {
            return Err(ServiceError::NotFound(
                "Dokumen tidak ditemukan".to_string(),
            ));
        }

        // Hapus file asli bila ada (best-effort; error tidak menggagalkan API).
        if let Some(path) = document.storage_path.as_deref() {
            let storage_path =
                crate::helpers::upload::resolve_document_path(&state.config.storage_dir, path).ok();
            if let Some(storage_path) = storage_path {
                if let Err(err) = tokio::fs::remove_file(&storage_path).await {
                    if err.kind() != std::io::ErrorKind::NotFound {
                        tracing::warn!(
                            "[document] gagal menghapus file {}: {err}",
                            storage_path.display()
                        );
                    }
                }
            }
        }

        try_audit(
            state,
            owner_id,
            Some(user.id),
            "document.delete",
            "document",
            Some(document_id),
            serde_json::json!({ "collection_id": document.collection_id }),
        )
        .await;

        Ok(())
    }

    /// Antrekan re-index: hapus vektor/chunk lama di worker, set status
    /// dokumen `pending`, dan buat job baru.
    pub async fn reindex(
        state: &AppState,
        user: &AuthUser,
        document_id: Uuid,
    ) -> Result<RagDocumentOutput, ServiceError> {
        let owner_id = user.tenant_id();
        let document = RagDocumentRepository::get_by_id(&state.db, owner_id, document_id)
            .await?
            .ok_or_else(|| ServiceError::NotFound("Dokumen tidak ditemukan".to_string()))?;

        let _ = Self::require_collection(state, owner_id, document.collection_id).await?;

        // Batalkan job aktif yang tertunda (job `processing` dibiarkan selesai
        // lalu job baru akan muncul setelah worker menyelesaikannya).
        RagJobRepository::cancel_for_document(&state.db, owner_id, document_id).await?;

        RagDocumentRepository::update_status(
            &state.db,
            owner_id,
            document_id,
            "pending",
            None,
            None,
        )
        .await?;

        let _job =
            RagJobRepository::enqueue(&state.db, owner_id, document_id, DEFAULT_JOB_MAX_ATTEMPTS)
                .await?;

        try_audit(
            state,
            owner_id,
            Some(user.id),
            "document.reindex",
            "document",
            Some(document_id),
            serde_json::json!({ "collection_id": document.collection_id }),
        )
        .await;

        let updated = RagDocumentRepository::get_by_id(&state.db, owner_id, document_id)
            .await?
            .ok_or_else(|| ServiceError::NotFound("Dokumen tidak ditemukan".to_string()))?;

        let mut out = RagDocumentOutput::from(&updated);
        out.chunk_count =
            crate::repositories::rag_chunk_repository::RagChunkRepository::count_by_document(
                &state.db, owner_id, updated.id,
            )
            .await?;
        Ok(out)
    }
}

/// Validasi URL (skema, kredensial, host terlarang, IP privat/loopback).
/// Detail resolusi DNS & fetch ada di modul `extraction` (dipanggil worker).
pub mod url_parts {
    use crate::services::error::ServiceError;
    use crate::services::extraction;

    #[derive(Debug, Clone)]
    pub struct UrlParts {
        pub normalized: String,
        pub host: String,
    }

    pub fn parse_and_validate(raw: &str) -> Result<UrlParts, ServiceError> {
        parse_and_validate_with_allowlist(raw, &[])
    }

    pub fn parse_and_validate_with_allowlist(
        raw: &str,
        extra_allowed_hosts: &[String],
    ) -> Result<UrlParts, ServiceError> {
        let parsed = extraction::parse_and_validate_url_with_allowlist(raw, extra_allowed_hosts)?;
        let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
        Ok(UrlParts {
            normalized: parsed.to_string(),
            host,
        })
    }

    pub fn is_public_ip(ip: std::net::IpAddr) -> bool {
        extraction::is_public_ip(ip)
    }
}
