//! Akses tabel vektor pgvector `rag_chunk_vectors_<dim>`.
//!
//! Nama tabel tidak pernah berasal dari input pengguna: hanya dibentuk dari
//! allowlist statis `dimensions::vector_table_for_dimension`.
//!
//! Vektor dikirim sebagai literal teks `[x,y,z]` yang di-cast `::vector` di
//! SQL terparameter (tidak ada interpolasi nilai ke string SQL).

use sea_orm::{ConnectionTrait, DbBackend, Statement};
use uuid::Uuid;

use crate::services::dimensions::vector_table_for_dimension;
use crate::services::error::ServiceError;

/// Satu chunk dengan kemiripan semantik (1 - cosine distance).
#[derive(Debug, Clone)]
pub struct VectorHit {
    pub chunk_id: Uuid,
    pub score: f64,
}

pub struct RagVectorRepository;

/// Serialisasi vektor f32 menjadi literal pgvector `[a,b,c]`.
pub fn format_vector(vector: &[f32]) -> String {
    let mut out = String::with_capacity(vector.len() * 12 + 2);
    out.push('[');
    for (idx, value) in vector.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        // f32 bulat diterima pgvector; hindari NaN/inf (ditolak validate_embedding_result).
        out.push_str(&format!("{value}"));
    }
    out.push(']');
    out
}

