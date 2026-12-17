use sea_orm_migration::prelude::*;

use crate::helpers::exec;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum RagCollections {
    Table,
    Id,
    OwnerId,
    EmbeddingSpaceId,
    LlmProviderConfigId,
    Name,
    Slug,
    Description,
    Status,
    ChunkSize,
    ChunkOverlap,
    ChunkStrategy,
    TopK,
    SimilarityThreshold,
    SemanticWeight,
    KeywordWeight,
    Metadata,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum Users {
    Table,
    Id,
}

#[derive(DeriveIden)]
enum RagProviderConfigs {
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
                    .table(RagCollections::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(RagCollections::Id)
                            .uuid()
                            .not_null()
                            .default(Expr::cust("gen_random_uuid()"))
                            .primary_key(),
                    )
                    .col(ColumnDef::new(RagCollections::OwnerId).uuid().not_null())
                    .col(
                        ColumnDef::new(RagCollections::EmbeddingSpaceId)
                            .uuid()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagCollections::LlmProviderConfigId)
                            .uuid()
                            .null(),
                    )
                    .col(
                        ColumnDef::new(RagCollections::Name)
                            .string_len(150)
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagCollections::Slug)
                            .string_len(180)
                            .not_null(),
                    )
                    .col(ColumnDef::new(RagCollections::Description).text().null())
                    .col(
                        ColumnDef::new(RagCollections::Status)
                            .string_len(20)
                            .not_null()
                            .default("ACTIVE"),
                    )
                    .col(
                        ColumnDef::new(RagCollections::ChunkSize)
                            .integer()
                            .not_null()
                            .default(700),
                    )
                    .col(
                        ColumnDef::new(RagCollections::ChunkOverlap)
                            .integer()
                            .not_null()
                            .default(100),
                    )
                    .col(
                        ColumnDef::new(RagCollections::ChunkStrategy)
                            .string_len(20)
                            .not_null()
                            .default("recursive"),
                    )
                    .col(
                        ColumnDef::new(RagCollections::TopK)
                            .integer()
                            .not_null()
                            .default(5),
                    )
                    .col(
                        ColumnDef::new(RagCollections::SimilarityThreshold)
                            .double()
                            .not_null()
                            .default(0.0),
                    )
                    .col(
                        ColumnDef::new(RagCollections::SemanticWeight)
                            .double()
                            .not_null()
                            .default(0.7),
                    )
                    .col(
                        ColumnDef::new(RagCollections::KeywordWeight)
                            .double()
                            .not_null()
                            .default(0.3),
                    )
                    .col(
                        ColumnDef::new(RagCollections::Metadata)
                            .json_binary()
                            .not_null()
                            .default(Expr::cust("'{}'::jsonb")),
                    )
                    .col(
                        ColumnDef::new(RagCollections::CreatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .col(
                        ColumnDef::new(RagCollections::UpdatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_collections_owner")
                            .from(RagCollections::Table, RagCollections::OwnerId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_collections_embedding_space")
                            .from(RagCollections::Table, RagCollections::EmbeddingSpaceId)
                            .to(RagEmbeddingSpaces::Table, RagEmbeddingSpaces::Id)
                            .on_delete(ForeignKeyAction::Restrict),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_collections_llm_provider_config")
                            .from(RagCollections::Table, RagCollections::LlmProviderConfigId)
                            .to(RagProviderConfigs::Table, RagProviderConfigs::Id)
                            .on_delete(ForeignKeyAction::SetNull),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("uq_rag_collections_owner_slug")
                    .table(RagCollections::Table)
                    .col(RagCollections::OwnerId)
                    .col(RagCollections::Slug)
                    .unique()
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("idx_rag_collections_owner_status")
                    .table(RagCollections::Table)
                    .col(RagCollections::OwnerId)
                    .col(RagCollections::Status)
                    .to_owned(),
            )
            .await?;

        exec(
            manager,
            "ALTER TABLE rag_collections ADD CONSTRAINT ck_rag_collections_chunk \
             CHECK (chunk_size BETWEEN 100 AND 8000 AND chunk_overlap >= 0 AND chunk_overlap < chunk_size);",
        )
        .await?;
        exec(
            manager,
            "ALTER TABLE rag_collections ADD CONSTRAINT ck_rag_collections_top_k \
             CHECK (top_k BETWEEN 1 AND 50);",
        )
        .await?;
        exec(
            manager,
            "ALTER TABLE rag_collections ADD CONSTRAINT ck_rag_collections_weights \
             CHECK (semantic_weight >= 0 AND keyword_weight >= 0 \
                AND (semantic_weight + keyword_weight) > 0);",
        )
        .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(RagCollections::Table).to_owned())
            .await
    }
}
