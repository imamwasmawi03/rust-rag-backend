use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue, ConnectionTrait, DatabaseConnection, DbBackend, DbErr,
    Statement, TransactionTrait,
};
use uuid::Uuid;

use crate::dtos::dto_app_state::AppState;
use crate::services::error::ServiceError;

/// Helper akses database RAG. Semua operasi RAG menerima `owner_id` (tenant)
/// yang berasal dari `AuthUser::tenant_id()` â€” tidak pernah dari payload.
pub struct Db;

impl Db {
    pub fn error(err: DbErr) -> ServiceError {
        ServiceError::db(err)
    }

    /// Pembungkus transaksi. Dipakai ketika beberapa operasi harus atomik.
    pub async fn transaction(
        db: &DatabaseConnection,
    ) -> Result<sea_orm::DatabaseTransaction, ServiceError> {
        db.begin().await.map_err(ServiceError::db)
    }

    /// Jalankan statement SQL terparameter.
    pub async fn execute<C: ConnectionTrait>(
        conn: &C,
        sql: &str,
        values: Vec<sea_orm::Value>,
    ) -> Result<sea_orm::ExecResult, ServiceError> {
        let stmt = Statement::from_sql_and_values(DbBackend::Postgres, sql.to_string(), values);
        conn.execute_raw(stmt).await.map_err(ServiceError::db)
    }

    /// Jalankan query yang menghasilkan maksimal satu baris.
    pub async fn query_one<C: ConnectionTrait>(
        conn: &C,
        sql: &str,
        values: Vec<sea_orm::Value>,
    ) -> Result<Option<sea_orm::QueryResult>, ServiceError> {
        let stmt = Statement::from_sql_and_values(DbBackend::Postgres, sql.to_string(), values);
        conn.query_one_raw(stmt).await.map_err(ServiceError::db)
    }

    /// Jalankan query yang menghasilkan banyak baris.
    pub async fn query_all<C: ConnectionTrait>(
        conn: &C,
        sql: &str,
        values: Vec<sea_orm::Value>,
    ) -> Result<Vec<sea_orm::QueryResult>, ServiceError> {
        let stmt = Statement::from_sql_and_values(DbBackend::Postgres, sql.to_string(), values);
        conn.query_all_raw(stmt).await.map_err(ServiceError::db)
    }
}

/// Catat aktivitas mutasi/sensitif ke `rag_audit_logs`.
pub async fn record_audit(
    db: &DatabaseConnection,
    owner_id: Uuid,
    actor_id: Option<Uuid>,
    action: &str,
    resource_type: &str,
    resource_id: Option<Uuid>,
    metadata: serde_json::Value,
) -> Result<(), ServiceError> {
    let model = entity::rag_audit_logs::ActiveModel {
        id: ActiveValue::NotSet,
        owner_id: ActiveValue::Set(owner_id),
        actor_id: ActiveValue::Set(actor_id),
        action: ActiveValue::Set(action.to_string()),
        resource_type: ActiveValue::Set(resource_type.to_string()),
        resource_id: ActiveValue::Set(resource_id),
        ip_address: ActiveValue::NotSet,
        user_agent: ActiveValue::NotSet,
        metadata: ActiveValue::Set(metadata),
        created_at: ActiveValue::Set(Utc::now().into()),
    };
    model.insert(db).await.map_err(ServiceError::db)?;
    Ok(())
}

/// Coba catat audit tanpa menggagalkan operasi utama (audit best-effort
/// untuk operasi yang sudah sukses dijalankan).
pub async fn try_audit(
    state: &AppState,
    owner_id: Uuid,
    actor_id: Option<Uuid>,
    action: &str,
    resource_type: &str,
    resource_id: Option<Uuid>,
    metadata: serde_json::Value,
) {
    if let Err(err) = record_audit(
        &state.db,
        owner_id,
        actor_id,
        action,
        resource_type,
        resource_id,
        metadata,
    )
    .await
    {
        tracing::error!("[audit] gagal mencatat audit {action}: {}", err);
    }
}
