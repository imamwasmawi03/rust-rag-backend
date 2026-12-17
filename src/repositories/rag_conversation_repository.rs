use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder,
};
use uuid::Uuid;

use entity::rag_conversations::{self, Entity as Conversations};
use entity::rag_messages::{self, Entity as Messages};

use crate::services::error::ServiceError;

pub struct RagConversationRepository;

impl RagConversationRepository {
    pub async fn create_conversation(
        db: &DatabaseConnection,
        owner_id: Uuid,
        collection_id: Option<Uuid>,
        llm_provider_config_id: Option<Uuid>,
        title: Option<&str>,
        model: Option<&str>,
    ) -> Result<rag_conversations::Model, ServiceError> {
        let now = chrono::Utc::now().into();
        let model = rag_conversations::ActiveModel {
            id: sea_orm::ActiveValue::NotSet,
            owner_id: sea_orm::ActiveValue::Set(owner_id),
            collection_id: sea_orm::ActiveValue::Set(collection_id),
            llm_provider_config_id: sea_orm::ActiveValue::Set(llm_provider_config_id),
            title: sea_orm::ActiveValue::Set(title.map(|value| value.chars().take(300).collect())),
            model: sea_orm::ActiveValue::Set(model.map(|value| value.to_string())),
            metadata: sea_orm::ActiveValue::Set(serde_json::json!({})),
            created_at: sea_orm::ActiveValue::Set(now),
            updated_at: sea_orm::ActiveValue::Set(now),
        };
        model.insert(db).await.map_err(ServiceError::db)
    }

    pub async fn get_conversation(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
    ) -> Result<Option<rag_conversations::Model>, ServiceError> {
        Conversations::find()
            .filter(rag_conversations::Column::OwnerId.eq(owner_id))
            .filter(rag_conversations::Column::Id.eq(id))
            .one(db)
            .await
            .map_err(ServiceError::db)
    }

    pub async fn get_conversations(
        db: &DatabaseConnection,
        owner_id: Uuid,
        limit: u64,
        offset: u64,
    ) -> Result<(Vec<rag_conversations::Model>, u64), ServiceError> {
        let paginator = Conversations::find()
            .filter(rag_conversations::Column::OwnerId.eq(owner_id))
            .order_by_desc(rag_conversations::Column::UpdatedAt)
            .paginate(db, limit.max(1));
        let total = paginator.num_items().await.map_err(ServiceError::db)?;
        let page = (offset / limit.max(1)) + 1;
        let items = paginator
            .fetch_page(page - 1)
            .await
            .map_err(ServiceError::db)?;
        Ok((items, total))
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn save_message(
        db: &DatabaseConnection,
        owner_id: Uuid,
        conversation_id: Uuid,
        role: &str,
        content: &str,
        citations: serde_json::Value,
        prompt_tokens: i32,
        completion_tokens: i32,
    ) -> Result<rag_messages::Model, ServiceError> {
        let model = rag_messages::ActiveModel {
            id: sea_orm::ActiveValue::NotSet,
            owner_id: sea_orm::ActiveValue::Set(owner_id),
            conversation_id: sea_orm::ActiveValue::Set(conversation_id),
            role: sea_orm::ActiveValue::Set(role.to_string()),
            content: sea_orm::ActiveValue::Set(content.to_string()),
            citations: sea_orm::ActiveValue::Set(citations),
            prompt_tokens: sea_orm::ActiveValue::Set(prompt_tokens),
            completion_tokens: sea_orm::ActiveValue::Set(completion_tokens),
            created_at: sea_orm::ActiveValue::Set(chrono::Utc::now().into()),
        };
        let saved = model.insert(db).await.map_err(ServiceError::db)?;

        // Sentuh `updated_at` conversation agar urutan daftar mengikuti
        // aktivitas terakhir.
        if let Some(conv) = Self::get_conversation(db, owner_id, conversation_id).await? {
            let mut active: rag_conversations::ActiveModel = conv.into();
            active.updated_at = sea_orm::ActiveValue::Set(chrono::Utc::now().into());
            let _ = active.update(db).await;
        }

        Ok(saved)
    }

    pub async fn get_messages(
        db: &DatabaseConnection,
        owner_id: Uuid,
        conversation_id: Uuid,
        limit: u64,
        offset: u64,
    ) -> Result<(Vec<rag_messages::Model>, u64), ServiceError> {
        let paginator = Messages::find()
            .filter(rag_messages::Column::OwnerId.eq(owner_id))
            .filter(rag_messages::Column::ConversationId.eq(conversation_id))
            .order_by_asc(rag_messages::Column::CreatedAt)
            .paginate(db, limit.max(1));
        let total = paginator.num_items().await.map_err(ServiceError::db)?;
        let page = (offset / limit.max(1)) + 1;
        let items = paginator
            .fetch_page(page - 1)
            .await
            .map_err(ServiceError::db)?;
        Ok((items, total))
    }

    pub async fn count_messages(
        db: &DatabaseConnection,
        owner_id: Uuid,
        conversation_id: Uuid,
    ) -> Result<i64, ServiceError> {
        let count = Messages::find()
            .filter(rag_messages::Column::OwnerId.eq(owner_id))
            .filter(rag_messages::Column::ConversationId.eq(conversation_id))
            .count(db)
            .await
            .map_err(ServiceError::db)?;
        Ok(count as i64)
    }

    pub async fn delete_conversation(
        db: &DatabaseConnection,
        owner_id: Uuid,
        id: Uuid,
    ) -> Result<u64, ServiceError> {
        let result = Conversations::delete_many()
            .filter(rag_conversations::Column::OwnerId.eq(owner_id))
            .filter(rag_conversations::Column::Id.eq(id))
            .exec(db)
            .await
            .map_err(ServiceError::db)?;
        Ok(result.rows_affected)
    }
}