impl RagVectorRepository {
    fn table(dimensions: i32) -> Result<&'static str, ServiceError> {
        vector_table_for_dimension(dimensions).ok_or_else(|| {
            ServiceError::Validation(format!("dimensi embedding {dimensions} tidak didukung"))
        })
    }

    /// Ganti vektor untuk sekumpulan chunk dalam satu transaksi:
    /// hapus vektor lama (bila ada) lalu insert ulang.
    ///
    /// `rows`: pasangan `(chunk_id, vektor)`. Semua vektor wajib berdimensi
    /// sama dengan tabel.
    pub async fn replace_for_chunks(
        db: &sea_orm::DatabaseConnection,
        dimensions: i32,
        rows: &[(Uuid, Vec<f32>)],
    ) -> Result<usize, ServiceError> {
        let table = Self::table(dimensions)?;
        if rows.is_empty() {
            return Ok(0);
        }
        for (_, vector) in rows {
            if vector.len() != dimensions as usize {
                return Err(ServiceError::Validation(format!(
                    "dimensi vektor {} tidak cocok dengan embedding space {dimensions}",
                    vector.len()
                )));
            }
            if vector.iter().any(|v| !v.is_finite()) {
                return Err(ServiceError::Validation(
                    "vektor mengandung NaN/inf".to_string(),
                ));
            }
        }

        use sea_orm::TransactionTrait;
        let txn = db.begin().await.map_err(ServiceError::db)?;

        let chunk_ids: Vec<Uuid> = rows.iter().map(|(id, _)| *id).collect();
        let delete_sql = format!("DELETE FROM {table} WHERE chunk_id = ANY($1)");
        let delete_stmt = Statement::from_sql_and_values(
            DbBackend::Postgres,
            delete_sql,
            vec![chunk_ids.clone().into()],
        );
        txn.execute_raw(delete_stmt)
            .await
            .map_err(ServiceError::db)?;

        // Insert batch: satu statement dengan UNNEST array id & vektor.
        let vectors: Vec<String> = rows
            .iter()
            .map(|(_, vector)| format_vector(vector))
            .collect();
        let insert_sql = format!(
            "INSERT INTO {table} (chunk_id, embedding) \
             SELECT id, vector::vector FROM UNNEST($1::uuid[], $2::text[]) AS t(id, vector)"
        );
        let insert_stmt = Statement::from_sql_and_values(
            DbBackend::Postgres,
            insert_sql,
            vec![chunk_ids.into(), vectors.into()],
        );
        txn.execute_raw(insert_stmt)
            .await
            .map_err(ServiceError::db)?;

        txn.commit().await.map_err(ServiceError::db)?;
        Ok(rows.len())
    }

    /// Hapus vektor milik sekumpulan chunk (dipakai saat re-index / gagal).
    pub async fn delete_for_chunks(
        db: &sea_orm::DatabaseConnection,
        dimensions: i32,
        chunk_ids: &[Uuid],
    ) -> Result<u64, ServiceError> {
        let table = Self::table(dimensions)?;
        if chunk_ids.is_empty() {
            return Ok(0);
        }
        let sql = format!("DELETE FROM {table} WHERE chunk_id = ANY($1)");
        let stmt = Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            vec![chunk_ids.to_vec().into()],
        );
        let result = db.execute_raw(stmt).await.map_err(ServiceError::db)?;
        Ok(result.rows_affected())
    }

    /// Cari chunk paling mirip (cosine) dalam collection (opsional) milik
    /// tenant. Filter `min_score` diterapkan di SQL agar index HNSW tetap
    /// dipakai; HNSW butuh ORDER BY distance + LIMIT.
    pub async fn search_semantic(
        db: &sea_orm::DatabaseConnection,
        dimensions: i32,
        owner_id: Uuid,
        collection_id: Option<Uuid>,
        query_vector: &[f32],
        limit: usize,
        min_score: f64,
    ) -> Result<Vec<VectorHit>, ServiceError> {
        let table = Self::table(dimensions)?;
        if query_vector.len() != dimensions as usize {
            return Err(ServiceError::Validation(format!(
                "dimensi query {} tidak cocok dengan embedding space {dimensions}",
                query_vector.len()
            )));
        }
        if limit == 0 {
            return Ok(Vec::new());
        }

        // Ambil kandidat lebih banyak dari limit karena filter tenant /
        // collection / threshold diterapkan di luar scan index.
        let fetch = (limit * 4).clamp(40, 400) as i64;
        let sql = format!(
            "SELECT c.id AS chunk_id, 1 - (v.embedding <=> $1::vector) AS score \
             FROM {table} v \
             JOIN rag_chunks c ON c.id = v.chunk_id \
             WHERE c.owner_id = $2 \
               AND ($3::uuid IS NULL OR c.collection_id = $3) \
             ORDER BY v.embedding <=> $1::vector \
             LIMIT $4"
        );
        let stmt = Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            vec![
                format_vector(query_vector).into(),
                owner_id.into(),
                collection_id.into(),
                fetch.into(),
            ],
        );
        let rows = db.query_all_raw(stmt).await.map_err(ServiceError::db)?;

        let mut hits = Vec::with_capacity(rows.len());
        for row in rows {
            let chunk_id: Uuid = row.try_get("", "chunk_id").map_err(ServiceError::db)?;
            let score: f64 = row.try_get("", "score").map_err(ServiceError::db)?;
            if score < min_score {
                continue;
            }
            hits.push(VectorHit { chunk_id, score });
            if hits.len() >= limit {
                break;
            }
        }
        Ok(hits)
    }

    /// Jumlah vektor milik sebuah dokumen (untuk verifikasi & observability).
    pub async fn count_for_document(
        db: &sea_orm::DatabaseConnection,
        dimensions: i32,
        owner_id: Uuid,
        document_id: Uuid,
    ) -> Result<i64, ServiceError> {
        let table = Self::table(dimensions)?;
        let sql = format!(
            "SELECT COUNT(*) AS count FROM {table} v \
             JOIN rag_chunks c ON c.id = v.chunk_id \
             WHERE c.owner_id = $1 AND c.document_id = $2"
        );
        let stmt = Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            vec![owner_id.into(), document_id.into()],
        );
        let row = db
            .query_one_raw(stmt)
            .await
            .map_err(ServiceError::db)?
            .ok_or_else(|| {
                ServiceError::Internal("count vektor tidak mengembalikan baris".to_string())
            })?;
        row.try_get("", "count").map_err(ServiceError::db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_vector_basic_and_scientific() {
        assert_eq!(format_vector(&[]), "[]");
        assert_eq!(format_vector(&[0.0, 1.0, -0.5]), "[0,1,-0.5]");
        let text = format_vector(&[0.000_001_f32, 12345.678]);
        assert!(text.starts_with('[') && text.ends_with(']'));
        assert_eq!(text.matches(',').count(), 1);
    }

    #[test]
    fn table_allowlist_rejects_unknown_dimension() {
        assert!(RagVectorRepository::table(768).is_ok());
        assert!(RagVectorRepository::table(2048).is_err());
    }
}
