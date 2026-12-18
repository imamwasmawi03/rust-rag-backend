//! Embedding service: menghasilkan vektor untuk teks/chunk melalui provider
//! yang dikonfigurasi tenant lalu menyimpannya ke tabel pgvector yang sesuai
//! dimensi embedding space.
//!
//! Aturan penting:
//! - Dimensi provider wajib sama dengan dimensi embedding space / tabel
//!   vektor. Model/dimensi yang tidak cocok tidak akan dipakai diam-diam.
//! - API key hanya didekripsi di memori di dalam scope pemanggilan.
//! - Embedding di-batch dengan ukuran dari konfigurasi.

use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::dtos::dto_app_state::AppState;
use crate::providers::embedding::build_embedding;
use crate::providers::error::ProviderError;
use crate::providers::llm::EmbeddingProvider;
use crate::repositories::rag_embedding_space_repository::RagEmbeddingSpaceRepository;
use crate::repositories::rag_provider_repository::{RagProviderRepository, KIND_EMBEDDING};
use crate::repositories::rag_vector_repository::RagVectorRepository;
use crate::services::dimensions::vector_table_for_dimension;
use crate::services::error::ServiceError;
use crate::services::rag_provider_service::RagProviderService;

/// Ukuran batch default untuk `embed_batch`.
pub const DEFAULT_EMBEDDING_BATCH_SIZE: usize = 32;

/// Embedding space yang sudah divalidasi untuk dipakai provider.
#[derive(Debug, Clone)]
pub struct EmbeddingContext {
    pub embedding_space_id: Uuid,
    pub provider: String,
    pub model: String,
    pub dimensions: i32,
    pub provider_config_id: Option<Uuid>,
}

pub struct EmbeddingService;

impl EmbeddingService {
    /// Validasi bahwa dimensi embedding space didukung allowlist tabel vektor.
    pub fn validate_dimensions(dimensions: i32) -> Result<(), ServiceError> {
        if vector_table_for_dimension(dimensions).is_none() {
            return Err(ServiceError::Validation(format!(
                "dimensi embedding {dimensions} tidak didukung (allowlist: 384/768/1024/1536)"
            )));
        }
        Ok(())
    }

    /// Periksa dimensi hasil provider cocok dengan dimensi embedding space.
    pub fn validate_vector_len(
        actual: usize,
        expected: usize,
        provider: &str,
        model: &str,
    ) -> Result<(), ServiceError> {
        if actual != expected {
            return Err(ServiceError::Embedding(format!(
                "model embedding {provider}/{model} menghasilkan {actual} dimensi, \
                 tetapi embedding space membutuhkan {expected} dimensi"
            )));
        }
        Ok(())
    }

    /// Muat embedding space milik tenant dan pastikan dimensinya valid.
    pub async fn load_space(
        db: &DatabaseConnection,
        owner_id: Uuid,
        embedding_space_id: Uuid,
    ) -> Result<EmbeddingContext, ServiceError> {
        let space = RagEmbeddingSpaceRepository::get_by_id(db, owner_id, embedding_space_id)
            .await?
            .ok_or_else(|| ServiceError::NotFound("Embedding space tidak ditemukan".to_string()))?;
        if !space.is_active {
            return Err(ServiceError::Validation(
                "Embedding space tidak aktif".to_string(),
            ));
        }
        Self::validate_dimensions(space.dimensions)?;
        Ok(EmbeddingContext {
            embedding_space_id: space.id,
            provider: space.provider,
            model: space.model,
            dimensions: space.dimensions,
            provider_config_id: space.provider_config_id,
        })
    }

