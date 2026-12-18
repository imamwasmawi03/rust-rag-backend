use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder,
};
use uuid::Uuid;

use entity::rag_provider_configs::{self, Entity as ProviderConfigs};

use crate::dtos::dto_rag::RagProviderConfigDto;
use crate::services::error::ServiceError;

pub const KIND_LLM: &str = "llm";
pub const KIND_EMBEDDING: &str = "embedding";
pub const KIND_RERANKER: &str = "reranker";

pub const PROVIDER_OPENAI_COMPATIBLE: &str = "openai_compatible";

pub struct RagProviderRepository;

impl RagProviderRepository {
    /// Semua provider config milik tenant (tidak pernah lintas tenant).
    pub async fn list(
        db: &DatabaseConnection,
        owner_id: Uuid,
    ) -> Result<Vec<rag_provider_configs::Model>, ServiceError> {
        ProviderConfigs::find()
            .filter(rag_provider_configs::Column::OwnerId.eq(owner_id))
            .order_by_asc(rag_provider_configs::Column::CreatedAt)
            .all(db)
            .await
            .map_err(ServiceError::db)
    }

    pub async fn list_by_kind(
        db: &DatabaseConnection,
        owner_id: Uuid,
        kind: &str,
    ) -> Result<Vec<rag_provider_configs::Model>, ServiceError> {
        ProviderConfigs::find()
            .filter(rag_provider_configs::Column::OwnerId.eq(owner_id))
            .filter(rag_provider_configs::Column::Kind.eq(kind))
            .order_by_asc(rag_provider_configs::Column::CreatedAt)
            .all(db)
            .await
            .map_err(ServiceError::db)
    }

    pub async fn get_by_id(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
    ) -> Result<Option<rag_provider_configs::Model>, ServiceError> {
        ProviderConfigs::find()
            .filter(rag_provider_configs::Column::OwnerId.eq(owner_id))
            .filter(rag_provider_configs::Column::Id.eq(id))
            .one(db)
            .await
            .map_err(ServiceError::db)
    }

    /// Cari config embedding aktif yang identitasnya sama dengan embedding
    /// space (provider/model/dimensi). Dipakai saat space tidak terhubung ke
    /// config mana pun: config identik aman karena menghasilkan vektor sama.
    /// Config default diprioritaskan.
    pub async fn find_embedding_match(
        db: &DatabaseConnection,
        owner_id: Uuid,
        provider: &str,
        model: &str,
        dimensions: i32,
    ) -> Result<Option<rag_provider_configs::Model>, ServiceError> {
        let mut candidates: Vec<_> = Self::list_by_kind(db, owner_id, KIND_EMBEDDING)
            .await?
            .into_iter()
            .filter(|config| {
                config.is_active
                    && config.provider.eq_ignore_ascii_case(provider.trim())
                    && config.model.eq_ignore_ascii_case(model.trim())
                    && config.dimensions == Some(dimensions)
            })
            .collect();
        candidates.sort_by_key(|config| (!config.is_default, config.created_at));
        Ok(candidates.into_iter().next())
    }

    pub async fn get_default(
        db: &DatabaseConnection,
        owner_id: Uuid,
        kind: &str,
    ) -> Result<Option<rag_provider_configs::Model>, ServiceError> {
        ProviderConfigs::find()
            .filter(rag_provider_configs::Column::OwnerId.eq(owner_id))
            .filter(rag_provider_configs::Column::Kind.eq(kind))
            .filter(rag_provider_configs::Column::IsDefault.eq(true))
            .filter(rag_provider_configs::Column::IsActive.eq(true))
            .order_by_asc(rag_provider_configs::Column::CreatedAt)
            .one(db)
            .await
            .map_err(ServiceError::db)
    }

    pub async fn create(
        db: &DatabaseConnection,
        owner_id: Uuid,
        dto: &RagProviderConfigDto,
        api_key_encrypted: Option<String>,
        dimensions: Option<i32>,
        is_default: bool,
    ) -> Result<rag_provider_configs::Model, ServiceError> {
        let now = Utc::now().into();
        let model = rag_provider_configs::ActiveModel {
            id: ActiveValue::NotSet,
            owner_id: ActiveValue::Set(owner_id),
            kind: ActiveValue::Set(dto.kind.trim().to_ascii_lowercase()),
            provider: ActiveValue::Set(dto.provider.trim().to_ascii_lowercase()),
            label: ActiveValue::Set(dto.label.clone()),
            base_url: ActiveValue::Set(dto.base_url.trim().to_string()),
            api_key_encrypted: ActiveValue::Set(api_key_encrypted),
            model: ActiveValue::Set(dto.model.trim().to_string()),
            dimensions: ActiveValue::Set(dimensions),
            timeout_secs: ActiveValue::Set(dto.timeout_secs.unwrap_or(60)),
            max_retries: ActiveValue::Set(dto.max_retries.unwrap_or(2)),
            is_default: ActiveValue::Set(is_default),
            is_active: ActiveValue::Set(dto.is_active.unwrap_or(true)),
            extra: ActiveValue::Set(serde_json::json!({})),
            created_at: ActiveValue::Set(now),
            updated_at: ActiveValue::Set(now),
        };

        model.insert(db).await.map_err(|err| {
            if is_unique_violation(&err) {
                ServiceError::Conflict(
                    "Provider config dengan kind/provider/model yang sama sudah ada".to_string(),
                )
            } else {
                ServiceError::db(err)
            }
        })
    }

