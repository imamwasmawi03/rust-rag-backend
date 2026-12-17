//! `SeaORM` Entity: rag_provider_configs

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "rag_provider_configs")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub owner_id: Uuid,
    /// llm | embedding | reranker
    pub kind: String,
    /// ollama | openai_compatible
    pub provider: String,
    pub label: Option<String>,
    #[sea_orm(column_type = "Text")]
    pub base_url: String,
    /// Rahasia terenkripsi (AES-256-GCM). Tidak pernah dikembalikan ke client.
    #[sea_orm(column_type = "Text")]
    pub api_key_encrypted: Option<String>,
    pub model: String,
    pub dimensions: Option<i32>,
    pub timeout_secs: i32,
    pub max_retries: i32,
    pub is_default: bool,
    pub is_active: bool,
    pub extra: Json,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
