use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum RagUsageLogs {
    Table,
    Id,
    OwnerId,
    CollectionId,
    ConversationId,
    Operation,
    Provider,
    Model,
    PromptTokens,
    CompletionTokens,
    EmbeddingTokens,
    VectorCount,
    LatencyMs,
    Status,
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
enum RagConversations {
    Table,
    Id,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(RagUsageLogs::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(RagUsageLogs::Id)
                            .uuid()
                            .not_null()
                            .default(Expr::cust("gen_random_uuid()"))
                            .primary_key(),
                    )
                    .col(ColumnDef::new(RagUsageLogs::OwnerId).uuid().not_null())
                    .col(ColumnDef::new(RagUsageLogs::CollectionId).uuid().null())
                    .col(ColumnDef::new(RagUsageLogs::ConversationId).uuid().null())
                    .col(
                        ColumnDef::new(RagUsageLogs::Operation)
                            .string_len(30)
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagUsageLogs::Provider)
                            .string_len(40)
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagUsageLogs::Model)
                            .string_len(150)
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagUsageLogs::PromptTokens)
                            .integer()
                            .not_null()
                            .default(0),
                    )
                    .col(
                        ColumnDef::new(RagUsageLogs::CompletionTokens)
                            .integer()
                            .not_null()
                            .default(0),
                    )
                    .col(
                        ColumnDef::new(RagUsageLogs::EmbeddingTokens)
                            .integer()
                            .not_null()
                            .default(0),
                    )
                    .col(
                        ColumnDef::new(RagUsageLogs::VectorCount)
                            .integer()
                            .not_null()
                            .default(0),
                    )
                    .col(
                        ColumnDef::new(RagUsageLogs::LatencyMs)
                            .integer()
                            .not_null()
                            .default(0),
                    )
                    .col(
                        ColumnDef::new(RagUsageLogs::Status)
                            .string_len(20)
                            .not_null()
                            .default("success"),
                    )
                    .col(
                        ColumnDef::new(RagUsageLogs::Metadata)
                            .json_binary()
                            .not_null()
                            .default(Expr::cust("'{}'::jsonb")),
                    )
                    .col(
                        ColumnDef::new(RagUsageLogs::CreatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_usage_logs_owner")
                            .from(RagUsageLogs::Table, RagUsageLogs::OwnerId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_usage_logs_collection")
                            .from(RagUsageLogs::Table, RagUsageLogs::CollectionId)
                            .to(RagCollections::Table, RagCollections::Id)
                            .on_delete(ForeignKeyAction::SetNull),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_usage_logs_conversation")
                            .from(RagUsageLogs::Table, RagUsageLogs::ConversationId)
                            .to(RagConversations::Table, RagConversations::Id)
                            .on_delete(ForeignKeyAction::SetNull),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("idx_rag_usage_logs_owner_created")
                    .table(RagUsageLogs::Table)
                    .col(RagUsageLogs::OwnerId)
                    .col(RagUsageLogs::CreatedAt)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("idx_rag_usage_logs_owner_operation")
                    .table(RagUsageLogs::Table)
                    .col(RagUsageLogs::OwnerId)
                    .col(RagUsageLogs::Operation)
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(RagUsageLogs::Table).to_owned())
            .await
    }
}