    /// Perbarui config milik tenant. `api_key_change`: `None` = pertahankan,
    /// `Some(Some(v))` = ganti, `Some(None)` = hapus.
    #[allow(clippy::too_many_arguments)]
    pub async fn update(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
        dto: &RagProviderConfigDto,
        api_key_change: Option<Option<String>>,
        dimensions: Option<i32>,
        is_default: bool,
    ) -> Result<Option<rag_provider_configs::Model>, ServiceError> {
        let Some(model) = Self::get_by_id(db, owner_id, id).await? else {
            return Ok(None);
        };

        let mut active: rag_provider_configs::ActiveModel = model.into();
        active.label = ActiveValue::Set(dto.label.clone());
        active.base_url = ActiveValue::Set(dto.base_url.trim().to_string());
        active.model = ActiveValue::Set(dto.model.trim().to_string());
        active.dimensions = ActiveValue::Set(dimensions);
        active.timeout_secs = ActiveValue::Set(dto.timeout_secs.unwrap_or(60));
        active.max_retries = ActiveValue::Set(dto.max_retries.unwrap_or(2));
        active.is_default = ActiveValue::Set(is_default);
        active.is_active = ActiveValue::Set(dto.is_active.unwrap_or(true));
        if let Some(encrypted) = api_key_change {
            active.api_key_encrypted = ActiveValue::Set(encrypted);
        }
        active.updated_at = ActiveValue::Set(Utc::now().into());

        active.update(db).await.map(Some).map_err(|err| {
            if is_unique_violation(&err) {
                ServiceError::Conflict(
                    "Provider config dengan kind/provider/model yang sama sudah ada".to_string(),
                )
            } else {
                ServiceError::db(err)
            }
        })
    }

    /// Set `is_default = false` untuk provider lain sejenis milik tenant.
    pub async fn clear_default_except(
        db: &DatabaseConnection,
        owner_id: Uuid,
        kind: &str,
        keep_id: Uuid,
    ) -> Result<(), ServiceError> {
        let configs = Self::list_by_kind(db, owner_id, kind).await?;
        for config in configs {
            if config.id != keep_id && config.is_default {
                let mut active: rag_provider_configs::ActiveModel = config.into();
                active.is_default = ActiveValue::Set(false);
                active.updated_at = ActiveValue::Set(Utc::now().into());
                active.update(db).await.map_err(ServiceError::db)?;
            }
        }
        Ok(())
    }

    /// Jadikan satu config sebagai default untuk kind tersebut dan lepas
    /// default config lain milik tenant yang sama.
    pub async fn mark_default(
        db: &DatabaseConnection,
        owner_id: Uuid,
        kind: &str,
        id: Uuid,
    ) -> Result<(), ServiceError> {
        let configs = Self::list_by_kind(db, owner_id, kind).await?;
        for config in configs {
            let should_default = config.id == id;
            if config.is_default != should_default {
                let mut active: rag_provider_configs::ActiveModel = config.into();
                active.is_default = ActiveValue::Set(should_default);
                active.updated_at = ActiveValue::Set(Utc::now().into());
                active.update(db).await.map_err(ServiceError::db)?;
            }
        }
        Ok(())
    }

    pub async fn set_api_key(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
        api_key_encrypted: Option<String>,
    ) -> Result<Option<rag_provider_configs::Model>, ServiceError> {
        let Some(model) = Self::get_by_id(db, owner_id, id).await? else {
            return Ok(None);
        };
        let mut active: rag_provider_configs::ActiveModel = model.into();
        active.api_key_encrypted = ActiveValue::Set(api_key_encrypted);
        active.updated_at = ActiveValue::Set(Utc::now().into());
        Ok(Some(active.update(db).await.map_err(ServiceError::db)?))
    }

    pub async fn delete(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
    ) -> Result<u64, ServiceError> {
        let result = ProviderConfigs::delete_many()
            .filter(rag_provider_configs::Column::OwnerId.eq(owner_id))
            .filter(rag_provider_configs::Column::Id.eq(id))
            .exec(db)
            .await
            .map_err(ServiceError::db)?;
        Ok(result.rows_affected)
    }
}

fn is_unique_violation(err: &sea_orm::DbErr) -> bool {
    let text = err.to_string().to_ascii_lowercase();
    text.contains("unique") || text.contains("duplicate key")
}
