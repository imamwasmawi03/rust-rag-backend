use sea_orm_migration::prelude::*;

use crate::helpers::exec;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum RagChunks {
    Table,
    Id,
    OwnerId,
    CollectionId,
    DocumentId,
    EmbeddingSpaceId,
    ChunkIndex,
    Content,
    TokenCount,
    PageNumber,
    Metadata,
    CreatedAt,
}

#[derive(DeriveIden)]
enum Users {
    Table,
    Id,
}

#[derive(DeriveIden)]
enum RagCollections {
    Table,
    Id,
}

#[derive(DeriveIden)]
enum RagDocuments {
    Table,
    Id,
}

#[derive(DeriveIden)]
enum RagEmbeddingSpaces {
    Table,
    Id,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(RagChunks::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(RagChunks::Id)
                            .uuid()
                            .not_null()
                            .default(Expr::cust("gen_random_uuid()"))
                            .primary_key(),
                    )
                    .col(ColumnDef::new(RagChunks::OwnerId).uuid().not_null())
                    .col(ColumnDef::new(RagChunks::CollectionId).uuid().not_null())
                    .col(ColumnDef::new(RagChunks::DocumentId).uuid().not_null())
                    .col(
                        ColumnDef::new(RagChunks::EmbeddingSpaceId)
                            .uuid()
                            .not_null(),
                    )
                    .col(ColumnDef::new(RagChunks::ChunkIndex).integer().not_null())
                    .col(ColumnDef::new(RagChunks::Content).text().not_null())
                    .col(
                        ColumnDef::new(RagChunks::TokenCount)
                            .integer()
                            .not_null()
                            .default(0),
                    )
                    .col(ColumnDef::new(RagChunks::PageNumber).integer().null())
                    .col(
                        ColumnDef::new(RagChunks::Metadata)
                            .json_binary()
                            .not_null()
                            .default(Expr::cust("'{}'::jsonb")),
                    )
                    .col(
                        ColumnDef::new(RagChunks::CreatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_chunks_owner")
                            .from(RagChunks::Table, RagChunks::OwnerId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_chunks_collection")
                            .from(RagChunks::Table, RagChunks::CollectionId)
                            .to(RagCollections::Table, RagCollections::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_chunks_document")
                            .from(RagChunks::Table, RagChunks::DocumentId)
                            .to(RagDocuments::Table, RagDocuments::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_chunks_embedding_space")
                            .from(RagChunks::Table, RagChunks::EmbeddingSpaceId)
                            .to(RagEmbeddingSpaces::Table, RagEmbeddingSpaces::Id)
                            .on_delete(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("uq_rag_chunks_document_index")
                    .table(RagChunks::Table)
                    .col(RagChunks::DocumentId)
                    .col(RagChunks::ChunkIndex)
                    .unique()
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("idx_rag_chunks_owner_collection")
                    .table(RagChunks::Table)
                    .col(RagChunks::OwnerId)
                    .col(RagChunks::CollectionId)
                    .to_owned(),
            )
            .await?;

        // Full text search: kolom generated + GIN. Konfigurasi `simple` dipilih
        // agar tidak salah stem untuk konten campuran Indonesia/Inggris.
        exec(
            manager,
            "ALTER TABLE rag_chunks ADD COLUMN tsv tsvector \
             GENERATED ALWAYS AS (to_tsvector('simple', coalesce(content, ''))) STORED;",
        )
        .await?;
        exec(
            manager,
            "CREATE INDEX idx_rag_chunks_tsv ON rag_chunks USING GIN (tsv);",
        )
        .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(RagChunks::Table).to_owned())
            .await
    }
}
