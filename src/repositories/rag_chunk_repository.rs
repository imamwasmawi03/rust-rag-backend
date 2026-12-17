use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend,
    EntityTrait, PaginatorTrait, QueryFilter, Statement,
};
use uuid::Uuid;

use entity::rag_chunks::{self, Entity as Chunks};

use crate::services::chunking::Chunk;
use crate::services::error::ServiceError;

/// Chunk baru yang akan disimpan (belum punya vektor — vektor diisi Phase 6).
#[derive(Debug, Clone)]
pub struct NewChunk {
    pub owner_id: Uuid,
    pub collection_id: Uuid,
    pub document_id: Uuid,
    pub embedding_space_id: Uuid,
    pub chunk_index: i32,
    pub content: String,
    pub token_count: i32,
    pub page_number: Option<i32>,
    pub metadata: serde_json::Value,
}

pub struct RagChunkRepository;

impl RagChunkRepository {
    pub async fn count_by_document(
        db: &DatabaseConnection,
        owner_id: Uuid,
        document_id: Uuid,
    ) -> Result<i64, ServiceError> {
        let count = Chunks::find()
            .filter(rag_chunks::Column::OwnerId.eq(owner_id))
            .filter(rag_chunks::Column::DocumentId.eq(document_id))
            .count(db)
            .await
            .map_err(ServiceError::db)?;
        Ok(count as i64)
    }

    pub async fn count_by_collection(
        db: &DatabaseConnection,
        owner_id: Uuid,
        collection_id: Uuid,
    ) -> Result<i64, ServiceError> {
        let count = Chunks::find()
            .filter(rag_chunks::Column::OwnerId.eq(owner_id))
            .filter(rag_chunks::Column::CollectionId.eq(collection_id))
            .count(db)
            .await
            .map_err(ServiceError::db)?;
        Ok(count as i64)
    }

    /// Hapus seluruh chunk dokumen (dan vektor lewat FK cascade) lalu simpan
    /// chunk hasil chunking terbaru dalam satu transaksi.
    pub async fn replace_for_document(
        db: &DatabaseConnection,
        owner_id: Uuid,
        document_id: Uuid,
        chunks: &[NewChunk],
    ) -> Result<usize, ServiceError> {
        use sea_orm::TransactionTrait;
        let txn = db.begin().await.map_err(ServiceError::db)?;

        // Vektor (Phase 6) punya FK ON DELETE CASCADE ke rag_chunks sehingga
        // menghapus chunk otomatis membersihkan baris vektor terkait.
        Chunks::delete_many()
            .filter(rag_chunks::Column::OwnerId.eq(owner_id))
            .filter(rag_chunks::Column::DocumentId.eq(document_id))
            .exec(&txn)
            .await
            .map_err(ServiceError::db)?;

        let now = Utc::now().into();
        for chunk in chunks {
            let active = rag_chunks::ActiveModel {
                id: ActiveValue::NotSet,
                owner_id: ActiveValue::Set(chunk.owner_id),
                collection_id: ActiveValue::Set(chunk.collection_id),
                document_id: ActiveValue::Set(chunk.document_id),
                embedding_space_id: ActiveValue::Set(chunk.embedding_space_id),
                chunk_index: ActiveValue::Set(chunk.chunk_index),
                content: ActiveValue::Set(chunk.content.clone()),
                token_count: ActiveValue::Set(chunk.token_count),
                page_number: ActiveValue::Set(chunk.page_number),
                metadata: ActiveValue::Set(chunk.metadata.clone()),
                created_at: ActiveValue::Set(now),
            };
            active.insert(&txn).await.map_err(ServiceError::db)?;
        }

        txn.commit().await.map_err(ServiceError::db)?;
        Ok(chunks.len())
    }

    pub fn from_chunk(
        base: &NewChunk,
        chunk: &Chunk,
        extra_metadata: serde_json::Value,
    ) -> NewChunk {
        NewChunk {
            owner_id: base.owner_id,
            collection_id: base.collection_id,
            document_id: base.document_id,
            embedding_space_id: base.embedding_space_id,
            chunk_index: chunk.chunk_index,
            content: chunk.content.clone(),
            token_count: chunk.token_count,
            page_number: chunk.page_number,
            metadata: extra_metadata,
        }
    }

    pub async fn list_by_document(
        db: &DatabaseConnection,
        owner_id: Uuid,
        document_id: Uuid,
    ) -> Result<Vec<rag_chunks::Model>, ServiceError> {
        use sea_orm::QueryOrder;
        Chunks::find()
            .filter(rag_chunks::Column::OwnerId.eq(owner_id))
            .filter(rag_chunks::Column::DocumentId.eq(document_id))
            .order_by_asc(rag_chunks::Column::ChunkIndex)
            .all(db)
            .await
            .map_err(ServiceError::db)
    }

    /// Ambil chunk milik tenant berdasarkan daftar id (dipakai retrieval
    /// untuk hydrate hasil RRF / rerank). Urutan tidak dijamin.
    pub async fn list_by_ids(
        db: &DatabaseConnection,
        owner_id: Uuid,
        ids: &[Uuid],
    ) -> Result<Vec<rag_chunks::Model>, ServiceError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        Chunks::find()
            .filter(rag_chunks::Column::OwnerId.eq(owner_id))
            .filter(rag_chunks::Column::Id.is_in(ids.iter().copied()))
            .all(db)
            .await
            .map_err(ServiceError::db)
    }

    pub async fn delete_for_document(
        db: &DatabaseConnection,
        owner_id: Uuid,
        document_id: Uuid,
    ) -> Result<u64, ServiceError> {
        let result = Chunks::delete_many()
            .filter(rag_chunks::Column::OwnerId.eq(owner_id))
            .filter(rag_chunks::Column::DocumentId.eq(document_id))
            .exec(db)
            .await
            .map_err(ServiceError::db)?;
        Ok(result.rows_affected)
    }

    /// Eksekusi SQL mentah terparameter (dipakai Phase 6 untuk insert vektor).
    pub async fn execute_raw(
        db: &DatabaseConnection,
        sql: &str,
        values: Vec<sea_orm::Value>,
    ) -> Result<u64, ServiceError> {
        let stmt = Statement::from_sql_and_values(DbBackend::Postgres, sql, values);
        let result = db.execute_raw(stmt).await.map_err(ServiceError::db)?;
        Ok(result.rows_affected())
    }
}
