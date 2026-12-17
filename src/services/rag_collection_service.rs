use validator::Validate;

use crate::auth::AuthUser;
use crate::dtos::dto_app_state::AppState;
use crate::dtos::dto_common::{validation_message, PaginationMeta};
use crate::dtos::dto_rag::{CreateRagCollectionDto, RagCollectionOutput, UpdateRagCollectionDto};
use crate::repositories::rag_collection_repository::RagCollectionRepository;
use crate::repositories::rag_embedding_space_repository::RagEmbeddingSpaceRepository;
use crate::repositories::rag_provider_repository::{RagProviderRepository, KIND_LLM};
use crate::services::common::try_audit;
use crate::services::error::ServiceError;
use crate::services::rag_embedding_space_service::RagEmbeddingSpaceService;

pub struct RagCollectionService;

pub const STATUS_ACTIVE: &str = "ACTIVE";
pub const STATUS_ARCHIVED: &str = "ARCHIVED";
pub const STRATEGIES: [&str; 3] = ["fixed", "paragraph", "recursive"];

/// Buat slug URL-safe dari nama collection.
pub fn slugify(input: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in input.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    let mut slug = slug.trim_matches('-').to_string();
    if slug.len() > 120 {
        slug.truncate(120);
        while slug.ends_with('-') {
            slug.pop();
        }
    }
    if slug.is_empty() {
        "collection".to_string()
    } else {
        slug
    }
}

impl RagCollectionService {
    pub async fn create(
        state: &AppState,
        user: &AuthUser,
        payload: &CreateRagCollectionDto,
    ) -> Result<RagCollectionOutput, ServiceError> {
        payload
            .validate()
            .map_err(|err| ServiceError::Validation(validation_message(&err)))?;

        let owner_id = user.tenant_id();
        let name = payload.name.trim();
        if name.len() < 2 {
            return Err(ServiceError::Validation(
                "nama collection minimal 2 karakter".to_string(),
            ));
        }

        let chunk_size = payload
            .chunk_size
            .unwrap_or(state.config.default_chunk_size);
        let chunk_overlap = payload
            .chunk_overlap
            .unwrap_or(state.config.default_chunk_overlap);
        if chunk_overlap >= chunk_size {
            return Err(ServiceError::Validation(
                "chunk_overlap harus lebih kecil dari chunk_size".to_string(),
            ));
        }

        let chunk_strategy = payload
            .chunk_strategy
            .clone()
            .unwrap_or_else(|| "recursive".to_string())
            .to_ascii_lowercase();
        if !STRATEGIES.contains(&chunk_strategy.as_str()) {
            return Err(ServiceError::Validation(
                "chunk_strategy harus fixed, paragraph, atau recursive".to_string(),
            ));
        }

        let top_k = payload.top_k.unwrap_or(state.config.default_top_k);
        let similarity_threshold = payload.similarity_threshold.unwrap_or(0.0);
        if !(0.0..=1.0).contains(&similarity_threshold) {
            return Err(ServiceError::Validation(
                "similarity_threshold harus 0..1".to_string(),
            ));
        }

        let semantic_weight = payload.semantic_weight.unwrap_or(0.7);
        let keyword_weight = payload.keyword_weight.unwrap_or(0.3);
        if semantic_weight < 0.0
            || keyword_weight < 0.0
            || semantic_weight > 1.0
            || keyword_weight > 1.0
            || semantic_weight + keyword_weight <= 0.0
        {
            return Err(ServiceError::Validation(
                "bobot semantic/keyword harus 0..1 dan totalnya > 0".to_string(),
            ));
        }

        // Embedding space: pilihan tenant atau default tenant.
        let embedding_space = match payload.embedding_space_id {
            Some(space_id) => RagEmbeddingSpaceRepository::get_by_id(&state.db, owner_id, space_id)
                .await?
                .ok_or_else(|| {
                    ServiceError::Validation("embedding_space_id tidak ditemukan".to_string())
                })?,
            None => {
                RagEmbeddingSpaceService::resolve_from_config(state, owner_id)
                    .await?
                    .0
            }
        };

        if !embedding_space.is_active {
            return Err(ServiceError::Validation(
                "embedding space tidak aktif".to_string(),
            ));
        }

        // Provider LLM opsional; harus milik tenant dan berjenis llm.
        if let Some(config_id) = payload.llm_provider_config_id {
            let config = RagProviderRepository::get_by_id(&state.db, owner_id, config_id)
                .await?
                .ok_or_else(|| {
                    ServiceError::Validation("llm_provider_config_id tidak ditemukan".to_string())
                })?;
            if config.kind != KIND_LLM {
                return Err(ServiceError::Validation(
                    "llm_provider_config_id harus berjenis llm".to_string(),
                ));
            }
        }

        let slug = Self::unique_slug(state, owner_id, name).await?;

        let created = RagCollectionRepository::create_collection(
            &state.db,
            owner_id,
            embedding_space.id,
            payload.llm_provider_config_id,
            name,
            &slug,
            payload.description.as_deref(),
            chunk_size,
            chunk_overlap,
            &chunk_strategy,
            top_k,
            similarity_threshold,
            semantic_weight,
            keyword_weight,
        )
        .await?;

        try_audit(
            state,
            owner_id,
            Some(user.id),
            "collection.create",
            "collection",
            Some(created.id),
            serde_json::json!({ "name": created.name }),
        )
        .await;

        let mut output = RagCollectionOutput::from(created);
        output.embedding_model = Some(embedding_space.model);
        output.embedding_dimensions = Some(embedding_space.dimensions);
        Ok(output)
    }

