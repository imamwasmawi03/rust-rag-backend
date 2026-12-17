use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend,
    EntityTrait, FromQueryResult, QueryFilter, QueryOrder, Statement,
};
use uuid::Uuid;

use entity::rag_indexing_jobs::{self, Entity as IndexingJobs};

use crate::services::error::ServiceError;

pub struct RagJobRepository;

impl RagJobRepository {
    /// Buat job indexing baru untuk dokumen. Mengembalikan job yang sudah ada
    /// (pending/processing/retrying) jika dokumen masih dalam antrean.
    pub async fn enqueue(
        db: &DatabaseConnection,
        owner_id: Uuid,
        document_id: Uuid,
        max_attempts: i32,
    ) -> Result<rag_indexing_jobs::Model, ServiceError> {
        let existing = IndexingJobs::find()
            .filter(rag_indexing_jobs::Column::OwnerId.eq(owner_id))
            .filter(rag_indexing_jobs::Column::DocumentId.eq(document_id))
            .filter(rag_indexing_jobs::Column::Status.is_in(["pending", "processing", "retrying"]))
            .one(db)
            .await
            .map_err(ServiceError::db)?;

        if let Some(existing) = existing {
            return Ok(existing);
        }

        let now = Utc::now().into();
        let model = rag_indexing_jobs::ActiveModel {
            id: ActiveValue::NotSet,
            owner_id: ActiveValue::Set(owner_id),
            document_id: ActiveValue::Set(document_id),
            status: ActiveValue::Set("pending".to_string()),
            attempts: ActiveValue::Set(0),
            max_attempts: ActiveValue::Set(max_attempts.max(1)),
            run_after: ActiveValue::Set(now),
            locked_at: ActiveValue::Set(None),
            locked_by: ActiveValue::Set(None),
            last_error: ActiveValue::Set(None),
            created_at: ActiveValue::Set(now),
            updated_at: ActiveValue::Set(now),
        };

        model.insert(db).await.map_err(|err| {
            let text = err.to_string().to_ascii_lowercase();
            if text.contains("duplicate key") || text.contains("unique") {
                ServiceError::Conflict("Job indexing aktif untuk dokumen ini sudah ada".to_string())
            } else {
                ServiceError::db(err)
            }
        })
    }

    /// Ambil & kunci sejumlah job siap jalan dengan `FOR UPDATE SKIP LOCKED`
    /// sehingga dua worker tidak memproses job yang sama.
    ///
    /// Job yang terkunci lebih lama dari `lock_secs` dianggap worker mati dan
    /// boleh diklaim ulang.
    pub async fn claim_batch(
        db: &DatabaseConnection,
        worker_id: &str,
        batch: i64,
        lock_secs: i64,
    ) -> Result<Vec<rag_indexing_jobs::Model>, ServiceError> {
        let stale_before = Utc::now() - chrono::Duration::seconds(lock_secs.max(30));
        let sql = r#"
            WITH candidate AS (
                SELECT id
                FROM rag_indexing_jobs
                WHERE (
                    (status IN ('pending', 'retrying') AND run_after <= now())
                    OR (status = 'processing' AND locked_at IS NOT NULL AND locked_at < $1)
                )
                ORDER BY run_after ASC, created_at ASC
                LIMIT $2
                FOR UPDATE SKIP LOCKED
            )
            UPDATE rag_indexing_jobs j
            SET status = 'processing',
                locked_at = now(),
                locked_by = $3,
                attempts = j.attempts + 1,
                updated_at = now()
            FROM candidate c
            WHERE j.id = c.id
            RETURNING j.*
        "#;

        let rows = crate::services::common::Db::query_all(
            db,
            sql,
            vec![
                stale_before.into(),
                (batch.max(1)).into(),
                worker_id.to_string().into(),
            ],
        )
        .await?;

        let mut jobs = Vec::with_capacity(rows.len());
        for row in rows {
            let model = <rag_indexing_jobs::Model as FromQueryResult>::from_query_result(&row, "")
                .map_err(ServiceError::db)?;
            jobs.push(model);
        }
        Ok(jobs)
    }

