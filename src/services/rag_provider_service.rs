use std::sync::Arc;
use std::time::Instant;

use sea_orm::DatabaseConnection;
use uuid::Uuid;
use validator::Validate;

use crate::auth::AuthUser;
use crate::config::app_config::AppConfig;
use crate::dtos::dto_app_state::AppState;
use crate::dtos::dto_common::validation_message;
use crate::dtos::dto_rag::{
    RagProviderConfigDto, RagProviderConfigOutput, RagProviderHealthOutput,
};
use crate::helpers::crypto::encrypt_secret;
use crate::providers::embedding::{build_embedding, build_llm, build_reranker};
use crate::providers::error::ProviderError;
use crate::repositories::rag_embedding_space_repository::RagEmbeddingSpaceRepository;
use crate::repositories::rag_provider_repository::{
    RagProviderRepository, KIND_EMBEDDING, KIND_LLM, KIND_RERANKER, PROVIDER_OPENAI_COMPATIBLE,
};
use crate::services::common::try_audit;
use crate::services::dimensions::is_supported_dimension;
use crate::services::error::ServiceError;

pub struct RagProviderService;

impl RagProviderService {
    pub fn validate_dto(dto: &RagProviderConfigDto) -> Result<(), ServiceError> {
        dto.validate()
            .map_err(|err| ServiceError::Validation(validation_message(&err)))?;

        let kind = dto.kind.trim().to_ascii_lowercase();
        if !matches!(kind.as_str(), KIND_LLM | KIND_EMBEDDING | KIND_RERANKER) {
            return Err(ServiceError::Validation(
                "kind harus llm, embedding, atau reranker".to_string(),
            ));
        }

        let provider = dto.provider.trim().to_ascii_lowercase();
        if provider != PROVIDER_OPENAI_COMPATIBLE {
            return Err(ServiceError::Validation(
                "provider harus openai_compatible".to_string(),
            ));
        }

        let base_url = dto.base_url.trim();
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            return Err(ServiceError::Validation(
                "base_url harus diawali http:// atau https://".to_string(),
            ));
        }

        if let Some(api_key) = dto.api_key.as_deref() {
            let key = api_key.trim();
            if !key.is_empty() && (key.len() < 8 || key.len() > 4096) {
                return Err(ServiceError::Validation(
                    "api_key panjangnya harus 8-4096 karakter".to_string(),
                ));
            }
            if key.chars().any(|ch| ch.is_control()) {
                return Err(ServiceError::Validation(
                    "api_key mengandung karakter tidak valid".to_string(),
                ));
            }
        }

        if kind == KIND_EMBEDDING {
            let dims = dto.dimensions.ok_or_else(|| {
                ServiceError::Validation(
                    "dimensions wajib diisi untuk provider embedding".to_string(),
                )
            })?;
            if !is_supported_dimension(dims) {
                return Err(ServiceError::Validation(
                    "dimensions tidak didukung (pilih 384, 768, 1024, atau 1536)".to_string(),
                ));
            }
        } else if let Some(dims) = dto.dimensions {
            if !is_supported_dimension(dims) {
                return Err(ServiceError::Validation(
                    "dimensions tidak didukung (pilih 384, 768, 1024, atau 1536)".to_string(),
                ));
            }
        }

