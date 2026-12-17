use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum RagConversations {
    Table,
    Id,
    OwnerId,
    CollectionId,
    LlmProviderConfigId,
    Title,
    Model,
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
                    .table(RagConversations::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(RagConversations::Id)
                            .uuid()
                            .not_null()
                            .default(Expr::cust("gen_random_uuid()"))
                            .primary_key(),
                    )
                    .col(ColumnDef::new(RagConversations::OwnerId).uuid().not_null())
                    .col(ColumnDef::new(RagConversations::CollectionId).uuid().null())
                    .col(
                        ColumnDef::new(RagConversations::LlmProviderConfigId)
                            .uuid()
                            .null(),
                    )
                    .col(
                        ColumnDef::new(RagConversations::Title)
                            .string_len(300)
                            .null(),
                    )
                    .col(
                        ColumnDef::new(RagConversations::Model)
                            .string_len(150)
                            .null(),
                    )
                    .col(
                        ColumnDef::new(RagConversations::Metadata)
                            .json_binary()
                            .not_null()
                            .default(Expr::cust("'{}'::jsonb")),
                    )
                    .col(
                        ColumnDef::new(RagConversations::CreatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .col(
                        ColumnDef::new(RagConversations::UpdatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_conversations_owner")
                            .from(RagConversations::Table, RagConversations::OwnerId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_conversations_collection")
                            .from(RagConversations::Table, RagConversations::CollectionId)
                            .to(RagCollections::Table, RagCollections::Id)
                            .on_delete(ForeignKeyAction::SetNull),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_conversations_llm_provider_config")
                            .from(
                                RagConversations::Table,
                                RagConversations::LlmProviderConfigId,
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
                    .name("idx_rag_conversations_owner_updated")
                    .table(RagConversations::Table)
                    .col(RagConversations::OwnerId)
                    .col(RagConversations::UpdatedAt)
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(RagConversations::Table).to_owned())
            .await
    }
}
