use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum RagProviderConfigs {
    Table,
    Id,
    OwnerId,
    Kind,
    Provider,
    Label,
    BaseUrl,
    ApiKeyEncrypted,
    Model,
    Dimensions,
    TimeoutSecs,
    MaxRetries,
    IsDefault,
    IsActive,
    Extra,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum Users {
    Table,
    Id,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(RagProviderConfigs::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(RagProviderConfigs::Id)
                            .uuid()
                            .not_null()
                            .default(Expr::cust("gen_random_uuid()"))
                            .primary_key(),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::OwnerId)
                            .uuid()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::Kind)
                            .string_len(20)
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::Provider)
                            .string_len(40)
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::Label)
                            .string_len(100)
                            .null(),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::BaseUrl)
                            .text()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::ApiKeyEncrypted)
                            .text()
                            .null(),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::Model)
                            .string_len(150)
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::Dimensions)
                            .integer()
                            .null(),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::TimeoutSecs)
                            .integer()
                            .not_null()
                            .default(60),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::MaxRetries)
                            .integer()
                            .not_null()
                            .default(2),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::IsDefault)
                            .boolean()
                            .not_null()
                            .default(false),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::IsActive)
                            .boolean()
                            .not_null()
                            .default(true),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::Extra)
                            .json_binary()
                            .not_null()
                            .default(Expr::cust("'{}'::jsonb")),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::CreatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .col(
                        ColumnDef::new(RagProviderConfigs::UpdatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_provider_configs_owner")
                            .from(RagProviderConfigs::Table, RagProviderConfigs::OwnerId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("idx_rag_provider_configs_owner_kind")
                    .table(RagProviderConfigs::Table)
                    .col(RagProviderConfigs::OwnerId)
                    .col(RagProviderConfigs::Kind)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("uq_rag_provider_configs_owner_model")
                    .table(RagProviderConfigs::Table)
                    .col(RagProviderConfigs::OwnerId)
                    .col(RagProviderConfigs::Kind)
                    .col(RagProviderConfigs::Provider)
                    .col(RagProviderConfigs::Model)
                    .unique()
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(RagProviderConfigs::Table).to_owned())
            .await
    }
}
