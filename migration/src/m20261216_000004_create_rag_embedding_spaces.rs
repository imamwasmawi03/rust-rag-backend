use sea_orm_migration::prelude::*;

use crate::helpers::exec;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum RagEmbeddingSpaces {
    Table,
    Id,
    OwnerId,
    ProviderConfigId,
    Provider,
    Model,
    Dimensions,
    DistanceMetric,
    Version,
    IsActive,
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

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(RagEmbeddingSpaces::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(RagEmbeddingSpaces::Id)
                            .uuid()
                            .not_null()
                            .default(Expr::cust("gen_random_uuid()"))
                            .primary_key(),
                    )
                    .col(
                        ColumnDef::new(RagEmbeddingSpaces::OwnerId)
                            .uuid()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagEmbeddingSpaces::ProviderConfigId)
                            .uuid()
                            .null(),
                    )
                    .col(
                        ColumnDef::new(RagEmbeddingSpaces::Provider)
                            .string_len(40)
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagEmbeddingSpaces::Model)
                            .string_len(150)
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagEmbeddingSpaces::Dimensions)
                            .integer()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagEmbeddingSpaces::DistanceMetric)
                            .string_len(20)
                            .not_null()
                            .default("cosine"),
                    )
                    .col(
                        ColumnDef::new(RagEmbeddingSpaces::Version)
                            .string_len(50)
                            .not_null()
                            .default("v1"),
                    )
                    .col(
                        ColumnDef::new(RagEmbeddingSpaces::IsActive)
                            .boolean()
                            .not_null()
                            .default(true),
                    )
                    .col(
                        ColumnDef::new(RagEmbeddingSpaces::CreatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .col(
                        ColumnDef::new(RagEmbeddingSpaces::UpdatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_embedding_spaces_owner")
                            .from(RagEmbeddingSpaces::Table, RagEmbeddingSpaces::OwnerId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_embedding_spaces_provider_config")
                            .from(
                                RagEmbeddingSpaces::Table,
                                RagEmbeddingSpaces::ProviderConfigId,
                            )
                            .to(RagProviderConfigs::Table, RagProviderConfigs::Id)
                            .on_delete(ForeignKeyAction::SetNull),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("idx_rag_embedding_spaces_owner")
                    .table(RagEmbeddingSpaces::Table)
                    .col(RagEmbeddingSpaces::OwnerId)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("uq_rag_embedding_spaces_identity")
                    .table(RagEmbeddingSpaces::Table)
                    .col(RagEmbeddingSpaces::OwnerId)
                    .col(RagEmbeddingSpaces::Provider)
                    .col(RagEmbeddingSpaces::Model)
                    .col(RagEmbeddingSpaces::Dimensions)
                    .col(RagEmbeddingSpaces::Version)
                    .unique()
                    .to_owned(),
            )
            .await?;

        // Dimensi dibatasi ke allowlist yang punya tabel vektor + index HNSW.
        // Catatan: index HNSW pgvector maksimum 2000 dimensi, sehingga 2048
        // tidak didukung pada desain ini (lihat PLAN.md).
        exec(
            manager,
            "ALTER TABLE rag_embedding_spaces ADD CONSTRAINT ck_rag_embedding_spaces_dimensions \
             CHECK (dimensions IN (384, 768, 1024, 1536));",
        )
        .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(RagEmbeddingSpaces::Table).to_owned())
            .await
    }
}
