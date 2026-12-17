use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum RagDocuments {
    Table,
    Id,
    OwnerId,
    CollectionId,
    Title,
    SourceType,
    SourceUrl,
    OriginalFilename,
    StoragePath,
    MimeType,
    FileSize,
    Checksum,
    PageCount,
    Status,
    ErrorMessage,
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
enum RagCollections {
    Table,
    Id,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(RagDocuments::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(RagDocuments::Id)
                            .uuid()
                            .not_null()
                            .default(Expr::cust("gen_random_uuid()"))
                            .primary_key(),
                    )
                    .col(ColumnDef::new(RagDocuments::OwnerId).uuid().not_null())
                    .col(ColumnDef::new(RagDocuments::CollectionId).uuid().not_null())
                    .col(
                        ColumnDef::new(RagDocuments::Title)
                            .string_len(300)
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagDocuments::SourceType)
                            .string_len(20)
                            .not_null(),
                    )
                    .col(ColumnDef::new(RagDocuments::SourceUrl).text().null())
                    .col(
                        ColumnDef::new(RagDocuments::OriginalFilename)
                            .string_len(255)
                            .null(),
                    )
                    .col(ColumnDef::new(RagDocuments::StoragePath).text().null())
                    .col(
                        ColumnDef::new(RagDocuments::MimeType)
                            .string_len(150)
                            .null(),
                    )
                    .col(ColumnDef::new(RagDocuments::FileSize).big_integer().null())
                    .col(ColumnDef::new(RagDocuments::Checksum).string_len(64).null())
                    .col(ColumnDef::new(RagDocuments::PageCount).integer().null())
                    .col(
                        ColumnDef::new(RagDocuments::Status)
                            .string_len(20)
                            .not_null()
                            .default("pending"),
                    )
                    .col(ColumnDef::new(RagDocuments::ErrorMessage).text().null())
                    .col(
                        ColumnDef::new(RagDocuments::Metadata)
                            .json_binary()
                            .not_null()
                            .default(Expr::cust("'{}'::jsonb")),
                    )
                    .col(
                        ColumnDef::new(RagDocuments::CreatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .col(
                        ColumnDef::new(RagDocuments::UpdatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_documents_owner")
                            .from(RagDocuments::Table, RagDocuments::OwnerId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_documents_collection")
                            .from(RagDocuments::Table, RagDocuments::CollectionId)
                            .to(RagCollections::Table, RagCollections::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("idx_rag_documents_owner_collection_status")
                    .table(RagDocuments::Table)
                    .col(RagDocuments::OwnerId)
                    .col(RagDocuments::CollectionId)
                    .col(RagDocuments::Status)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("uq_rag_documents_checksum")
                    .table(RagDocuments::Table)
                    .col(RagDocuments::OwnerId)
                    .col(RagDocuments::CollectionId)
                    .col(RagDocuments::Checksum)
                    .unique()
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(RagDocuments::Table).to_owned())
            .await
    }
}
