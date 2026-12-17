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
    RagProviderRepository, KIND_EMBEDDING, KIND_LLM, KIND_RERANKER, PROVIDER_OLLAMA,
    PROVIDER_OPENAI_COMPATIBLE,
};
use crate::repositories::user_repository::UserRepository;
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
        if !matches!(
            provider.as_str(),
            PROVIDER_OLLAMA | PROVIDER_OPENAI_COMPATIBLE
        ) {
            return Err(ServiceError::Validation(
                "provider harus ollama atau openai_compatible".to_string(),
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

    /// Nilai provider default tenant yang diturunkan dari environment.
    ///
    /// API key env hanya **disalin** ke config tenant saat bootstrap; setelah
    /// tersimpan, tenant memakai nilai miliknya sendiri sehingga perubahan env
    /// berikutnya tidak memengaruhi tenant yang sudah ada.
    pub fn default_configs_from_env(config: &AppConfig) -> Vec<RagProviderConfigDto> {
        let openai_key = config
            .openai_api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty());
        let timeout = config.request_timeout_secs.min(600) as i32;
        let mut configs = Vec::with_capacity(3);

        if openai_key.is_some() {
            configs.push(RagProviderConfigDto {
                kind: KIND_LLM.to_string(),
                provider: PROVIDER_OPENAI_COMPATIBLE.to_string(),
                label: Some("Default LLM (auto)".to_string()),
                base_url: config.openai_base_url.clone(),
                api_key: openai_key.map(str::to_string),
                model: config.openai_llm_model.clone(),
                dimensions: None,
                timeout_secs: Some(timeout),
                max_retries: Some(2),
                is_default: Some(true),
                is_active: Some(true),
            });
            configs.push(RagProviderConfigDto {
                kind: KIND_EMBEDDING.to_string(),
                provider: PROVIDER_OPENAI_COMPATIBLE.to_string(),
                label: Some("Default embedding (auto)".to_string()),
                base_url: config.openai_base_url.clone(),
                api_key: openai_key.map(str::to_string),
                model: config.openai_embed_model.clone(),
                dimensions: Some(config.openai_embed_dimensions),
                timeout_secs: Some(timeout),
                max_retries: Some(2),
                is_default: Some(true),
                is_active: Some(true),
            });
        } else {
            configs.push(RagProviderConfigDto {
                kind: KIND_LLM.to_string(),
                provider: PROVIDER_OLLAMA.to_string(),
                label: Some("Default LLM (auto)".to_string()),
                base_url: config.ollama_base_url.clone(),
                api_key: None,
                model: config.ollama_llm_model.clone(),
                dimensions: None,
                timeout_secs: Some(timeout),
                max_retries: Some(2),
                is_default: Some(true),
                is_active: Some(true),
            });
            configs.push(RagProviderConfigDto {
                kind: KIND_EMBEDDING.to_string(),
                provider: PROVIDER_OLLAMA.to_string(),
                label: Some("Default embedding (auto)".to_string()),
                base_url: config.ollama_base_url.clone(),
                api_key: None,
                model: config.ollama_embed_model.clone(),
                dimensions: Some(config.ollama_embed_dimensions),
                timeout_secs: Some(timeout),
                max_retries: Some(2),
                is_default: Some(true),
                is_active: Some(true),
            });
        }

        // Reranker tidak punya fallback environment; hanya dibuat bila
        // benar-benar dikonfigurasi.
        if let (Some(base_url), Some(model)) = (&config.reranker_base_url, &config.reranker_model) {
            if !base_url.trim().is_empty() && !model.trim().is_empty() {
                configs.push(RagProviderConfigDto {
                    kind: KIND_RERANKER.to_string(),
                    provider: PROVIDER_OPENAI_COMPATIBLE.to_string(),
                    label: Some("Default reranker (auto)".to_string()),
                    base_url: base_url.trim().to_string(),
                    api_key: config.reranker_api_key.clone(),
                    model: model.trim().to_string(),
                    dimensions: None,
                    timeout_secs: Some(timeout),
                    max_retries: Some(2),
                    is_default: Some(true),
                    is_active: Some(true),
                });
            }
        }

        configs
    }

    /// Pastikan tenant punya satu provider default aktif untuk tiap kind yang
    /// tersedia di environment. Idempotent: config default yang sudah ada tidak
    /// ditimpa, dan config existing dengan provider/model yang sama dijadikan
    /// default alih-alih membuat duplikat.
    pub async fn ensure_tenant_defaults(
        db: &DatabaseConnection,
        config: &AppConfig,
        owner_id: Uuid,
    ) -> Result<usize, ServiceError> {
        let mut created = 0usize;

        for dto in Self::default_configs_from_env(config) {
            if RagProviderRepository::get_default(db, owner_id, &dto.kind)
                .await?
                .is_some()
            {
                continue;
            }

            if let Err(err) = Self::validate_dto(&dto) {
                tracing::warn!(
                    "[provider] default {} untuk tenant {owner_id} dilewati: {err}",
                    dto.kind
                );
                continue;
            }

            // Embedding space menyimpan provider/model/dimensi sendiri. Jangan
            // membuat default yang tidak cocok, karena resolver akan menolak
            // space lama alih-alih memakai fallback-nya.
            if dto.kind == KIND_EMBEDDING {
                let incompatible = RagEmbeddingSpaceRepository::list(db, owner_id)
                    .await?
                    .iter()
                    .any(|space| {
                        !space.provider.eq_ignore_ascii_case(dto.provider.trim())
                            || !space.model.eq_ignore_ascii_case(dto.model.trim())
                            || dto.dimensions.is_some_and(|dim| dim != space.dimensions)
                    });
                if incompatible {
                    tracing::warn!(
                        "[provider] default embedding tenant {owner_id} dilewati: ada embedding \
                         space dengan provider/model/dimensi berbeda"
                    );
                    continue;
                }
            }

            let existing = RagProviderRepository::list_by_kind(db, owner_id, &dto.kind).await?;
            let matching = existing.iter().find(|item| {
                item.provider.eq_ignore_ascii_case(dto.provider.trim())
                    && item.model.eq_ignore_ascii_case(dto.model.trim())
            });

            if let Some(found) = matching {
                if found.is_active {
                    RagProviderRepository::mark_default(db, owner_id, &dto.kind, found.id).await?;
                    tracing::info!(
                        "[provider] config {} existing dijadikan default tenant {owner_id}",
                        dto.kind
                    );
                } else {
                    tracing::warn!(
                        "[provider] config {} tenant {owner_id} nonaktif; default tidak dibuat",
                        dto.kind
                    );
                }
                continue;
            }

            let api_key_encrypted = match dto.api_key.as_deref().map(str::trim) {
                Some(key) if !key.is_empty() => Some(encrypt_secret(&config.encryption_key, key)?),
                _ => None,
            };

            RagProviderRepository::create(
                db,
                owner_id,
                &dto,
                api_key_encrypted,
                dto.dimensions,
                true,
            )
            .await?;
            created += 1;
        }

        Ok(created)
    }

    /// Hubungkan embedding space yang belum punya provider config ke config
    /// tenant dengan provider/model/dimensi identik. Idempotent dan tidak
    /// mengubah space yang sudah terhubung.
    pub async fn link_orphan_embedding_spaces(
        db: &DatabaseConnection,
        owner_id: Uuid,
    ) -> Result<usize, ServiceError> {
        let spaces = RagEmbeddingSpaceRepository::list(db, owner_id).await?;
        let mut linked = 0usize;

        for space in spaces {
            if space.provider_config_id.is_some() {
                continue;
            }
            let Some(config) = RagProviderRepository::find_embedding_match(
                db,
                owner_id,
                &space.provider,
                &space.model,
                space.dimensions,
            )
            .await?
            else {
                continue;
            };
            RagEmbeddingSpaceRepository::set_provider_config(db, owner_id, space.id, config.id)
                .await?;
            linked += 1;
        }

        Ok(linked)
    }

    /// Backfill provider default untuk semua tenant aktif saat startup.
    /// Kegagalan satu tenant tidak menghentikan tenant lain.
    pub async fn bootstrap_all_tenants(state: &AppState) -> Result<usize, ServiceError> {
        if !state.config.auto_provider_bootstrap {
            return Ok(0);
        }

        let owner_ids = UserRepository::list_tenant_ids(&state.db)
            .await
            .map_err(ServiceError::db)?;
        let mut created = 0usize;

        for owner_id in owner_ids {
            match Self::ensure_tenant_defaults(&state.db, state.config.as_ref(), owner_id).await {
                Ok(count) => created += count,
                Err(err) => {
                    tracing::warn!("[provider] bootstrap default tenant {owner_id} gagal: {err}")
                }
            }

            match Self::link_orphan_embedding_spaces(&state.db, owner_id).await {
                Ok(0) => {}
                Ok(linked) => tracing::info!(
                    "[provider] {linked} embedding space tenant {owner_id} dihubungkan ke provider config"
                ),
                Err(err) => {
                    tracing::warn!("[provider] link embedding space tenant {owner_id} gagal: {err}")
                }
            }
        }

        Ok(created)
    }

    /// Ambil provider config default untuk kind tertentu, atau fallback dari
    /// environment (Ollama/OpenAI) bila tenant belum mengonfigurasi apa pun.
    ///
    /// Nilai API key dari env dibungkus sebagai config sementara (bukan
    /// disimpan ke DB).
    pub fn effective_config(
        db_config: Option<entity::rag_provider_configs::Model>,
        kind: &str,
        config: &Arc<AppConfig>,
    ) -> Result<ResolvedProviderConfig, ServiceError> {
        if let Some(model) = db_config {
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

            return Ok(ResolvedProviderConfig {
                provider: model.provider,
                base_url: model.base_url,
                api_key,
                model: model.model,
                dimensions: model.dimensions,
                timeout_secs: model.timeout_secs.max(1) as u64,
                max_retries: model.max_retries.max(0) as usize,
            });
        }

        // Fallback environment.
        match kind {
            KIND_EMBEDDING => {
                if let Some(api_key) = config.openai_api_key.clone() {
                    Ok(ResolvedProviderConfig {
                        provider: PROVIDER_OPENAI_COMPATIBLE.to_string(),
                        base_url: config.openai_base_url.clone(),
                        api_key: Some(api_key),
                        model: config.openai_embed_model.clone(),
                        dimensions: Some(config.openai_embed_dimensions),
                        timeout_secs: config.request_timeout_secs,
                        max_retries: 2,
                    })
                } else {
                    Ok(ResolvedProviderConfig {
                        provider: PROVIDER_OLLAMA.to_string(),
                        base_url: config.ollama_base_url.clone(),
                        api_key: None,
                        model: config.ollama_embed_model.clone(),
                        dimensions: Some(config.ollama_embed_dimensions),
                        timeout_secs: config.request_timeout_secs,
                        max_retries: 2,
                    })
                }
            }
            KIND_LLM => {
                if let Some(api_key) = config.openai_api_key.clone() {
                    Ok(ResolvedProviderConfig {
                        provider: PROVIDER_OPENAI_COMPATIBLE.to_string(),
                        base_url: config.openai_base_url.clone(),
                        api_key: Some(api_key),
                        model: config.openai_llm_model.clone(),
                        dimensions: None,
                        timeout_secs: config.request_timeout_secs,
                        max_retries: 2,
                    })
                } else {
                    Ok(ResolvedProviderConfig {
                        provider: PROVIDER_OLLAMA.to_string(),
                        base_url: config.ollama_base_url.clone(),
                        api_key: None,
                        model: config.ollama_llm_model.clone(),
                        dimensions: None,
                        timeout_secs: config.request_timeout_secs,
                        max_retries: 2,
                    })
                }
            }
            KIND_RERANKER => Err(ServiceError::Provider(
                "provider reranker belum dikonfigurasi".to_string(),
            )),
            _ => Err(ServiceError::Validation(format!(
                "kind provider tidak dikenal: {kind}"
            ))),
        }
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
