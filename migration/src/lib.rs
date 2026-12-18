//! Migrator RAG Engine.

pub use sea_orm_migration::prelude::*;

mod helpers;

mod m20261216_000001_enable_extensions;
mod m20261216_000002_create_users;
mod m20261216_000003_create_rag_provider_configs;
mod m20261216_000004_create_rag_embedding_spaces;
mod m20261216_000005_create_rag_collections;
mod m20261216_000006_create_rag_documents;
mod m20261216_000007_create_rag_chunks;
mod m20261216_000008_create_rag_chunk_vectors;
mod m20261216_000009_create_rag_conversations;
mod m20261216_000010_create_rag_messages;
mod m20261216_000011_create_rag_indexing_jobs;
mod m20261216_000012_create_rag_usage_logs;
mod m20261216_000013_create_rag_audit_logs;
mod m20261216_000014_seed_super_admin;
mod m20261216_000015_remove_ollama_providers;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261216_000001_enable_extensions::Migration),
            Box::new(m20261216_000002_create_users::Migration),
            Box::new(m20261216_000003_create_rag_provider_configs::Migration),
            Box::new(m20261216_000004_create_rag_embedding_spaces::Migration),
            Box::new(m20261216_000005_create_rag_collections::Migration),
            Box::new(m20261216_000006_create_rag_documents::Migration),
            Box::new(m20261216_000007_create_rag_chunks::Migration),
            Box::new(m20261216_000008_create_rag_chunk_vectors::Migration),
            Box::new(m20261216_000009_create_rag_conversations::Migration),
            Box::new(m20261216_000010_create_rag_messages::Migration),
            Box::new(m20261216_000011_create_rag_indexing_jobs::Migration),
            Box::new(m20261216_000012_create_rag_usage_logs::Migration),
            Box::new(m20261216_000013_create_rag_audit_logs::Migration),
            Box::new(m20261216_000014_seed_super_admin::Migration),
            Box::new(m20261216_000015_remove_ollama_providers::Migration),
        ]
    }
}
