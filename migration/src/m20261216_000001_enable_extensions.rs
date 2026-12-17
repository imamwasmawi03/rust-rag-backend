use sea_orm_migration::prelude::*;

use crate::helpers::exec;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        exec(manager, "CREATE EXTENSION IF NOT EXISTS vector;").await?;
        exec(manager, "CREATE EXTENSION IF NOT EXISTS pgcrypto;").await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        // Ekstensi tidak di-drop: objek lain (termasuk tabel vektor) mungkin
        // masih bergantung. `down` migrasi lain sudah membersihkannya.
        Ok(())
    }
}
