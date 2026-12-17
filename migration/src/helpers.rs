//! Helper eksekusi SQL mentah di dalam migrasi.
//!
//! Dipakai hanya untuk fitur PostgreSQL yang tidak bisa diekspresikan
//! `sea-query` (CHECK constraint, kolom `generated tsvector`, tipe `vector`,
//! index HNSW). Semua SQL di sini statis — tidak ada input pengguna.

use sea_orm_migration::prelude::*;

pub async fn exec(manager: &SchemaManager<'_>, sql: &str) -> Result<(), DbErr> {
    manager
        .get_connection()
        .execute_unprepared(sql)
        .await
        .map(|_| ())
}
