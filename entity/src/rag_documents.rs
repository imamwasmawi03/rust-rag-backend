//! `SeaORM` Entity: rag_documents

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "rag_documents")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub owner_id: Uuid,
    pub collection_id: Uuid,
    pub title: String,
    /// file | url | text
    pub source_type: String,
    #[sea_orm(column_type = "Text")]
    pub source_url: Option<String>,
    pub original_filename: Option<String>,
    #[sea_orm(column_type = "Text")]
    pub storage_path: Option<String>,
    pub mime_type: Option<String>,
    pub file_size: Option<i64>,
    pub checksum: Option<String>,
    pub page_count: Option<i32>,
    /// pending | extracting | chunking | embedding | indexed | failed
    pub status: String,
    #[sea_orm(column_type = "Text")]
    pub error_message: Option<String>,
    pub metadata: Json,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
