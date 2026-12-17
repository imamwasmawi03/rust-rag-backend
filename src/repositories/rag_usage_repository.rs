use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, DatabaseConnection, EntityTrait, FromQueryResult,
    PaginatorTrait, QueryFilter, QueryOrder,
};
use uuid::Uuid;

use entity::rag_usage_logs::{self, Entity as UsageLogs};

use crate::services::error::ServiceError;

#[derive(Debug, Clone)]
pub struct NewUsageLog {
    pub owner_id: Uuid,
    pub collection_id: Option<Uuid>,
    pub conversation_id: Option<Uuid>,
    pub operation: String,
    pub provider: String,
    pub model: String,
    pub prompt_tokens: i32,
    pub completion_tokens: i32,
    pub embedding_tokens: i32,
    pub vector_count: i32,
    pub latency_ms: i32,
    pub status: String,
    pub metadata: serde_json::Value,
}

pub struct RagUsageRepository;

impl RagUsageRepository {
    pub async fn record_usage(
        db: &DatabaseConnection,
        entry: NewUsageLog,
    ) -> Result<rag_usage_logs::Model, ServiceError> {
        let model = rag_usage_logs::ActiveModel {
            id: ActiveValue::NotSet,
            owner_id: ActiveValue::Set(entry.owner_id),
            collection_id: ActiveValue::Set(entry.collection_id),
            conversation_id: ActiveValue::Set(entry.conversation_id),
            operation: ActiveValue::Set(entry.operation),
            provider: ActiveValue::Set(entry.provider),
            model: ActiveValue::Set(entry.model),
            prompt_tokens: ActiveValue::Set(entry.prompt_tokens),
            completion_tokens: ActiveValue::Set(entry.completion_tokens),
            embedding_tokens: ActiveValue::Set(entry.embedding_tokens),
            vector_count: ActiveValue::Set(entry.vector_count),
            latency_ms: ActiveValue::Set(entry.latency_ms),
            status: ActiveValue::Set(entry.status),
            metadata: ActiveValue::Set(entry.metadata),
            created_at: ActiveValue::Set(chrono::Utc::now().into()),
        };
        model.insert(db).await.map_err(ServiceError::db)
    }

    pub async fn get_usage(
        db: &DatabaseConnection,
        owner_id: Uuid,
        operation: Option<&str>,
        collection_id: Option<Uuid>,
        limit: u64,
        offset: u64,
    ) -> Result<(Vec<rag_usage_logs::Model>, u64), ServiceError> {
        let mut query = UsageLogs::find().filter(rag_usage_logs::Column::OwnerId.eq(owner_id));

        if let Some(operation) = operation.filter(|value| !value.trim().is_empty()) {
            query = query.filter(rag_usage_logs::Column::Operation.eq(operation.trim()));
        }
        if let Some(collection_id) = collection_id {
            query = query.filter(rag_usage_logs::Column::CollectionId.eq(collection_id));
        }

        let paginator = query
            .order_by_desc(rag_usage_logs::Column::CreatedAt)
            .paginate(db, limit.max(1));
        let total = paginator.num_items().await.map_err(ServiceError::db)?;
        let page = (offset / limit.max(1)) + 1;
        let items = paginator
            .fetch_page(page - 1)
            .await
            .map_err(ServiceError::db)?;
        Ok((items, total))
    }

    /// Agregasi usage tenant sejak `since`.
    pub async fn get_usage_summary(
        db: &DatabaseConnection,
        owner_id: Uuid,
        since: chrono::DateTime<chrono::Utc>,
        until: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<UsageAggregateRow>, ServiceError> {
        let sql = r#"
            SELECT operation,
                   COUNT(*)::bigint AS requests,
                   COALESCE(SUM(prompt_tokens), 0)::bigint AS prompt_tokens,
                   COALESCE(SUM(completion_tokens), 0)::bigint AS completion_tokens,
                   COALESCE(SUM(embedding_tokens), 0)::bigint AS embedding_tokens,
                   COALESCE(SUM(vector_count), 0)::bigint AS vector_count,
                   COALESCE(AVG(latency_ms), 0)::double precision AS avg_latency_ms
            FROM rag_usage_logs
            WHERE owner_id = $1 AND created_at >= $2 AND created_at <= $3
            GROUP BY operation
            ORDER BY operation
        "#;

        let rows = crate::services::common::Db::query_all(
            db,
            sql,
            vec![owner_id.into(), since.into(), until.into()],
        )
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(UsageAggregateRow::from_query_result(&row, "").map_err(ServiceError::db)?);
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, FromQueryResult)]
pub struct UsageAggregateRow {
    pub operation: String,
    pub requests: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub embedding_tokens: i64,
    pub vector_count: i64,
    pub avg_latency_ms: f64,
}
