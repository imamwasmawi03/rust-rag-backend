//! Riwayat percakapan RAG (Phase 7): daftar, detail, pesan, hapus.
//! Semua operasi difilter `owner_id` dari `AuthUser` (tenant scope).

use uuid::Uuid;

use crate::auth::AuthUser;
use crate::dtos::dto_app_state::AppState;
use crate::dtos::dto_common::PaginationMeta;
use crate::dtos::dto_rag::{RagConversationOutput, RagMessageOutput};
use crate::repositories::rag_conversation_repository::RagConversationRepository;
use crate::services::common::try_audit;
use crate::services::error::ServiceError;

pub struct RagConversationService;

impl RagConversationService {
    pub async fn list(
        state: &AppState,
        user: &AuthUser,
        page: usize,
        page_size: usize,
    ) -> Result<(Vec<RagConversationOutput>, PaginationMeta), ServiceError> {
        let (items, total) = RagConversationRepository::get_conversations(
            &state.db,
            user.tenant_id(),
            page_size as u64,
            ((page.max(1) - 1) * page_size) as u64,
        )
        .await?;
        let mut outputs = Vec::with_capacity(items.len());
        for item in items {
            let message_count =
                RagConversationRepository::count_messages(&state.db, user.tenant_id(), item.id)
                    .await
                    .unwrap_or(0);
            outputs.push(RagConversationOutput {
                id: item.id,
                title: item.title,
                collection_id: item.collection_id,
                llm_provider_config_id: item.llm_provider_config_id,
                model: item.model,
                message_count,
                created_at: item.created_at.with_timezone(&chrono::Utc),
                updated_at: item.updated_at.with_timezone(&chrono::Utc),
            });
        }
        Ok((
            outputs,
            PaginationMeta::new(page, page_size, total as usize),
        ))
    }

    pub async fn get(
        state: &AppState,
        user: &AuthUser,
        conversation_id: Uuid,
    ) -> Result<RagConversationOutput, ServiceError> {
        let item = RagConversationRepository::get_conversation(
            &state.db,
            user.tenant_id(),
            conversation_id,
        )
        .await?
        .ok_or_else(|| ServiceError::NotFound("Conversation tidak ditemukan".to_string()))?;
        let message_count =
            RagConversationRepository::count_messages(&state.db, user.tenant_id(), item.id).await?;
        Ok(RagConversationOutput {
            id: item.id,
            title: item.title,
            collection_id: item.collection_id,
            llm_provider_config_id: item.llm_provider_config_id,
            model: item.model,
            message_count,
            created_at: item.created_at.with_timezone(&chrono::Utc),
            updated_at: item.updated_at.with_timezone(&chrono::Utc),
        })
    }

    pub async fn messages(
        state: &AppState,
        user: &AuthUser,
        conversation_id: Uuid,
        page: usize,
        page_size: usize,
    ) -> Result<(Vec<RagMessageOutput>, PaginationMeta), ServiceError> {
        // Pastikan conversation milik tenant → 404 bila bukan.
        let _ = RagConversationRepository::get_conversation(
            &state.db,
            user.tenant_id(),
            conversation_id,
        )
        .await?
        .ok_or_else(|| ServiceError::NotFound("Conversation tidak ditemukan".to_string()))?;
        let (items, total) = RagConversationRepository::get_messages(
            &state.db,
            user.tenant_id(),
            conversation_id,
            page_size as u64,
            ((page.max(1) - 1) * page_size) as u64,
        )
        .await?;
        Ok((
            items.into_iter().map(RagMessageOutput::from).collect(),
            PaginationMeta::new(page, page_size, total as usize),
        ))
    }

    pub async fn delete(
        state: &AppState,
        user: &AuthUser,
        conversation_id: Uuid,
    ) -> Result<(), ServiceError> {
        let affected = RagConversationRepository::delete_conversation(
            &state.db,
            user.tenant_id(),
            conversation_id,
        )
        .await?;
        if affected == 0 {
            return Err(ServiceError::NotFound(
                "Conversation tidak ditemukan".to_string(),
            ));
        }
        try_audit(
            state,
            user.tenant_id(),
            Some(user.id),
            "conversation.delete",
            "conversation",
            Some(conversation_id),
            serde_json::json!({}),
        )
        .await;
        Ok(())
    }
}
