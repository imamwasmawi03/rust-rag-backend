use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder,
};
use uuid::Uuid;

use entity::rag_embedding_spaces::{self, Entity as EmbeddingSpaces};

use crate::dtos::dto_rag::RagEmbeddingSpaceDto;
use crate::services::error::ServiceError;

pub struct RagEmbeddingSpaceRepository;

impl RagEmbeddingSpaceRepository {
    pub async fn list(
        db: &DatabaseConnection,
        owner_id: Uuid,
    ) -> Result<Vec<rag_embedding_spaces::Model>, ServiceError> {
        EmbeddingSpaces::find()
            .filter(rag_embedding_spaces::Column::OwnerId.eq(owner_id))
            .order_by_asc(rag_embedding_spaces::Column::CreatedAt)
            .all(db)
            .await
            .map_err(ServiceError::db)
    }

    pub async fn get_by_id(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
    ) -> Result<Option<rag_embedding_spaces::Model>, ServiceError> {
        EmbeddingSpaces::find()
            .filter(rag_embedding_spaces::Column::OwnerId.eq(owner_id))
            .filter(rag_embedding_spaces::Column::Id.eq(id))
            .one(db)
            .await
            .map_err(ServiceError::db)
    }

    pub async fn create(
        db: &DatabaseConnection,
        owner_id: Uuid,
        dto: &RagEmbeddingSpaceDto,
    ) -> Result<rag_embedding_spaces::Model, ServiceError> {
        let now = Utc::now().into();
        let model = rag_embedding_spaces::ActiveModel {
            id: ActiveValue::NotSet,
            owner_id: ActiveValue::Set(owner_id),
            provider_config_id: ActiveValue::Set(dto.provider_config_id),
            provider: ActiveValue::Set(dto.provider.trim().to_ascii_lowercase()),
            model: ActiveValue::Set(dto.model.trim().to_string()),
            dimensions: ActiveValue::Set(dto.dimensions),
            distance_metric: ActiveValue::Set(
                dto.distance_metric
                    .clone()
                    .unwrap_or_else(|| "cosine".to_string()),
            ),
            version: ActiveValue::Set(dto.version.clone().unwrap_or_else(|| "v1".to_string())),
            is_active: ActiveValue::Set(dto.is_active.unwrap_or(true)),
            created_at: ActiveValue::Set(now),
            updated_at: ActiveValue::Set(now),
        };

        model.insert(db).await.map_err(|err| {
            let text = err.to_string().to_ascii_lowercase();
            if text.contains("unique") || text.contains("duplicate key") {
                ServiceError::Conflict(
                    "Embedding space dengan provider/model/dimensi/versi yang sama sudah ada"
                        .to_string(),
                )
            } else {
                ServiceError::db(err)
            }
        })
    }

    pub async fn delete(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
    ) -> Result<u64, ServiceError> {
        let result = EmbeddingSpaces::delete_many()
            .filter(rag_embedding_spaces::Column::OwnerId.eq(owner_id))
            .filter(rag_embedding_spaces::Column::Id.eq(id))
            .exec(db)
            .await
            .map_err(ServiceError::db)?;
        Ok(result.rows_affected)
    }

    pub async fn is_used_by_collection(
        db: &DatabaseConnection,
        owner_id: Uuid,
        space_id: Uuid,
    ) -> Result<bool, ServiceError> {
        Ok(entity::rag_collections::Entity::find()
            .filter(entity::rag_collections::Column::OwnerId.eq(owner_id))
            .filter(entity::rag_collections::Column::EmbeddingSpaceId.eq(space_id))
            .one(db)
            .await
            .map_err(ServiceError::db)?
            .is_some())
    }

    /// Hubungkan embedding space ke provider config (tanpa mengubah field lain).
    pub async fn set_provider_config(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
        provider_config_id: Uuid,
    ) -> Result<u64, ServiceError> {
        let Some(space) = Self::get_by_id(db, owner_id, id).await? else {
            return Ok(0);
        };
        let mut active: rag_embedding_spaces::ActiveModel = space.into();
        active.provider_config_id = ActiveValue::Set(Some(provider_config_id));
        active.updated_at = ActiveValue::Set(Utc::now().into());
        active.update(db).await.map_err(ServiceError::db)?;
        Ok(1)
    }

    /// Apakah ada embedding space tenant yang merujuk provider config ini.
    pub async fn is_used_by_provider_config(
        db: &DatabaseConnection,
        owner_id: Uuid,
        provider_config_id: Uuid,
    ) -> Result<bool, ServiceError> {
        Ok(EmbeddingSpaces::find()
            .filter(rag_embedding_spaces::Column::OwnerId.eq(owner_id))
            .filter(rag_embedding_spaces::Column::ProviderConfigId.eq(provider_config_id))
            .one(db)
            .await
            .map_err(ServiceError::db)?
            .is_some())
    }
}
