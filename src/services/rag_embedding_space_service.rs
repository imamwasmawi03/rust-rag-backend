use sea_orm::DatabaseConnection;
use uuid::Uuid;
use validator::Validate;

use crate::auth::AuthUser;
use crate::dtos::dto_app_state::AppState;
use crate::dtos::dto_common::validation_message;
use crate::dtos::dto_rag::{RagEmbeddingSpaceDto, RagEmbeddingSpaceOutput};
use crate::repositories::rag_embedding_space_repository::RagEmbeddingSpaceRepository;
use crate::repositories::rag_provider_repository::{RagProviderRepository, KIND_EMBEDDING};
use crate::services::common::try_audit;
use crate::services::dimensions::is_supported_dimension;
use crate::services::error::ServiceError;
use crate::services::rag_provider_service::RagProviderService;

pub struct RagEmbeddingSpaceService;

impl RagEmbeddingSpaceService {
    pub async fn list(
        state: &AppState,
        user: &AuthUser,
    ) -> Result<Vec<RagEmbeddingSpaceOutput>, ServiceError> {
        let spaces = RagEmbeddingSpaceRepository::list(&state.db, user.tenant_id()).await?;
        Ok(spaces.iter().map(RagEmbeddingSpaceOutput::from).collect())
    }

    pub async fn create(
        state: &AppState,
        user: &AuthUser,
        dto: &RagEmbeddingSpaceDto,
    ) -> Result<RagEmbeddingSpaceOutput, ServiceError> {
        dto.validate()
            .map_err(|err| ServiceError::Validation(validation_message(&err)))?;

        if !is_supported_dimension(dto.dimensions) {
            return Err(ServiceError::Validation(
                "dimensions tidak didukung (pilih 384, 768, 1024, atau 1536)".to_string(),
            ));
        }

        let provider = dto.provider.trim().to_ascii_lowercase();
        if !matches!(provider.as_str(), "ollama" | "openai_compatible") {
            return Err(ServiceError::Validation(
                "provider harus ollama atau openai_compatible".to_string(),
            ));
        }

        if let Some(metric) = dto.distance_metric.as_deref() {
            if !matches!(metric, "cosine" | "l2" | "inner_product") {
                return Err(ServiceError::Validation(
                    "distance_metric harus cosine, l2, atau inner_product".to_string(),
                ));
            }
        }

        // provider_config_id harus milik tenant dan berjenis embedding.
        if let Some(config_id) = dto.provider_config_id {
            let config = RagProviderRepository::get_by_id(&state.db, user.tenant_id(), config_id)
                .await?
                .ok_or_else(|| {
                    ServiceError::Validation("provider_config_id tidak ditemukan".to_string())
                })?;
            if config.kind != KIND_EMBEDDING {
                return Err(ServiceError::Validation(
                    "provider_config_id harus berjenis embedding".to_string(),
                ));
            }
            if let Some(dim) = config.dimensions {
                if dim != dto.dimensions {
                    return Err(ServiceError::Validation(format!(
                        "dimensions ({}) tidak cocok dengan dimensi provider config ({dim})",
                        dto.dimensions
                    )));
                }
            }
            if !config.model.eq_ignore_ascii_case(dto.model.trim()) {
                return Err(ServiceError::Validation(
                    "model tidak cocok dengan model pada provider config".to_string(),
                ));
            }
            if !config.provider.eq_ignore_ascii_case(&provider) {
                return Err(ServiceError::Validation(
                    "provider tidak cocok dengan provider pada provider config".to_string(),
                ));
            }
        }

        // Bila tidak dipilih, hubungkan otomatis ke provider config embedding
        // yang identitasnya sama supaya space tidak jatuh ke fallback
        // environment yang provider/model-nya berbeda.
        let mut dto = dto.clone();
        if dto.provider_config_id.is_none() {
            if let Some(config) = RagProviderRepository::find_embedding_match(
                &state.db,
                user.tenant_id(),
                &dto.provider,
                &dto.model,
                dto.dimensions,
            )
            .await?
            {
                dto.provider_config_id = Some(config.id);
            }
        }

        let created =
            RagEmbeddingSpaceRepository::create(&state.db, user.tenant_id(), &dto).await?;

        try_audit(
            state,
            user.tenant_id(),
            Some(user.id),
            "embedding_space.create",
            "embedding_space",
            Some(created.id),
            serde_json::json!({
                "provider": created.provider,
                "model": created.model,
                "dimensions": created.dimensions,
            }),
        )
        .await;

        Ok(RagEmbeddingSpaceOutput::from(&created))
    }

    /// Ambil embedding space default tenant untuk dimensi/model tertentu,
    /// atau buat dari konfigurasi environment bila belum ada.
    pub async fn resolve_default_space(
        state: &AppState,
        owner_id: Uuid,
        provider: &str,
        model: &str,
        dimensions: i32,
        provider_config_id: Option<Uuid>,
    ) -> Result<entity::rag_embedding_spaces::Model, ServiceError> {
        let spaces = RagEmbeddingSpaceRepository::list(&state.db, owner_id).await?;
        if let Some(existing) = spaces.into_iter().find(|space| {
            space.provider.eq_ignore_ascii_case(provider)
                && space.model.eq_ignore_ascii_case(model)
                && space.dimensions == dimensions
                && space.is_active
        }) {
            return Ok(existing);
        }

        let dto = RagEmbeddingSpaceDto {
            provider: provider.to_string(),
            model: model.to_string(),
            dimensions,
            distance_metric: Some("cosine".to_string()),
            version: Some("v1".to_string()),
            provider_config_id,
            is_active: Some(true),
        };
        RagEmbeddingSpaceRepository::create(&state.db, owner_id, &dto).await
    }

