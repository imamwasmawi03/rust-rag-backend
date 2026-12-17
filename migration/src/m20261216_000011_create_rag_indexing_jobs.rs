use sea_orm_migration::prelude::*;

use crate::helpers::exec;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum RagIndexingJobs {
    Table,
    Id,
    OwnerId,
    DocumentId,
    Status,
    Attempts,
    MaxAttempts,
    RunAfter,
    LockedAt,
    LockedBy,
    LastError,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum Users {
    Table,
    Id,
}

#[derive(DeriveIden)]
enum RagDocuments {
    Table,
    Id,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(RagIndexingJobs::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(RagIndexingJobs::Id)
                            .uuid()
                            .not_null()
                            .default(Expr::cust("gen_random_uuid()"))
                            .primary_key(),
                    )
                    .col(ColumnDef::new(RagIndexingJobs::OwnerId).uuid().not_null())
                    .col(
                        ColumnDef::new(RagIndexingJobs::DocumentId)
                            .uuid()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagIndexingJobs::Status)
                            .string_len(20)
                            .not_null()
                            .default("pending"),
                    )
                    .col(
                        ColumnDef::new(RagIndexingJobs::Attempts)
                            .integer()
                            .not_null()
                            .default(0),
                    )
                    .col(
                        ColumnDef::new(RagIndexingJobs::MaxAttempts)
                            .integer()
                            .not_null()
                            .default(3),
                    )
                    .col(
                        ColumnDef::new(RagIndexingJobs::RunAfter)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .col(
                        ColumnDef::new(RagIndexingJobs::LockedAt)
                            .timestamp_with_time_zone()
                            .null(),
                    )
                    .col(
                        ColumnDef::new(RagIndexingJobs::LockedBy)
                            .string_len(120)
                            .null(),
                    )
                    .col(ColumnDef::new(RagIndexingJobs::LastError).text().null())
                    .col(
                        ColumnDef::new(RagIndexingJobs::CreatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .col(
                        ColumnDef::new(RagIndexingJobs::UpdatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_indexing_jobs_owner")
                            .from(RagIndexingJobs::Table, RagIndexingJobs::OwnerId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_indexing_jobs_document")
                            .from(RagIndexingJobs::Table, RagIndexingJobs::DocumentId)
                            .to(RagDocuments::Table, RagDocuments::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("idx_rag_indexing_jobs_status_run_after")
                    .table(RagIndexingJobs::Table)
                    .col(RagIndexingJobs::Status)
                    .col(RagIndexingJobs::RunAfter)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("idx_rag_indexing_jobs_owner_document")
                    .table(RagIndexingJobs::Table)
                    .col(RagIndexingJobs::OwnerId)
                    .col(RagIndexingJobs::DocumentId)
                    .to_owned(),
            )
            .await?;

        // Satu dokumen tidak boleh punya lebih dari satu job aktif.
        exec(
            manager,
            "CREATE UNIQUE INDEX uq_rag_indexing_jobs_active_document \
             ON rag_indexing_jobs (document_id) \
             WHERE status IN ('pending', 'processing', 'retrying');",
        )
        .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(RagIndexingJobs::Table).to_owned())
            .await
    }
}
