use sea_orm_migration::prelude::*;

use crate::helpers::exec;

#[derive(DeriveMigrationName)]
pub struct Migration;

/// Tabel vektor terpisah per dimensi.
///
/// pgvector mewajibkan dimensi tetap untuk index HNSW, dan index HNSW hanya
/// mendukung maksimum 2000 dimensi. Dimensi yang didukung dibatasi di
/// `ck_rag_embedding_spaces_dimensions` dan setiap dimensi punya tabel
/// sendiri. Pemilihan tabel berasal dari allowlist statis di kode — tidak
/// pernah dari input pengguna.
const VECTOR_DIMS: [i32; 4] = [384, 768, 1024, 1536];

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for dim in VECTOR_DIMS {
            exec(
                manager,
                &format!(
                    "CREATE TABLE IF NOT EXISTS rag_chunk_vectors_{dim} (\
                        chunk_id uuid PRIMARY KEY REFERENCES rag_chunks(id) ON DELETE CASCADE,\
                        embedding vector({dim}) NOT NULL,\
                        created_at timestamptz NOT NULL DEFAULT now()\
                    );"
                ),
            )
            .await?;

            exec(
                manager,
                &format!(
                    "CREATE INDEX IF NOT EXISTS idx_rag_chunk_vectors_{dim}_hnsw \
                     ON rag_chunk_vectors_{dim} USING hnsw (embedding vector_cosine_ops);"
                ),
            )
            .await?;
        }

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for dim in VECTOR_DIMS {
            exec(
                manager,
                &format!("DROP TABLE IF EXISTS rag_chunk_vectors_{dim};"),
            )
            .await?;
        }
        Ok(())
    }
}