        Ok(())
    }

    pub async fn list(
        state: &AppState,
        user: &AuthUser,
    ) -> Result<Vec<RagProviderConfigOutput>, ServiceError> {
        let configs = RagProviderRepository::list(&state.db, user.tenant_id()).await?;
        Ok(configs.iter().map(RagProviderConfigOutput::from).collect())
    }

    pub async fn create(
        state: &AppState,
        user: &AuthUser,
        dto: &RagProviderConfigDto,
    ) -> Result<RagProviderConfigOutput, ServiceError> {
        Self::validate_dto(dto)?;

        let api_key_encrypted = match dto.api_key.as_deref().map(str::trim) {
            Some(key) if !key.is_empty() => {
                Some(encrypt_secret(&state.config.encryption_key, key)?)
            }
            _ => None,
        };

        let kind = dto.kind.trim().to_ascii_lowercase();
        let is_default = dto.is_default.unwrap_or(false);

        let created = RagProviderRepository::create(
            &state.db,
            user.tenant_id(),
            dto,
            api_key_encrypted,
            dto.dimensions,
            is_default,
        )
        .await?;

        if is_default {
            RagProviderRepository::clear_default_except(
                &state.db,
                user.tenant_id(),
                &kind,
                created.id,
            )
            .await?;
        }

        try_audit(
            state,
            user.tenant_id(),
            Some(user.id),
            "provider_config.create",
            "provider_config",
            Some(created.id),
            serde_json::json!({ "kind": created.kind, "provider": created.provider, "model": created.model }),
        )
        .await;

        Ok(RagProviderConfigOutput::from(&created))
    }

    pub async fn update(
        state: &AppState,
        user: &AuthUser,
        id: Uuid,
        dto: &RagProviderConfigDto,
    ) -> Result<RagProviderConfigOutput, ServiceError> {
        Self::validate_dto(dto)?;

        let existing = RagProviderRepository::get_by_id(&state.db, user.tenant_id(), id)
            .await?
            .ok_or_else(|| ServiceError::NotFound("Provider config tidak ditemukan".to_string()))?;

        // kind/provider adalah identitas config; mengubahnya berarti config
        // baru. Ini juga mencegah bentrok unique constraint secara membingungkan.
        if !existing.kind.eq_ignore_ascii_case(dto.kind.trim())
            || !existing.provider.eq_ignore_ascii_case(dto.provider.trim())
        {
            return Err(ServiceError::Validation(
                "kind dan provider tidak dapat diubah; buat provider config baru".to_string(),
            ));
        }

        let embedding_changed = existing.kind == KIND_EMBEDDING
            && (!existing.model.eq_ignore_ascii_case(dto.model.trim())
                || existing.dimensions != dto.dimensions);
        if embedding_changed
            && RagEmbeddingSpaceRepository::is_used_by_provider_config(
                &state.db,
                user.tenant_id(),
                existing.id,
            )
            .await?
        {
            return Err(ServiceError::Validation(
                "provider embedding sedang dipakai embedding space; model/dimensi tidak dapat \
                 diubah. Buat config dan embedding space baru untuk model lain."
                    .to_string(),
            ));
        }

        // API key kosong/absen = pertahankan key lama; isi nilai baru = ganti.
        let api_key_change = match dto.api_key.as_deref().map(str::trim) {
            Some(key) if !key.is_empty() => {
                Some(Some(encrypt_secret(&state.config.encryption_key, key)?))
            }
            _ => None,
        };
        let is_default = dto.is_default.unwrap_or(existing.is_default);

        let updated = RagProviderRepository::update(
            &state.db,
            user.tenant_id(),
            id,
            dto,
            api_key_change,
            dto.dimensions,
            is_default,
        )
        .await?
        .ok_or_else(|| ServiceError::NotFound("Provider config tidak ditemukan".to_string()))?;

        if is_default {
            RagProviderRepository::clear_default_except(
                &state.db,
                user.tenant_id(),
                &updated.kind,
                updated.id,
            )
            .await?;
        }

        try_audit(
            state,
            user.tenant_id(),
            Some(user.id),
            "provider_config.update",
            "provider_config",
            Some(updated.id),
            serde_json::json!({
                "kind": updated.kind,
                "provider": updated.provider,
                "model": updated.model,
                "is_default": updated.is_default,
                "is_active": updated.is_active,
                "has_api_key": updated.api_key_encrypted.is_some(),
            }),
        )
        .await;

        Ok(RagProviderConfigOutput::from(&updated))
    }

    pub async fn delete(state: &AppState, user: &AuthUser, id: Uuid) -> Result<(), ServiceError> {
        let _ = RagProviderRepository::get_by_id(&state.db, user.tenant_id(), id)
            .await?
            .ok_or_else(|| ServiceError::NotFound("Provider config tidak ditemukan".to_string()))?;
        let affected = RagProviderRepository::delete(&state.db, user.tenant_id(), id).await?;
        if affected == 0 {
            return Err(ServiceError::NotFound(
                "Provider config tidak ditemukan".to_string(),
            ));
        }
        try_audit(
            state,
            user.tenant_id(),
            Some(user.id),
            "provider_config.delete",
            "provider_config",
            Some(id),
            serde_json::json!({}),
        )
        .await;
        Ok(())
    }

    pub async fn get_by_id(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
    ) -> Result<Option<entity::rag_provider_configs::Model>, ServiceError> {
        RagProviderRepository::get_by_id(db, owner_id, id).await
    }

    /// Cek kesehatan satu provider config milik tenant (memanggil
    /// `health_check` provider terkait lewat trait). Tidak pernah mengembalikan
    /// API key maupun URL internal di pesan.
    async fn probe(
        state: &AppState,
        config: entity::rag_provider_configs::Model,
    ) -> Result<ResolvedProviderConfig, ProviderError> {
        let resolved = Self::effective_config(Some(config.clone()), &config.kind, &state.config)
            .map_err(|err| ProviderError::Config(err.to_string()))?;
        match config.kind.as_str() {
            KIND_LLM => {
                let provider = build_llm(&resolved, state.http.clone())?;
                provider.health_check().await?;
            }
            KIND_EMBEDDING => {
                let dims = resolved.dimensions.unwrap_or(0).max(0) as usize;
                let provider = build_embedding(&resolved, dims.max(1), state.http.clone())?;
                provider.health_check().await?;
            }
            KIND_RERANKER => {
                let provider = build_reranker(&resolved, state.http.clone())?;
                provider.health_check().await?;
            }
            other => {
                return Err(ProviderError::Config(format!(
                    "kind provider tidak dikenal: {other}"
                )))
            }
        }
        Ok(resolved)
    }

    fn health_output(
        config: &entity::rag_provider_configs::Model,
        healthy: bool,
        started: Instant,
        message: Option<String>,
    ) -> RagProviderHealthOutput {
        RagProviderHealthOutput {
            provider_config_id: config.id,
            kind: config.kind.clone(),
            provider: config.provider.clone(),
            model: config.model.clone(),
            healthy,
            latency_ms: started.elapsed().as_millis() as i64,
            message,
        }
    }

    /// `GET /api/web/rag/providers/health` — cek semua provider config tenant.
    pub async fn health(
        state: &AppState,
        user: &AuthUser,
    ) -> Result<Vec<RagProviderHealthOutput>, ServiceError> {
        let configs = RagProviderRepository::list(&state.db, user.tenant_id()).await?;
        let mut outputs = Vec::with_capacity(configs.len());
        for config in configs {
            let started = Instant::now();
            let (healthy, message) = if !config.is_active {
                (false, Some("provider config nonaktif".to_string()))
            } else {
                match Self::probe(state, config.clone()).await {
                    Ok(_) => (true, None),
                    Err(err) => (false, Some(err.to_string())),
                }
            };
            outputs.push(Self::health_output(&config, healthy, started, message));
        }
        Ok(outputs)
    }

    /// `POST /api/web/rag/providers/test` — uji koneksi satu provider config.
    /// Tenant lain mendapat 404; kegagalan koneksi dilaporkan `healthy=false`
    /// (200) tanpa membocorkan rahasia.
    pub async fn test(
        state: &AppState,
        user: &AuthUser,
        provider_config_id: Uuid,
    ) -> Result<RagProviderHealthOutput, ServiceError> {
        let config =
            RagProviderRepository::get_by_id(&state.db, user.tenant_id(), provider_config_id)
                .await?
                .ok_or_else(|| {
                    ServiceError::NotFound("Provider config tidak ditemukan".to_string())
                })?;
        let started = Instant::now();
        let (healthy, message) = if !config.is_active {
            (false, Some("provider config nonaktif".to_string()))
        } else {
            match Self::probe(state, config.clone()).await {
                Ok(_) => (true, None),
                Err(err) => (false, Some(err.to_string())),
            }
        };
        try_audit(
            state,
            user.tenant_id(),
            Some(user.id),
            "provider_config.test",
            "provider_config",
            Some(config.id),
            serde_json::json!({ "kind": config.kind, "healthy": healthy }),
        )
        .await;
        Ok(Self::health_output(&config, healthy, started, message))
    }

    /// Ambil provider config default untuk kind tertentu. Provider selalu
    /// milik tenant; tidak ada fallback ke environment atau provider global.
    ///
    /// API key pada DB dienkripsi dan hanya didekripsi di memori. Bila tenant
    /// belum memiliki provider config, operasi ditolak dengan pesan eksplisit.
    pub fn effective_config(
        db_config: Option<entity::rag_provider_configs::Model>,
        _kind: &str,
        config: &Arc<AppConfig>,
    ) -> Result<ResolvedProviderConfig, ServiceError> {
        let Some(model) = db_config else {
            return Err(ServiceError::Validation(
                "provider belum dikonfigurasi untuk tenant ini; tambahkan provider di menu Providers"
                    .to_string(),
            ));
        };

        let api_key = match model.api_key_encrypted.as_deref() {
            Some(encrypted) if !encrypted.is_empty() => {
                let decrypted =
                    crate::helpers::crypto::decrypt_secret(&config.encryption_key, encrypted)
                        .ok_or_else(|| {
                            ServiceError::Provider("gagal mendekripsi API key provider".to_string())
                        })?;
                Some(decrypted)
            }
            _ => None,
        };

        Ok(ResolvedProviderConfig {
            provider: model.provider,
            base_url: model.base_url,
            api_key,
            model: model.model,
            dimensions: model.dimensions,
            timeout_secs: model.timeout_secs.max(1) as u64,
            max_retries: model.max_retries.max(0) as usize,
        })
    }
}

/// Konfigurasi provider yang sudah didekripsi. Hanya hidup di memori dalam
/// scope pemanggilan provider; tidak pernah diserialisasi ke response.
#[derive(Debug, Clone)]
pub struct ResolvedProviderConfig {
    pub provider: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub dimensions: Option<i32>,
    pub timeout_secs: u64,
    pub max_retries: usize,
}
