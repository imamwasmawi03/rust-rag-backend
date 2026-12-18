use sea_orm_migration::prelude::*;

use crate::helpers::exec;

#[derive(DeriveMigrationName)]
pub struct Migration;

/// Hapus seluruh data yang masih merujuk provider `ollama`.
///
/// Ollama sudah dihapus dari aplikasi: provider AI hanya `openai_compatible`
/// milik tenant. Migration ini membersihkan sisa konfigurasi lama agar tenant
/// tidak memiliki config/spaces yang tidak bisa dipakai lagi.
///
/// Catatan FK (lihat `pg_constraint`):
/// - `rag_chunks.embedding_space_id` ON DELETE RESTRICT
/// - `rag_collections.embedding_space_id` ON DELETE RESTRICT
/// - `rag_documents.collection_id`, `rag_indexing_jobs.document_id`,
///   `rag_conversations.collection_id`, `rag_messages.conversation_id`,
///   `rag_chunk_vectors_*.chunk_id` semuanya ON DELETE CASCADE.
/// Jadi cukup hapus collection & chunk milik embedding space Ollama dengan
/// urutan aman: chunks dulu, lalu collections.
/// - Referensi ke `rag_provider_configs` (`rag_collections`, `rag_conversations`,
///   `rag_embedding_spaces`) ON DELETE SET NULL sehingga aman dihapus terakhir.
#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // 1. Hapus chunk (vektor ikut CASCADE) yang memakai embedding space Ollama.
        exec(
            manager,
            "DELETE FROM rag_chunks \
             WHERE embedding_space_id IN (\
                 SELECT id FROM rag_embedding_spaces WHERE lower(provider) = 'ollama'\
             );",
        )
        .await?;

        // 2. Hapus collection (document, job, conversation, message ikut CASCADE)
        //    yang memakai embedding space Ollama.
        exec(
            manager,
            "DELETE FROM rag_collections \
             WHERE embedding_space_id IN (\
                 SELECT id FROM rag_embedding_spaces WHERE lower(provider) = 'ollama'\
             );",
        )
        .await?;

        // 3. Hapus embedding space Ollama.
        exec(
            manager,
            "DELETE FROM rag_embedding_spaces WHERE lower(provider) = 'ollama';",
        )
        .await?;

        // 4. Hapus provider config Ollama; FK collections/conversations/spaces
        //    di-reset menjadi NULL oleh ON DELETE SET NULL.
        exec(
            manager,
            "DELETE FROM rag_provider_configs WHERE lower(provider) = 'ollama';",
        )
        .await?;

        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        // Data Ollama sengaja tidak dikembalikan.
        Ok(())
    }
}
