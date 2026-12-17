use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum RagAuditLogs {
    Table,
    Id,
    OwnerId,
    ActorId,
    Action,
    ResourceType,
    ResourceId,
    IpAddress,
    UserAgent,
    Metadata,
    CreatedAt,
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
                    .table(RagAuditLogs::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(RagAuditLogs::Id)
                            .uuid()
                            .not_null()
                            .default(Expr::cust("gen_random_uuid()"))
                            .primary_key(),
                    )
                    .col(ColumnDef::new(RagAuditLogs::OwnerId).uuid().not_null())
                    .col(ColumnDef::new(RagAuditLogs::ActorId).uuid().null())
                    .col(
                        ColumnDef::new(RagAuditLogs::Action)
                            .string_len(80)
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new(RagAuditLogs::ResourceType)
                            .string_len(40)
                            .not_null(),
                    )
                    .col(ColumnDef::new(RagAuditLogs::ResourceId).uuid().null())
                    .col(
                        ColumnDef::new(RagAuditLogs::IpAddress)
                            .string_len(64)
                            .null(),
                    )
                    .col(ColumnDef::new(RagAuditLogs::UserAgent).text().null())
                    .col(
                        ColumnDef::new(RagAuditLogs::Metadata)
                            .json_binary()
                            .not_null()
                            .default(Expr::cust("'{}'::jsonb")),
                    )
                    .col(
                        ColumnDef::new(RagAuditLogs::CreatedAt)
                            .timestamp_with_time_zone()
                            .not_null()
                            .default(Expr::current_timestamp()),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_audit_logs_owner")
                            .from(RagAuditLogs::Table, RagAuditLogs::OwnerId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_rag_audit_logs_actor")
                            .from(RagAuditLogs::Table, RagAuditLogs::ActorId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::SetNull),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("idx_rag_audit_logs_owner_created")
                    .table(RagAuditLogs::Table)
                    .col(RagAuditLogs::OwnerId)
                    .col(RagAuditLogs::CreatedAt)
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(RagAuditLogs::Table).to_owned())
            .await
    }
}
