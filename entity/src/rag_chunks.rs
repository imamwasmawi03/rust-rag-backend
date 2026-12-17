//! `SeaORM` Entity: rag_chunks
//!
//! Kolom `tsv` (generated tsvector) tidak dipetakan ke entity; pencarian
//! keyword menggunakan SQL terparameter.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "rag_chunks")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub owner_id: Uuid,
    pub collection_id: Uuid,
    pub document_id: Uuid,
    pub embedding_space_id: Uuid,
    pub chunk_index: i32,
    #[sea_orm(column_type = "Text")]
    pub content: String,
    pub token_count: i32,
    pub page_number: Option<i32>,
    pub metadata: Json,
    pub created_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
