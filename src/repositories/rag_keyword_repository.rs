//! Pencarian FTS (PostgreSQL Full Text Search) berbasis kolom `rag_chunks.tsv`.
//!
//! Kolom `tsv` adalah generated tsvector (tidak dipetakan di entity) sehingga
//! query memakai SQL terparameter dan `@@` agar index GIN `idx_rag_chunks_tsv`
//! terpakai. Ranking memakai `ts_rank_cd`.

use sea_orm::{ConnectionTrait, DbBackend, Statement};
use uuid::Uuid;

use crate::services::error::ServiceError;

/// Satu hasil pencarian keyword.
#[derive(Debug, Clone)]
pub struct KeywordHit {
    pub chunk_id: Uuid,
    /// Ranking raw dari `ts_rank_cd` (>= 0).
    pub score: f64,
}

/// Konfigurasi teks PostgreSQL: "simple" (tanpa stemming, cocok untuk Bahasa
/// Indonesia yang tidak didukung stemmer bawaan).
pub const FTS_CONFIG: &str = "simple";

/// Ubah query pengguna menjadi `websearch_to_tsquery` yang aman. Input
/// dibersihkan dari karakter kontrol dan dibatasi panjangnya.
pub fn sanitize_query(query: &str) -> String {
    let cleaned: String = query
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    cleaned.trim().chars().take(500).collect()
}

pub struct RagKeywordRepository;

impl RagKeywordRepository {
    pub async fn search(
        db: &sea_orm::DatabaseConnection,
        owner_id: Uuid,
        collection_id: Option<Uuid>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<KeywordHit>, ServiceError> {
        let cleaned = sanitize_query(query);
        if cleaned.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let sql = r#"
            SELECT c.id AS chunk_id,
                   ts_rank_cd(c.tsv, websearch_to_tsquery($4::regconfig, $1))::float8 AS score
            FROM rag_chunks c
            WHERE c.owner_id = $2
              AND ($3::uuid IS NULL OR c.collection_id = $3)
              AND c.tsv @@ websearch_to_tsquery($4::regconfig, $1)
            ORDER BY score DESC, c.created_at DESC
            LIMIT $5
        "#;
        let stmt = Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            vec![
                cleaned.into(),
                owner_id.into(),
                collection_id.into(),
                FTS_CONFIG.into(),
                (limit as i64).into(),
            ],
        );
        let rows = db.query_all_raw(stmt).await.map_err(ServiceError::db)?;
        let mut hits = Vec::with_capacity(rows.len());
        for row in rows {
            let chunk_id: Uuid = row.try_get("", "chunk_id").map_err(ServiceError::db)?;
            let score: f64 = row.try_get("", "score").map_err(ServiceError::db)?;
            hits.push(KeywordHit { chunk_id, score });
        }
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_query_strips_control_and_truncates() {
        assert_eq!(sanitize_query("  retur\nbarang\u{0} "), "retur barang");
        let long = "a".repeat(900);
        assert_eq!(sanitize_query(&long).chars().count(), 500);
    }
}