    /// Bangun `EmbeddingProvider` sesuai embedding space + konfigurasi
    /// provider tenant. Bila `provider_config_id` diisi, config itu harus ada,
    /// berjenis embedding, dan model/dimensinya cocok.
    pub async fn build_provider(
        state: &AppState,
        owner_id: Uuid,
        space: &EmbeddingContext,
    ) -> Result<std::sync::Arc<dyn EmbeddingProvider>, ServiceError> {
        let db_config = match space.provider_config_id {
            Some(config_id) => {
                let config = RagProviderRepository::get_by_id(&state.db, owner_id, config_id)
                    .await?
                    .ok_or_else(|| {
                        ServiceError::Validation(
                            "provider_config_id embedding space tidak ditemukan".to_string(),
                        )
                    })?;
                if config.kind != KIND_EMBEDDING {
                    return Err(ServiceError::Validation(
                        "provider_config_id harus berjenis embedding".to_string(),
                    ));
                }
                if !config.model.eq_ignore_ascii_case(space.model.trim()) {
                    return Err(ServiceError::Validation(
                        "model embedding space tidak cocok dengan model provider config"
                            .to_string(),
                    ));
                }
                if let Some(dim) = config.dimensions {
                    if dim != space.dimensions {
                        return Err(ServiceError::Validation(format!(
                            "dimensi embedding space ({}) tidak cocok dengan dimensi provider config ({dim})",
                            space.dimensions
                        )));
                    }
                }
                if !config.provider.eq_ignore_ascii_case(&space.provider) {
                    return Err(ServiceError::Validation(
                        "provider embedding space tidak cocok dengan provider config".to_string(),
                    ));
                }
                Some(config)
            }
            None => {
                // Space belum terhubung ke config: pakai config identik lebih
                // dulu (aman karena vektor yang dihasilkan sama), baru default
                // tenant.
                let matched = RagProviderRepository::find_embedding_match(
                    &state.db,
                    owner_id,
                    &space.provider,
                    &space.model,
                    space.dimensions,
                )
                .await?;
                match matched {
                    Some(config) => Some(config),
                    None => RagProviderRepository::get_default(&state.db, owner_id, KIND_EMBEDDING)
                        .await?
                        .filter(|cfg| {
                            cfg.provider.eq_ignore_ascii_case(&space.provider)
                                && cfg.model.eq_ignore_ascii_case(&space.model)
                                && cfg.dimensions.unwrap_or(space.dimensions) == space.dimensions
                        }),
                }
            }
        };

        let Some(db_config) = db_config else {
            return Err(ServiceError::Validation(format!(
                "provider embedding belum dikonfigurasi untuk tenant ini; buat provider config \
                 embedding {}/{} dengan dimensi {} lalu hubungkan ke embedding space",
                space.provider, space.model, space.dimensions
            )));
        };

        let resolved =
            RagProviderService::effective_config(Some(db_config), KIND_EMBEDDING, &state.config)
                .map_err(|err| ServiceError::Embedding(err.to_string()))?;
        if !resolved.model.eq_ignore_ascii_case(&space.model)
            || !resolved.provider.eq_ignore_ascii_case(&space.provider)
        {
            return Err(ServiceError::Embedding(format!(
                "provider/model embedding space ({}/{}) tidak sama dengan konfigurasi provider yang tersedia ({}/{}); \
                 buat provider config embedding {}/{} dengan dimensi {} lalu hubungkan ke embedding space",
                space.provider, space.model, resolved.provider, resolved.model,
                space.provider, space.model, space.dimensions
            )));
        }
        if let Some(dim) = resolved.dimensions {
            if dim != space.dimensions {
                return Err(ServiceError::Embedding(format!(
                    "dimensi provider ({dim}) tidak cocok dengan embedding space ({})",
                    space.dimensions
                )));
            }
        }

        build_embedding(&resolved, space.dimensions as usize, state.http.clone())
            .map_err(|err| map_provider_error(err, space.provider.as_str(), space.model.as_str()))
    }

    /// Embed satu teks memakai konteks space (untuk query pencarian).
    pub async fn embed_query(
        state: &AppState,
        owner_id: Uuid,
        space: &EmbeddingContext,
        text: &str,
    ) -> Result<Vec<f32>, ServiceError> {
        if text.trim().is_empty() {
            return Err(ServiceError::Validation(
                "Teks untuk embedding tidak boleh kosong".to_string(),
            ));
        }
        let provider = Self::build_provider(state, owner_id, space).await?;
        let vector = provider.embed_text(text).await.map_err(|err| {
            map_provider_error(err, space.provider.as_str(), space.model.as_str())
        })?;
        Self::validate_vector_len(
            vector.len(),
            space.dimensions as usize,
            &space.provider,
            &space.model,
        )?;
        Ok(vector)
    }

