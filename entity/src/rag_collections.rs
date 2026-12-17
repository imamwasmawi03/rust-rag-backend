//! `SeaORM` Entity: rag_collections

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "rag_collections")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub owner_id: Uuid,
    pub embedding_space_id: Uuid,
    pub llm_provider_config_id: Option<Uuid>,
    pub name: String,
    pub slug: String,
    #[sea_orm(column_type = "Text")]
    pub description: Option<String>,
    pub status: String,
    pub chunk_size: i32,
    pub chunk_overlap: i32,
    pub chunk_strategy: String,
    pub top_k: i32,
    pub similarity_threshold: f64,
    pub semantic_weight: f64,
    pub keyword_weight: f64,
    pub metadata: Json,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
