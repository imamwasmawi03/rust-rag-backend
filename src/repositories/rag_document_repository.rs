use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait,
    QueryFilter, QueryOrder,
};
use uuid::Uuid;

use entity::rag_documents::{self, Entity as Documents};

use crate::services::error::ServiceError;

pub struct RagDocumentRepository;

#[derive(Debug, Clone)]
pub struct NewDocument {
    pub owner_id: Uuid,
    pub collection_id: Uuid,
    pub title: String,
    pub source_type: String,
    pub source_url: Option<String>,
    pub original_filename: Option<String>,
    pub storage_path: Option<String>,
    pub mime_type: Option<String>,
    pub file_size: Option<i64>,
    pub checksum: Option<String>,
    pub metadata: serde_json::Value,
}

impl RagDocumentRepository {
    #[allow(clippy::too_many_arguments)]
    pub async fn create_document(
        db: &DatabaseConnection,
        new_doc: NewDocument,
    ) -> Result<rag_documents::Model, ServiceError> {
        let now = Utc::now().into();
        let model = rag_documents::ActiveModel {
            id: ActiveValue::NotSet,
            owner_id: ActiveValue::Set(new_doc.owner_id),
            collection_id: ActiveValue::Set(new_doc.collection_id),
            title: ActiveValue::Set(new_doc.title),
            source_type: ActiveValue::Set(new_doc.source_type),
            source_url: ActiveValue::Set(new_doc.source_url),
            original_filename: ActiveValue::Set(new_doc.original_filename),
            storage_path: ActiveValue::Set(new_doc.storage_path),
            mime_type: ActiveValue::Set(new_doc.mime_type),
            file_size: ActiveValue::Set(new_doc.file_size),
            checksum: ActiveValue::Set(new_doc.checksum),
            page_count: ActiveValue::Set(None),
            status: ActiveValue::Set("pending".to_string()),
            error_message: ActiveValue::Set(None),
            metadata: ActiveValue::Set(new_doc.metadata),
            created_at: ActiveValue::Set(now),
            updated_at: ActiveValue::Set(now),
        };

        model.insert(db).await.map_err(|err| {
            let text = err.to_string().to_ascii_lowercase();
            if text.contains("duplicate key") || text.contains("unique") {
                ServiceError::Conflict(
                    "Dokumen dengan checksum yang sama sudah ada di collection ini".to_string(),
                )
            } else {
                ServiceError::db(err)
            }
        })
    }

    pub async fn get_by_id(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
    ) -> Result<Option<rag_documents::Model>, ServiceError> {
        Documents::find()
            .filter(rag_documents::Column::OwnerId.eq(owner_id))
            .filter(rag_documents::Column::Id.eq(id))
            .one(db)
            .await
            .map_err(ServiceError::db)
    }

    /// ID dokumen milik tenant. Dipakai worker untuk memastikan kepemilikan.
    pub async fn find_owner_id(
        db: &DatabaseConnection,
        id: Uuid,
    ) -> Result<Option<Uuid>, ServiceError> {
        Ok(Documents::find_by_id(id)
            .one(db)
            .await
            .map_err(ServiceError::db)?
            .map(|doc| doc.owner_id))
    }

    pub async fn get_all(
        db: &DatabaseConnection,
        owner_id: Uuid,
        collection_id: Option<Uuid>,
        search: Option<&str>,
        status: Option<&str>,
        limit: u64,
        offset: u64,
    ) -> Result<(Vec<rag_documents::Model>, u64), ServiceError> {
        let mut query = Documents::find().filter(rag_documents::Column::OwnerId.eq(owner_id));

        if let Some(collection_id) = collection_id {
            query = query.filter(rag_documents::Column::CollectionId.eq(collection_id));
        }
        if let Some(search) = search.filter(|value| !value.trim().is_empty()) {
            query = query.filter(rag_documents::Column::Title.contains(search.trim()));
        }
        if let Some(status) = status.filter(|value| !value.trim().is_empty()) {
            query = query.filter(rag_documents::Column::Status.eq(status.trim()));
        }

        let paginator = query
            .order_by_desc(rag_documents::Column::CreatedAt)
            .paginate(db, limit.max(1));
        let total = paginator.num_items().await.map_err(ServiceError::db)?;
        let page = (offset / limit.max(1)) + 1;
        let items = paginator
            .fetch_page(page - 1)
            .await
            .map_err(ServiceError::db)?;

        Ok((items, total))
    }

    pub async fn update_status(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
        status: &str,
        error_message: Option<&str>,
        page_count: Option<i32>,
    ) -> Result<Option<rag_documents::Model>, ServiceError> {
        let Some(existing) = Self::get_by_id(db, owner_id, id).await? else {
            return Ok(None);
        };
        let mut active: rag_documents::ActiveModel = existing.into();
        active.status = ActiveValue::Set(status.to_string());
        active.error_message = ActiveValue::Set(error_message.map(|value| value.to_string()));
        if page_count.is_some() {
            active.page_count = ActiveValue::Set(page_count);
        }
        active.updated_at = ActiveValue::Set(Utc::now().into());

        Ok(Some(active.update(db).await.map_err(ServiceError::db)?))
    }

    pub async fn delete_document(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
    ) -> Result<u64, ServiceError> {
        let result = Documents::delete_many()
            .filter(rag_documents::Column::OwnerId.eq(owner_id))
            .filter(rag_documents::Column::Id.eq(id))
            .exec(db)
            .await
            .map_err(ServiceError::db)?;
        Ok(result.rows_affected)
    }

    pub async fn update_metadata(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
        metadata: serde_json::Value,
    ) -> Result<Option<rag_documents::Model>, ServiceError> {
        let Some(existing) = Self::get_by_id(db, owner_id, id).await? else {
            return Ok(None);
        };
        let mut active: rag_documents::ActiveModel = existing.into();
        active.metadata = ActiveValue::Set(metadata);
        active.updated_at = ActiveValue::Set(Utc::now().into());
        Ok(Some(active.update(db).await.map_err(ServiceError::db)?))
    }
}