    /// Konfigurasi embedding efektif untuk tenant (dari provider default atau
    /// environment) lalu resolve embedding space-nya.
    pub async fn resolve_from_config(
        state: &AppState,
        owner_id: Uuid,
    ) -> Result<
        (
            entity::rag_embedding_spaces::Model,
            crate::services::rag_provider_service::ResolvedProviderConfig,
        ),
        ServiceError,
    > {
        let default_config =
            RagProviderRepository::get_default(&state.db, owner_id, KIND_EMBEDDING).await?;
        let provider_config_id = default_config.as_ref().map(|config| config.id);
        let resolved =
            RagProviderService::effective_config(default_config, KIND_EMBEDDING, &state.config)?;
        let dimensions = resolved.dimensions.unwrap_or(768);
        if !is_supported_dimension(dimensions) {
            return Err(ServiceError::Validation(format!(
                "dimensi embedding {dimensions} tidak didukung"
            )));
        }

        let space = Self::resolve_default_space(
            state,
            owner_id,
            &resolved.provider,
            &resolved.model,
            dimensions,
            provider_config_id,
        )
        .await?;
        Ok((space, resolved))
    }

    /// Resolve embedding space + provider config untuk collection tertentu.
    /// Collection menyimpan `embedding_space_id` sehingga model embedding yang
    /// dipakai tidak pernah berubah diam-diam.
    pub async fn resolve_for_space(
        state: &AppState,
        owner_id: Uuid,
        space: &entity::rag_embedding_spaces::Model,
    ) -> Result<
        (
            entity::rag_embedding_spaces::Model,
            crate::services::rag_provider_service::ResolvedProviderConfig,
        ),
        ServiceError,
    > {
        let db_config = match space.provider_config_id {
            Some(id) => RagProviderRepository::get_by_id(&state.db, owner_id, id).await?,
            None => {
                // Prioritaskan config yang identitasnya sama dengan space.
                match RagProviderRepository::find_embedding_match(
                    &state.db,
                    owner_id,
                    &space.provider,
                    &space.model,
                    space.dimensions,
                )
                .await?
                {
                    Some(config) => Some(config),
                    None => {
                        RagProviderRepository::get_default(&state.db, owner_id, KIND_EMBEDDING)
                            .await?
                    }
                }
            }
        };

        let resolved = match db_config {
            Some(config) => {
                // Pastikan model provider cocok dengan space; jangan pernah
                // memakai model embedding lain terhadap index yang sama.
                if !config.model.eq_ignore_ascii_case(&space.model) {
                    return Err(ServiceError::Provider(format!(
                        "model provider embedding ({}) tidak cocok dengan embedding space ({})",
                        config.model, space.model
                    )));
                }
                RagProviderService::effective_config(Some(config), KIND_EMBEDDING, &state.config)?
            }
            None => crate::services::rag_provider_service::ResolvedProviderConfig {
                provider: space.provider.clone(),
                base_url: if space.provider == "openai_compatible" {
                    state.config.openai_base_url.clone()
                } else {
                    state.config.ollama_base_url.clone()
                },
                api_key: if space.provider == "openai_compatible" {
                    state.config.openai_api_key.clone()
                } else {
                    None
                },
                model: space.model.clone(),
                dimensions: Some(space.dimensions),
                timeout_secs: state.config.request_timeout_secs,
                max_retries: 2,
            },
        };

        if resolved.provider != space.provider || !resolved.model.eq_ignore_ascii_case(&space.model)
        {
            return Err(ServiceError::Provider(
                "konfigurasi provider tidak cocok dengan embedding space".to_string(),
            ));
        }
        if resolved
            .dimensions
            .is_some_and(|dim| dim != space.dimensions)
        {
            return Err(ServiceError::Provider(format!(
                "dimensi provider ({:?}) tidak cocok dengan embedding space ({})",
                resolved.dimensions, space.dimensions
            )));
        }

        Ok((space.clone(), resolved))
    }

    /// Hapus embedding space milik tenant. Ditolak bila masih dirujuk
    /// collection (FK `ON DELETE RESTRICT`).
    pub async fn delete(state: &AppState, user: &AuthUser, id: Uuid) -> Result<(), ServiceError> {
        let owner_id = user.tenant_id();
        let space = RagEmbeddingSpaceRepository::get_by_id(&state.db, owner_id, id)
            .await?
            .ok_or_else(|| ServiceError::NotFound("Embedding space tidak ditemukan".to_string()))?;

        if RagEmbeddingSpaceRepository::is_used_by_collection(&state.db, owner_id, space.id).await?
        {
            return Err(ServiceError::Validation(
                "Embedding space masih dipakai collection; hapus atau pindahkan collection terkait terlebih dahulu".to_string(),
            ));
        }

        let affected = RagEmbeddingSpaceRepository::delete(&state.db, owner_id, id).await?;
        if affected == 0 {
            return Err(ServiceError::NotFound(
                "Embedding space tidak ditemukan".to_string(),
            ));
        }

        try_audit(
            state,
            owner_id,
            Some(user.id),
            "embedding_space.delete",
            "embedding_space",
            Some(id),
            serde_json::json!({
                "provider": space.provider,
                "model": space.model,
                "dimensions": space.dimensions,
            }),
        )
        .await;

        Ok(())
    }

    pub async fn get_owned(
        db: &DatabaseConnection,
        owner_id: Uuid,
        space_id: Uuid,
    ) -> Result<Option<entity::rag_embedding_spaces::Model>, ServiceError> {
        RagEmbeddingSpaceRepository::get_by_id(db, owner_id, space_id).await
    }
}
