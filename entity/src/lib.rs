//! `SeaORM` Entity untuk RAG Engine.
//!
//! Entitas dimodelkan manual mengikuti skema migrasi di crate `migration`.
//! Tabel vektor pgvector (`rag_chunk_vectors_*`) sengaja tidak memiliki
//! entitas karena bertipe `vector` dan diakses via SQL terparameter.

pub mod prelude;

pub mod rag_audit_logs;
pub mod rag_chunks;
pub mod rag_collections;
pub mod rag_conversations;
pub mod rag_documents;
pub mod rag_embedding_spaces;
pub mod rag_indexing_jobs;
pub mod rag_messages;
pub mod rag_provider_configs;
pub mod rag_usage_logs;
pub mod users;