    /// Seperti `claim_batch`, tetapi hanya untuk job milik tenant tertentu
    /// (`owner_id`). Dipakai test integrasi agar worker yang dijalankan
    /// paralel tidak saling mengklaim job tes lain, dan berguna untuk
    /// pemrosesan per-tenant.
    pub async fn claim_batch_for_owner(
        db: &DatabaseConnection,
        worker_id: &str,
        batch: i64,
        lock_secs: i64,
        owner_id: Uuid,
    ) -> Result<Vec<rag_indexing_jobs::Model>, ServiceError> {
        let stale_before = Utc::now() - chrono::Duration::seconds(lock_secs.max(30));
        let sql = r#"
            WITH candidate AS (
                SELECT j.id
                FROM rag_indexing_jobs j
                JOIN rag_documents d ON d.id = j.document_id
                WHERE d.owner_id = $4
                  AND (
                    (j.status IN ('pending', 'retrying') AND j.run_after <= now())
                    OR (j.status = 'processing' AND j.locked_at IS NOT NULL AND j.locked_at < $1)
                  )
                ORDER BY j.run_after ASC, j.created_at ASC
                LIMIT $2
                FOR UPDATE OF j SKIP LOCKED
            )
            UPDATE rag_indexing_jobs j
            SET status = 'processing',
                locked_at = now(),
                locked_by = $3,
                attempts = j.attempts + 1,
                updated_at = now()
            FROM candidate c
            WHERE j.id = c.id
            RETURNING j.*
        "#;

        let rows = crate::services::common::Db::query_all(
            db,
            sql,
            vec![
                stale_before.into(),
                (batch.max(1)).into(),
                worker_id.to_string().into(),
                owner_id.into(),
            ],
        )
        .await?;

        let mut jobs = Vec::with_capacity(rows.len());
        for row in rows {
            let model = <rag_indexing_jobs::Model as FromQueryResult>::from_query_result(&row, "")
                .map_err(ServiceError::db)?;
            jobs.push(model);
        }
        Ok(jobs)
    }
    pub async fn mark_completed(db: &DatabaseConnection, job_id: Uuid) -> Result<(), ServiceError> {
        let stmt = Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE rag_indexing_jobs SET status = 'completed', locked_at = NULL, \
             locked_by = NULL, last_error = NULL, updated_at = now() WHERE id = $1",
            vec![job_id.into()],
        );
        db.execute_raw(stmt).await.map_err(ServiceError::db)?;
        Ok(())
    }

    /// Tandai job gagal. Bila `run_after` diisi → status `retrying` dengan
    /// jadwal backoff eksponensial; selain itu → `failed`.
    pub async fn mark_failed(
        db: &DatabaseConnection,
        job_id: Uuid,
        error: &str,
        retry: bool,
        run_after: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(), ServiceError> {
        let status = if retry { "retrying" } else { "failed" };
        let stmt = Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE rag_indexing_jobs SET status = $2, locked_at = NULL, locked_by = NULL, \
             last_error = $3, run_after = COALESCE($4, run_after), updated_at = now() \
             WHERE id = $1",
            vec![
                job_id.into(),
                status.into(),
                error.chars().take(2000).collect::<String>().into(),
                run_after.into(),
            ],
        );
        db.execute_raw(stmt).await.map_err(ServiceError::db)?;
        Ok(())
    }

    /// Batalkan job aktif (pending/retrying) sebuah dokumen.
    pub async fn cancel_for_document(
        db: &DatabaseConnection,
        owner_id: Uuid,
        document_id: Uuid,
    ) -> Result<u64, ServiceError> {
        let result = IndexingJobs::delete_many()
            .filter(rag_indexing_jobs::Column::OwnerId.eq(owner_id))
            .filter(rag_indexing_jobs::Column::DocumentId.eq(document_id))
            .filter(rag_indexing_jobs::Column::Status.is_in(["pending", "retrying"]))
            .exec(db)
            .await
            .map_err(ServiceError::db)?;
        Ok(result.rows_affected)
    }

    pub async fn list_for_document(
        db: &DatabaseConnection,
        owner_id: Uuid,
        document_id: Uuid,
    ) -> Result<Vec<rag_indexing_jobs::Model>, ServiceError> {
        IndexingJobs::find()
            .filter(rag_indexing_jobs::Column::OwnerId.eq(owner_id))
            .filter(rag_indexing_jobs::Column::DocumentId.eq(document_id))
            .order_by_desc(rag_indexing_jobs::Column::CreatedAt)
            .all(db)
            .await
            .map_err(ServiceError::db)
    }
}
