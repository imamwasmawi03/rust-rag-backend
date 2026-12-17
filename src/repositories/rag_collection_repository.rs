use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait,
    QueryFilter, QueryOrder,
};
use uuid::Uuid;

use entity::rag_collections::{self, Entity as Collections};

use crate::services::error::ServiceError;

pub struct RagCollectionRepository;

impl RagCollectionRepository {
    #[allow(clippy::too_many_arguments)]
    pub async fn create_collection(
        db: &DatabaseConnection,
        owner_id: Uuid,
        embedding_space_id: Uuid,
        llm_provider_config_id: Option<Uuid>,
        name: &str,
        slug: &str,
        description: Option<&str>,
        chunk_size: i32,
        chunk_overlap: i32,
        chunk_strategy: &str,
        top_k: i32,
        similarity_threshold: f64,
        semantic_weight: f64,
        keyword_weight: f64,
    ) -> Result<rag_collections::Model, ServiceError> {
        // Nama collection unik per tenant (case-insensitive). Cek dilakukan
        // eksplisit karena index unik hanya pada `slug`.
        let duplicate = Collections::find()
            .filter(rag_collections::Column::OwnerId.eq(owner_id))
            .filter(rag_collections::Column::Name.eq(name))
            .one(db)
            .await
            .map_err(ServiceError::db)?;
        if duplicate.is_some() {
            return Err(ServiceError::Conflict(
                "Collection dengan nama yang sama sudah ada".to_string(),
            ));
        }

        let now = Utc::now().into();
        let model = rag_collections::ActiveModel {
            id: ActiveValue::NotSet,
            owner_id: ActiveValue::Set(owner_id),
            embedding_space_id: ActiveValue::Set(embedding_space_id),
            llm_provider_config_id: ActiveValue::Set(llm_provider_config_id),
            name: ActiveValue::Set(name.to_string()),
            slug: ActiveValue::Set(slug.to_string()),
            description: ActiveValue::Set(description.map(|value| value.to_string())),
            status: ActiveValue::Set("ACTIVE".to_string()),
            chunk_size: ActiveValue::Set(chunk_size),
            chunk_overlap: ActiveValue::Set(chunk_overlap),
            chunk_strategy: ActiveValue::Set(chunk_strategy.to_string()),
            top_k: ActiveValue::Set(top_k),
            similarity_threshold: ActiveValue::Set(similarity_threshold),
            semantic_weight: ActiveValue::Set(semantic_weight),
            keyword_weight: ActiveValue::Set(keyword_weight),
            metadata: ActiveValue::Set(serde_json::json!({})),
            created_at: ActiveValue::Set(now),
            updated_at: ActiveValue::Set(now),
        };

        model.insert(db).await.map_err(|err| {
            let text = err.to_string().to_ascii_lowercase();
            if text.contains("unique") || text.contains("duplicate key") {
                ServiceError::Conflict("Collection dengan nama yang sama sudah ada".to_string())
            } else {
                ServiceError::db(err)
            }
        })
    }

    pub async fn get_by_id(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
    ) -> Result<Option<rag_collections::Model>, ServiceError> {
        Collections::find()
            .filter(rag_collections::Column::OwnerId.eq(owner_id))
            .filter(rag_collections::Column::Id.eq(id))
            .one(db)
            .await
            .map_err(ServiceError::db)
    }

    pub async fn get_all(
        db: &DatabaseConnection,
        owner_id: Uuid,
        search: Option<&str>,
        status: Option<&str>,
        limit: u64,
        offset: u64,
    ) -> Result<(Vec<rag_collections::Model>, u64), ServiceError> {
        let mut query = Collections::find().filter(rag_collections::Column::OwnerId.eq(owner_id));

        if let Some(search) = search.filter(|value| !value.trim().is_empty()) {
            query = query.filter(rag_collections::Column::Name.contains(search.trim()));
        }
        if let Some(status) = status.filter(|value| !value.trim().is_empty()) {
            query = query.filter(rag_collections::Column::Status.eq(status.trim()));
        }

        let paginator = query
            .order_by_desc(rag_collections::Column::UpdatedAt)
            .paginate(db, limit.max(1));
        let total = paginator.num_items().await.map_err(ServiceError::db)?;
        let page = (offset / limit.max(1)) + 1;
        let items = paginator
            .fetch_page(page - 1)
            .await
            .map_err(ServiceError::db)?;

        Ok((items, total))
    }

    pub async fn list_active(
        db: &DatabaseConnection,
        owner_id: Uuid,
    ) -> Result<Vec<rag_collections::Model>, ServiceError> {
        Collections::find()
            .filter(rag_collections::Column::OwnerId.eq(owner_id))
            .filter(rag_collections::Column::Status.eq("ACTIVE"))
            .order_by_asc(rag_collections::Column::CreatedAt)
            .all(db)
            .await
            .map_err(ServiceError::db)
    }

    pub async fn update_collection(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
        changes: rag_collections::ActiveModel,
    ) -> Result<Option<rag_collections::Model>, ServiceError> {
        let Some(existing) = Self::get_by_id(db, owner_id, id).await? else {
            return Ok(None);
        };
        let mut active: rag_collections::ActiveModel = existing.into();
        macro_rules! apply {
            ($field:ident) => {
                if let ActiveValue::Set(value) = changes.$field {
                    active.$field = ActiveValue::Set(value);
                }
            };
        }
        apply!(name);
        apply!(slug);
        apply!(description);
        apply!(status);
        apply!(llm_provider_config_id);
        apply!(chunk_size);
        apply!(chunk_overlap);
        apply!(chunk_strategy);
        apply!(top_k);
        apply!(similarity_threshold);
        apply!(semantic_weight);
        apply!(keyword_weight);
        active.updated_at = ActiveValue::Set(Utc::now().into());
        let updated = active.update(db).await.map_err(|err| {
            let text = err.to_string().to_ascii_lowercase();
            if text.contains("unique") || text.contains("duplicate key") {
                ServiceError::Conflict("Collection dengan nama yang sama sudah ada".to_string())
            } else {
                ServiceError::db(err)
            }
        })?;
        Ok(Some(updated))
    }

    pub async fn delete_collection(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
    ) -> Result<u64, ServiceError> {
        let result = Collections::delete_many()
            .filter(rag_collections::Column::OwnerId.eq(owner_id))
            .filter(rag_collections::Column::Id.eq(id))
            .exec(db)
            .await
            .map_err(ServiceError::db)?;
        Ok(result.rows_affected)
    }

    /// Jumlah dokumen per collection (dipakai untuk output collection).
    pub async fn count_documents(
        db: &DatabaseConnection,
        owner_id: Uuid,
        collection_id: Uuid,
    ) -> Result<i64, ServiceError> {
        let count = entity::rag_documents::Entity::find()
            .filter(entity::rag_documents::Column::OwnerId.eq(owner_id))
            .filter(entity::rag_documents::Column::CollectionId.eq(collection_id))
            .count(db)
            .await
            .map_err(ServiceError::db)?;
        Ok(count as i64)
    }
}