    async fn unique_slug(
        state: &AppState,
        owner_id: uuid::Uuid,
        name: &str,
    ) -> Result<String, ServiceError> {
        let base = slugify(name);
        let (existing, _) =
            RagCollectionRepository::get_all(&state.db, owner_id, None, None, 100, 0).await?;
        let used: Vec<String> = existing.into_iter().map(|item| item.slug).collect();
        if !used.contains(&base) {
            return Ok(base);
        }
        for suffix in 2..=1000 {
            let candidate = format!("{base}-{suffix}");
            if !used.contains(&candidate) {
                return Ok(candidate);
            }
        }
        Ok(format!(
            "{base}-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        ))
    }

    pub async fn list(
        state: &AppState,
        user: &AuthUser,
        page: usize,
        page_size: usize,
        search: Option<&str>,
        status: Option<&str>,
    ) -> Result<(Vec<RagCollectionOutput>, PaginationMeta), ServiceError> {
        let offset = ((page.max(1) - 1) * page_size) as u64;
        let (items, total) = RagCollectionRepository::get_all(
            &state.db,
            user.tenant_id(),
            search,
            status,
            page_size as u64,
            offset,
        )
        .await?;

        let mut outputs = Vec::with_capacity(items.len());
        for item in items {
            let mut out = RagCollectionOutput::from(item.clone());
            if let Some(space) = RagEmbeddingSpaceService::get_owned(
                &state.db,
                user.tenant_id(),
                item.embedding_space_id,
            )
            .await?
            {
                out.embedding_model = Some(space.model);
                out.embedding_dimensions = Some(space.dimensions);
            }
            out.document_count =
                RagCollectionRepository::count_documents(&state.db, user.tenant_id(), item.id)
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
        collection_id: uuid::Uuid,
    ) -> Result<RagCollectionOutput, ServiceError> {
        let model = RagCollectionRepository::get_by_id(&state.db, user.tenant_id(), collection_id)
            .await?
            .ok_or_else(|| ServiceError::NotFound("Collection tidak ditemukan".to_string()))?;

        let mut out = RagCollectionOutput::from(model.clone());
        if let Some(space) = RagEmbeddingSpaceService::get_owned(
            &state.db,
            user.tenant_id(),
            model.embedding_space_id,
        )
        .await?
        {
            out.embedding_model = Some(space.model);
            out.embedding_dimensions = Some(space.dimensions);
        }
        out.document_count =
            RagCollectionRepository::count_documents(&state.db, user.tenant_id(), collection_id)
                .await?;
        Ok(out)
    }

    pub async fn update(
        state: &AppState,
        user: &AuthUser,
        collection_id: uuid::Uuid,
        payload: &UpdateRagCollectionDto,
    ) -> Result<RagCollectionOutput, ServiceError> {
        payload
            .validate()
            .map_err(|err| ServiceError::Validation(validation_message(&err)))?;

        let owner_id = user.tenant_id();
        let existing = RagCollectionRepository::get_by_id(&state.db, owner_id, collection_id)
            .await?
            .ok_or_else(|| ServiceError::NotFound("Collection tidak ditemukan".to_string()))?;

        let name = match payload.name.as_deref() {
            Some(name) => {
                let trimmed = name.trim();
                if trimmed.len() < 2 {
                    return Err(ServiceError::Validation(
                        "nama collection minimal 2 karakter".to_string(),
                    ));
                }
                sea_orm::ActiveValue::Set(trimmed.to_string())
            }
            None => sea_orm::ActiveValue::NotSet,
        };

        let slug = match payload.name.as_deref() {
            Some(name) => sea_orm::ActiveValue::Set(slugify(name)),
            None => sea_orm::ActiveValue::NotSet,
        };

        let chunk_size = payload.chunk_size.unwrap_or(existing.chunk_size);
        let chunk_overlap = payload.chunk_overlap.unwrap_or(existing.chunk_overlap);
        if chunk_overlap >= chunk_size {
            return Err(ServiceError::Validation(
                "chunk_overlap harus lebih kecil dari chunk_size".to_string(),
            ));
        }

        let chunk_strategy = match payload.chunk_strategy.as_deref() {
            Some(strategy) => {
                let lower = strategy.trim().to_ascii_lowercase();
                if !STRATEGIES.contains(&lower.as_str()) {
                    return Err(ServiceError::Validation(
                        "chunk_strategy harus fixed, paragraph, atau recursive".to_string(),
                    ));
                }
                sea_orm::ActiveValue::Set(lower)
            }
            None => sea_orm::ActiveValue::NotSet,
        };

        let status = match payload.status.as_deref() {
            Some(status) => {
                let upper = status.trim().to_ascii_uppercase();
                if !matches!(upper.as_str(), "ACTIVE" | "ARCHIVED") {
                    return Err(ServiceError::Validation(
                        "status harus ACTIVE atau ARCHIVED".to_string(),
                    ));
                }
                sea_orm::ActiveValue::Set(upper)
            }
            None => sea_orm::ActiveValue::NotSet,
        };

        if let Some(config_id) = payload.llm_provider_config_id {
            let config = RagProviderRepository::get_by_id(&state.db, owner_id, config_id)
                .await?
                .ok_or_else(|| {
                    ServiceError::Validation("llm_provider_config_id tidak ditemukan".to_string())
                })?;
            if config.kind != KIND_LLM {
                return Err(ServiceError::Validation(
                    "llm_provider_config_id harus berjenis llm".to_string(),
                ));
            }
        }

        let semantic_weight = payload.semantic_weight.unwrap_or(existing.semantic_weight);
        let keyword_weight = payload.keyword_weight.unwrap_or(existing.keyword_weight);
        if semantic_weight < 0.0
            || keyword_weight < 0.0
            || semantic_weight > 1.0
            || keyword_weight > 1.0
            || semantic_weight + keyword_weight <= 0.0
        {
            return Err(ServiceError::Validation(
                "bobot semantic/keyword harus 0..1 dan totalnya > 0".to_string(),
            ));
        }

        let changes = entity::rag_collections::ActiveModel {
            name,
            slug,
            description: match payload.description.as_deref() {
                Some(desc) => sea_orm::ActiveValue::Set(Some(desc.to_string())),
                None => sea_orm::ActiveValue::NotSet,
            },
            status,
            llm_provider_config_id: match payload.llm_provider_config_id {
                Some(id) => sea_orm::ActiveValue::Set(Some(id)),
                None => sea_orm::ActiveValue::NotSet,
            },
            chunk_size: match payload.chunk_size {
                Some(value) => sea_orm::ActiveValue::Set(value),
                None => sea_orm::ActiveValue::NotSet,
            },
            chunk_overlap: match payload.chunk_overlap {
                Some(value) => sea_orm::ActiveValue::Set(value),
                None => sea_orm::ActiveValue::NotSet,
            },
            chunk_strategy,
            top_k: match payload.top_k {
                Some(value) => sea_orm::ActiveValue::Set(value),
                None => sea_orm::ActiveValue::NotSet,
            },
            similarity_threshold: match payload.similarity_threshold {
                Some(value) => {
                    if !(0.0..=1.0).contains(&value) {
                        return Err(ServiceError::Validation(
                            "similarity_threshold harus 0..1".to_string(),
                        ));
                    }
                    sea_orm::ActiveValue::Set(value)
                }
                None => sea_orm::ActiveValue::NotSet,
            },
            semantic_weight: match payload.semantic_weight {
                Some(value) => sea_orm::ActiveValue::Set(value),
                None => sea_orm::ActiveValue::NotSet,
            },
            keyword_weight: match payload.keyword_weight {
                Some(value) => sea_orm::ActiveValue::Set(value),
                None => sea_orm::ActiveValue::NotSet,
            },
            ..Default::default()
        };

        let updated =
            RagCollectionRepository::update_collection(&state.db, owner_id, collection_id, changes)
                .await?
                .ok_or_else(|| ServiceError::NotFound("Collection tidak ditemukan".to_string()))?;

        try_audit(
            state,
            owner_id,
            Some(user.id),
            "collection.update",
            "collection",
            Some(collection_id),
            serde_json::json!({}),
        )
        .await;

        let mut out = RagCollectionOutput::from(updated.clone());
        if let Some(space) =
            RagEmbeddingSpaceService::get_owned(&state.db, owner_id, updated.embedding_space_id)
                .await?
        {
            out.embedding_model = Some(space.model);
            out.embedding_dimensions = Some(space.dimensions);
        }
        out.document_count =
            RagCollectionRepository::count_documents(&state.db, owner_id, collection_id).await?;
        Ok(out)
    }

    pub async fn delete(
        state: &AppState,
        user: &AuthUser,
        collection_id: uuid::Uuid,
    ) -> Result<(), ServiceError> {
        // Pastikan collection milik tenant sebelum delete.
        let _ = RagCollectionRepository::get_by_id(&state.db, user.tenant_id(), collection_id)
            .await?
            .ok_or_else(|| ServiceError::NotFound("Collection tidak ditemukan".to_string()))?;

        let affected =
            RagCollectionRepository::delete_collection(&state.db, user.tenant_id(), collection_id)
                .await?;
        if affected == 0 {
            return Err(ServiceError::NotFound(
                "Collection tidak ditemukan".to_string(),
            ));
        }

        try_audit(
            state,
            user.tenant_id(),
            Some(user.id),
            "collection.delete",
            "collection",
            Some(collection_id),
            serde_json::json!({}),
        )
        .await;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::slugify;

    #[test]
    fn slugify_variants() {
        assert_eq!(slugify("Kebijakan Retur 2026"), "kebijakan-retur-2026");
        assert_eq!(slugify("  ---  "), "collection");
        assert_eq!(slugify("A/B Test!"), "a-b-test");
        assert_eq!(slugify("same"), "same");
    }
}