    /// Embed banyak chunk dengan batch. Mengembalikan vektor dengan urutan
    /// sama dengan `texts`.
    pub async fn embed_texts(
        state: &AppState,
        owner_id: Uuid,
        space: &EmbeddingContext,
        texts: &[String],
    ) -> Result<Vec<Vec<f32>>, ServiceError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        for text in texts {
            if text.trim().is_empty() {
                return Err(ServiceError::Validation(
                    "Ada chunk dengan teks kosong yang tidak dapat di-embed".to_string(),
                ));
            }
        }
        let provider = Self::build_provider(state, owner_id, space).await?;
        let batch_size = state.config.embedding_batch_size.max(1);
        let mut vectors: Vec<Vec<f32>> = Vec::with_capacity(texts.len());
        for batch in texts.chunks(batch_size) {
            let mut batch_vectors = provider.embed_batch(batch).await.map_err(|err| {
                map_provider_error(err, space.provider.as_str(), space.model.as_str())
            })?;
            if batch_vectors.len() != batch.len() {
                return Err(ServiceError::Embedding(format!(
                    "provider mengembalikan {} vektor untuk {} teks",
                    batch_vectors.len(),
                    batch.len()
                )));
            }
            for vector in batch_vectors.drain(..) {
                Self::validate_vector_len(
                    vector.len(),
                    space.dimensions as usize,
                    &space.provider,
                    &space.model,
                )?;
                vectors.push(vector);
            }
        }
        Ok(vectors)
    }

    /// Embed chunk dokumen lalu simpan vektornya secara transaksional ke
    /// tabel `rag_chunk_vectors_<dim>`. Mengembalikan jumlah vektor tersimpan.
    pub async fn embed_and_store_chunks(
        state: &AppState,
        owner_id: Uuid,
        space: &EmbeddingContext,
        chunks: &[(Uuid, String)],
    ) -> Result<usize, ServiceError> {
        if chunks.is_empty() {
            return Ok(0);
        }
        let texts: Vec<String> = chunks.iter().map(|(_, content)| content.clone()).collect();
        let vectors = Self::embed_texts(state, owner_id, space, &texts).await?;
        let rows: Vec<(Uuid, Vec<f32>)> = chunks
            .iter()
            .zip(vectors)
            .map(|((chunk_id, _), vector)| (*chunk_id, vector))
            .collect();
        RagVectorRepository::replace_for_chunks(&state.db, space.dimensions, &rows).await
    }
}

/// Petakan error provider ke `ServiceError::Embedding` (transient) atau
/// `Validation` (konfigurasi/dimensi tidak cocok → fatal).
pub fn map_provider_error(err: ProviderError, provider: &str, model: &str) -> ServiceError {
    match err {
        // Model/dimensi yang tidak cocok tidak akan berubah dengan retry →
        // perlakukan sebagai error validasi (job gagal permanen).
        ProviderError::ModelMismatch(message) => {
            ServiceError::Validation(format!("{provider}/{model}: {message}"))
        }
        ProviderError::Config(message) => {
            ServiceError::Validation(format!("konfigurasi embedding tidak valid: {message}"))
        }
        other => ServiceError::Embedding(format!("{provider}/{model}: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimensions_and_vector_len_validation() {
        assert!(EmbeddingService::validate_dimensions(768).is_ok());
        assert!(EmbeddingService::validate_dimensions(2048).is_err());
        assert!(EmbeddingService::validate_vector_len(768, 768, "openai_compatible", "m").is_ok());
        let err =
            EmbeddingService::validate_vector_len(384, 768, "openai_compatible", "m").unwrap_err();
        assert!(matches!(err, ServiceError::Embedding(_)));
        assert!(format!("{err}").contains("384"));
    }

    #[test]
    fn provider_error_mapping() {
        assert!(matches!(
            map_provider_error(ProviderError::Config("x".into()), "openai_compatible", "m"),
            ServiceError::Validation(_)
        ));
        assert!(matches!(
            map_provider_error(
                ProviderError::Unavailable("x".into()),
                "openai_compatible",
                "m"
            ),
            ServiceError::Embedding(_)
        ));
        assert!(matches!(
            map_provider_error(
                ProviderError::ModelMismatch("x".into()),
                "openai_compatible",
                "m"
            ),
            ServiceError::Validation(_)
        ));
    }
}
