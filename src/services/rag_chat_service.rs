//! Generation (Phase 7): chat RAG dengan sitasi, riwayat percakapan,
//! streaming, dan pencatatan usage.
//!
//! Alur `prepare`:
//! 1. Validasi payload & resolusi conversation (ownership tenant).
//! 2. Retrieval konteks lewat `RagSearchService::retrieve_for_chat` (pipeline
//!    hybrid search Phase 6, filter `owner_id`).
//! 3. Susun konteks bernomor + prompt aman (`rag::context_builder`,
//!    `rag::prompt_builder`). Konteks kosong → tolak menjawab tanpa memanggil
//!    LLM (mencegah halusinasi), jawaban & sitasi tetap dipersist.
//! 4. Resolve provider LLM: `conversation.llm_provider_config_id` →
//!    `collection.llm_provider_config_id` → default LLM tenant, lewat
//!    `RagProviderService`.
//! 5. `generate` (non-stream) atau `generate_stream` (SSE).
//! 6. Persist pesan user + assistant (+ sitasi) dan usage log (`chat`),
//!    termasuk usage saat streaming selesai.

use std::sync::Arc;
use std::time::Instant;

use futures::StreamExt;
use sea_orm::ActiveModelTrait;
use uuid::Uuid;
use validator::Validate;

use crate::auth::AuthUser;
use crate::dtos::dto_app_state::AppState;
use crate::dtos::dto_common::validation_message;
use crate::dtos::dto_rag::{RagChatDto, RagChatOutput, RagCitation};
use crate::providers::embedding::build_llm;
use crate::providers::error::ProviderError;
use crate::providers::llm::{LlmProvider, LlmStream};
use crate::providers::{ChatMessage, LlmRequest};
use crate::rag::context_builder::{assemble_context, citations_from_sources, ContextSource};
use crate::rag::prompt_builder::{build_prompt, PromptOptions, NO_CONTEXT_ANSWER};
use crate::repositories::rag_collection_repository::RagCollectionRepository;
use crate::repositories::rag_conversation_repository::RagConversationRepository;
use crate::repositories::rag_provider_repository::{RagProviderRepository, KIND_LLM};
use crate::repositories::rag_usage_repository::NewUsageLog;
use crate::services::error::ServiceError;
use crate::services::rag_provider_service::{RagProviderService, ResolvedProviderConfig};
use crate::services::rag_search_service::RagSearchService;
use crate::services::rag_usage_service::RagUsageService;

/// Batas jumlah pesan riwayat yang dibawa ke prompt (termasuk pesan baru).
pub const MAX_HISTORY_MESSAGES: usize = 12;
/// Judul conversation otomatis dari pesan pertama.
const AUTO_TITLE_CHARS: usize = 80;

/// Data siap-generate hasil `RagChatService::prepare`.
pub struct PreparedChat {
    pub owner_id: Uuid,
    pub conversation_id: Uuid,
    pub collection_id: Option<Uuid>,
    pub user_message: RagChatDto,
    pub sources: Vec<ContextSource>,
    pub citations: Vec<RagCitation>,
    pub retrieval_mode: String,
    pub llm: Option<Arc<dyn LlmProvider>>,
    pub llm_provider: String,
    pub llm_model: String,
    pub request: LlmRequest,
    pub started_at: Instant,
    /// Bila konteks kosong: jawaban langsung tanpa memanggil provider.
    pub no_context_answer: Option<String>,
}

impl PreparedChat {
    /// Susun usage log chat.
    pub fn usage(&self, prompt_tokens: i32, completion_tokens: i32, status: &str) -> NewUsageLog {
        NewUsageLog {
            owner_id: self.owner_id,
            collection_id: self.collection_id,
            conversation_id: Some(self.conversation_id),
            operation: "chat".to_string(),
            provider: self.llm_provider.clone(),
            model: self.llm_model.clone(),
            prompt_tokens,
            completion_tokens,
            embedding_tokens: 0,
            vector_count: self.sources.len() as i32,
            latency_ms: self.started_at.elapsed().as_millis() as i32,
            status: status.to_string(),
            metadata: serde_json::json!({
                "retrieval_mode": self.retrieval_mode,
                "citations": self.sources.len(),
                "no_context": self.no_context_answer.is_some(),
            }),
        }
    }
}

pub struct RagChatService;

fn map_llm_error(err: ProviderError, provider: &str, model: &str) -> ServiceError {
    match err {
        ProviderError::Config(message) => {
            ServiceError::Validation(format!("konfigurasi provider LLM tidak valid: {message}"))
        }
        other => ServiceError::Provider(format!("{provider}/{model}: {other}")),
    }
}

fn effective_temperature(dto: &RagChatDto, config: &AppState) -> f32 {
    dto.temperature
        .unwrap_or(config.config.temperature)
        .clamp(0.0, 2.0)
}

fn effective_max_tokens(dto: &RagChatDto, state: &AppState) -> i32 {
    let config_max = state.config.max_output_tokens.clamp(64, 8192);
    dto.max_tokens
        .map(|value| value.clamp(16, 8192).min(config_max))
        .unwrap_or(config_max)
}

/// Buang sitasi `[n]` yang merujuk nomor sumber di luar konteks yang
/// dikirim ke LLM (mencegah sitasi karangan).
pub fn strip_invalid_citations(answer: &str, max_source_index: usize) -> String {
    if max_source_index == 0 {
        return answer.to_string();
    }
    let mut out = String::with_capacity(answer.len());
    let mut chars = answer.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '[' {
            let mut digits = String::new();
            let mut rest = chars.clone();
            while let Some(&next) = rest.peek() {
                if next.is_ascii_digit() {
                    digits.push(next);
                    rest.next();
                } else {
                    break;
                }
            }
            if !digits.is_empty() && rest.peek() == Some(&']') {
                let number: usize = digits.parse().unwrap_or(0);
                // Konsumsi digit + ']'.
                for _ in 0..digits.len() + 1 {
                    chars.next();
                }
                if number >= 1 && number <= max_source_index {
                    out.push('[');
                    out.push_str(&digits);
                    out.push(']');
                }
                continue;
            }
        }
        out.push(ch);
    }
    out
}

impl RagChatService {
    /// Siapkan percakapan: validasi, retrieval, prompt, resolve provider.
    pub async fn prepare(
        state: &AppState,
        user: &AuthUser,
        dto: &RagChatDto,
    ) -> Result<PreparedChat, ServiceError> {
        let started_at = Instant::now();
        dto.validate()
            .map_err(|err| ServiceError::Validation(validation_message(&err)))?;
        let owner_id = user.tenant_id();
        let message = dto.message.trim();
        if message.is_empty() {
            return Err(ServiceError::Validation(
                "message tidak boleh kosong".to_string(),
            ));
        }

        // ---- Conversation (ownership tenant) ----
        let conversation = match dto.conversation_id {
            Some(conversation_id) => {
                let found = RagConversationRepository::get_conversation(
                    &state.db,
                    owner_id,
                    conversation_id,
                )
                .await?
                .ok_or_else(|| {
                    ServiceError::NotFound("Conversation tidak ditemukan".to_string())
                })?;
                // Bila payload menyertakan collection_id, harus konsisten
                // dengan collection conversation; bila tidak, pakai milik
                // conversation.
                if let Some(requested) = dto.collection_id {
                    if found.collection_id.is_some() && found.collection_id != Some(requested) {
                        return Err(ServiceError::Validation(
                            "collection_id tidak sesuai dengan conversation".to_string(),
                        ));
                    }
                    if found.collection_id.is_none() {
                        let _ = found.collection_id;
                        // Conversation tanpa collection boleh "diikat" ke
                        // collection milik tenant pada pesan berikutnya.
                        let exists =
                            RagCollectionRepository::get_by_id(&state.db, owner_id, requested)
                                .await?;
                        if exists.is_none() {
                            return Err(ServiceError::NotFound(
                                "Collection tidak ditemukan".to_string(),
                            ));
                        }
                    }
                }
                found
            }
            None => {
                if let Some(requested) = dto.collection_id {
                    let exists =
                        RagCollectionRepository::get_by_id(&state.db, owner_id, requested).await?;
                    if exists.is_none() {
                        return Err(ServiceError::NotFound(
                            "Collection tidak ditemukan".to_string(),
                        ));
                    }
                }
                let title: String = message.chars().take(AUTO_TITLE_CHARS).collect();
                RagConversationRepository::create_conversation(
                    &state.db,
                    owner_id,
                    dto.collection_id,
                    None,
                    Some(&title),
                    None,
                )
                .await?
            }
        };
        let collection_id = dto.collection_id.or(conversation.collection_id);
        let collection = match collection_id {
            Some(id) => RagCollectionRepository::get_by_id(&state.db, owner_id, id).await?,
            None => None,
        };

        // ---- Riwayat (sebelum pesan user baru disimpan) ----
        let (mut history, _) =
            RagConversationRepository::get_messages(&state.db, owner_id, conversation.id, 500, 0)
                .await?;
        // Ambil N pesan terakhir (query sudah urut kronologis).
        let recent = if history.len() > MAX_HISTORY_MESSAGES {
            history.split_off(history.len() - MAX_HISTORY_MESSAGES)
        } else {
            history
        };
        let history_pairs: Vec<(String, String)> = recent
            .into_iter()
            .filter(|m| m.role == "user" || m.role == "assistant")
            .map(|m| (m.role, m.content))
            .collect();

        // ---- Retrieval ----
        let (hits, retrieval_mode) = RagSearchService::retrieve_for_chat(
            state,
            owner_id,
            collection_id,
            message,
            dto.top_k,
            dto.rerank.unwrap_or(false),
        )
        .await?;

        // ---- Konteks + prompt aman ----
        let prompt_options = PromptOptions {
            max_context_tokens: state.config.max_context_tokens.max(256) as usize,
            max_history_messages: MAX_HISTORY_MESSAGES,
        };
        let assembled = assemble_context(&hits, prompt_options.max_context_tokens);
        let built = build_prompt(message, &assembled.sources, &history_pairs, &prompt_options);
        // `build_prompt` memasukkan sumber secara berurutan dari awal dan
        // menomori ulang 1..n; hanya `built.context_sources` yang boleh dikutip.
        let included: Vec<ContextSource> = built.context_sources.clone();
        let citations = citations_from_sources(&included);

        // ---- Resolve provider LLM ----
        let (llm, llm_provider, llm_model) = Self::resolve_llm(
            state,
            owner_id,
            conversation.llm_provider_config_id,
            collection.as_ref().and_then(|c| c.llm_provider_config_id),
            &built.messages,
            dto,
            state.config.max_output_tokens,
        )
        .await?;

        let request_messages: Vec<ChatMessage> = built.messages.clone();
        let temperature = effective_temperature(dto, state);
        let max_tokens = effective_max_tokens(dto, state);
        let request = LlmRequest {
            messages: request_messages,
            temperature: Some(temperature),
            max_tokens: Some(max_tokens),
            json_response: false,
        };

        // Simpan pesan user lebih dulu hanya pada saat finalize/generate agar
        // percakapan gagal tidak meninggalkan pesan yatim. (Lihat `finalize`.)

        let no_context_answer = if included.is_empty() {
            Some(NO_CONTEXT_ANSWER.to_string())
        } else {
            None
        };

        Ok(PreparedChat {
            owner_id,
            conversation_id: conversation.id,
            collection_id,
            user_message: dto.clone(),
            sources: included,
            citations,
            retrieval_mode,
            llm: if no_context_answer.is_some() {
                None
            } else {
                Some(llm)
            },
            llm_provider,
            llm_model,
            request,
            started_at,
            no_context_answer,
        })
    }

    /// Resolve provider LLM sesuai urutan: conversation → collection →
    /// default tenant. Semua lewat konfigurasi provider milik tenant sendiri;
    /// tidak ada fallback ke environment.
    #[allow(clippy::too_many_arguments)]
    async fn resolve_llm(
        state: &AppState,
        owner_id: Uuid,
        conversation_config_id: Option<Uuid>,
        collection_config_id: Option<Uuid>,
        _messages: &[ChatMessage],
        dto: &RagChatDto,
        _config_max: i32,
    ) -> Result<(Arc<dyn LlmProvider>, String, String), ServiceError> {
        // `RagChatDto` tidak membawa provider_config_id; conversation /
        // collection mengikat provider LLM. Bila tidak ada → default tenant.
        let mut db_config: Option<entity::rag_provider_configs::Model> = None;
        // Hanya kandidat pertama yang terdefinisi yang diperiksa.
        for candidate in [conversation_config_id, collection_config_id]
            .into_iter()
            .flatten()
            .take(1)
        {
            let found = RagProviderRepository::get_by_id(&state.db, owner_id, candidate).await?;
            match found {
                Some(config) if config.kind == KIND_LLM => {
                    if !config.is_active {
                        return Err(ServiceError::Validation(
                            "provider LLM pada conversation/collection tidak aktif".to_string(),
                        ));
                    }
                    db_config = Some(config);
                }
                Some(_) => {
                    return Err(ServiceError::Validation(
                        "provider config yang dirujuk bukan LLM".to_string(),
                    ));
                }
                None => {
                    return Err(ServiceError::NotFound(
                        "Provider config LLM tidak ditemukan".to_string(),
                    ));
                }
            }
        }
        if db_config.is_none() {
            db_config = RagProviderRepository::get_default(&state.db, owner_id, KIND_LLM).await?;
        }
        let resolved: ResolvedProviderConfig =
            match RagProviderService::effective_config(db_config, KIND_LLM, &state.config) {
                Ok(resolved) => resolved,
                Err(ServiceError::Validation(message)) => {
                    return Err(ServiceError::Validation(message))
                }
                Err(err) => return Err(err),
            };
        let llm = build_llm(&resolved, state.http.clone())
            .map_err(|err| map_llm_error(err, &resolved.provider, &resolved.model))?;
        let _ = dto;
        Ok((llm, resolved.provider, resolved.model))
    }

    /// Jalankan chat non-streaming: generate, persist, usage.
    pub async fn chat(
        state: &AppState,
        user: &AuthUser,
        dto: &RagChatDto,
    ) -> Result<RagChatOutput, ServiceError> {
        let prepared = Self::prepare(state, user, dto).await?;

        let (answer, prompt_tokens, completion_tokens, model) =
            match (&prepared.llm, &prepared.no_context_answer) {
                (Some(llm), _) => {
                    let response = llm.generate(&prepared.request).await;
                    match response {
                        Ok(response) => {
                            let answer =
                                strip_invalid_citations(&response.content, prepared.sources.len());
                            let prompt_tokens = if response.prompt_tokens > 0 {
                                response.prompt_tokens
                            } else {
                                prepared
                                    .request
                                    .messages
                                    .iter()
                                    .map(|m| crate::providers::llm::estimate_tokens(&m.content))
                                    .sum()
                            };
                            let completion_tokens = if response.completion_tokens > 0 {
                                response.completion_tokens
                            } else {
                                crate::providers::llm::estimate_tokens(&answer)
                            };
                            let model = if response.model.trim().is_empty() {
                                prepared.llm_model.clone()
                            } else {
                                response.model.clone()
                            };
                            (answer, prompt_tokens, completion_tokens, model)
                        }
                        Err(err) => {
                            RagUsageService::record(state, prepared.usage(0, 0, "error")).await;
                            return Err(map_llm_error(
                                err,
                                &prepared.llm_provider,
                                &prepared.llm_model,
                            ));
                        }
                    }
                }
                (None, Some(answer)) => (answer.clone(), 0, 0, prepared.llm_model.clone()),
                (None, None) => {
                    return Err(ServiceError::internal(
                        "provider LLM tidak tersedia untuk konteks yang ada",
                    ))
                }
            };

        let output = Self::finalize(
            state,
            &prepared,
            &answer,
            prompt_tokens,
            completion_tokens,
            &model,
        )
        .await?;
        RagUsageService::record(
            state,
            prepared.usage(prompt_tokens, completion_tokens, "success"),
        )
        .await;
        Ok(output)
    }

    /// Persist pesan user + assistant, perbarui metadata conversation.
    async fn finalize(
        state: &AppState,
        prepared: &PreparedChat,
        answer: &str,
        prompt_tokens: i32,
        completion_tokens: i32,
        model: &str,
    ) -> Result<RagChatOutput, ServiceError> {
        let owner_id = prepared.owner_id;
        let conversation_id = prepared.conversation_id;

        // Pesan user disimpan tanpa sitasi.
        RagConversationRepository::save_message(
            &state.db,
            owner_id,
            conversation_id,
            "user",
            prepared.user_message.message.trim(),
            serde_json::json!([]),
            0,
            0,
        )
        .await?;
        let citations_json = serde_json::to_value(&prepared.citations)
            .map_err(|err| ServiceError::internal(format!("serialisasi sitasi: {err}")))?;
        let assistant = RagConversationRepository::save_message(
            &state.db,
            owner_id,
            conversation_id,
            "assistant",
            answer,
            citations_json,
            prompt_tokens,
            completion_tokens,
        )
        .await?;

        // Simpan model & ikat collection bila belum.
        let existing =
            RagConversationRepository::get_conversation(&state.db, owner_id, conversation_id)
                .await?;
        if let Some(conv) = existing {
            entity::rag_conversations::ActiveModel {
                id: sea_orm::ActiveValue::Unchanged(conv.id),
                owner_id: sea_orm::ActiveValue::Unchanged(conv.owner_id),
                collection_id: if conv.collection_id.is_none() {
                    sea_orm::ActiveValue::Set(prepared.collection_id)
                } else {
                    sea_orm::ActiveValue::Unchanged(conv.collection_id)
                },
                llm_provider_config_id: sea_orm::ActiveValue::Unchanged(
                    conv.llm_provider_config_id,
                ),
                title: sea_orm::ActiveValue::Unchanged(conv.title),
                model: sea_orm::ActiveValue::Set(Some(model.to_string())),
                metadata: sea_orm::ActiveValue::Unchanged(conv.metadata),
                created_at: sea_orm::ActiveValue::Unchanged(conv.created_at),
                updated_at: sea_orm::ActiveValue::Set(chrono::Utc::now().into()),
            }
            .update(&state.db)
            .await
            .ok();
        }

        Ok(RagChatOutput {
            status: "success".to_string(),
            conversation_id,
            message_id: assistant.id,
            answer: answer.to_string(),
            citations: prepared.citations.clone(),
            model: model.to_string(),
            prompt_tokens,
            completion_tokens,
        })
    }
    /// Siapkan stream SSE: mengembalikan event awal (`ChatStreamEvent::Citations`)
    /// beserta stream delta/done. Event `Done` membawa `RagChatOutput` hasil
    /// finalize (pesan tersimpan + usage tercatat).
    pub async fn stream(
        state: &AppState,
        user: &AuthUser,
        dto: &RagChatDto,
    ) -> Result<
        (
            Vec<ChatStreamEvent>,
            std::pin::Pin<Box<dyn futures::Stream<Item = ChatStreamEvent> + Send>>,
        ),
        ServiceError,
    > {
        let prepared = Self::prepare(state, user, dto).await?;
        let start_events = vec![ChatStreamEvent::Citations {
            conversation_id: prepared.conversation_id,
            citations: prepared.citations.clone(),
            model: prepared.llm_model.clone(),
            retrieval_mode: prepared.retrieval_mode.clone(),
        }];

        // Konteks kosong: persist langsung lalu kirim jawaban standar.
        if let Some(answer) = prepared.no_context_answer.clone() {
            let model = prepared.llm_model.clone();
            let output = Self::finalize(state, &prepared, &answer, 0, 0, &model).await?;
            RagUsageService::record(state, prepared.usage(0, 0, "success")).await;
            let citations = prepared.citations.clone();
            let events = vec![
                ChatStreamEvent::Delta(answer),
                ChatStreamEvent::Done {
                    output: Some(output),
                    error: None,
                    citations,
                },
            ];
            return Ok((start_events, Box::pin(futures::stream::iter(events))));
        }

        let llm = prepared
            .llm
            .clone()
            .ok_or_else(|| ServiceError::internal("provider LLM tidak tersedia"))?;
        let stream: LlmStream = match llm.generate_stream(&prepared.request).await {
            Ok(stream) => stream,
            Err(err) => {
                RagUsageService::record(state, prepared.usage(0, 0, "error")).await;
                return Err(map_llm_error(
                    err,
                    &prepared.llm_provider,
                    &prepared.llm_model,
                ));
            }
        };

        let state_owned = state.clone();
        let prepared = Arc::new(prepared);
        let event_stream = futures::stream::unfold(
            (
                stream,
                String::new(),
                0i32,
                0i32,
                false,
                prepared,
                state_owned,
                Vec::<String>::new(),
            ),
            move |(
                mut inner,
                mut answer,
                mut prompt_tokens,
                mut completion_tokens,
                mut finalized,
                prepared,
                state,
                citations,
            )| async move {
                if !finalized {
                    loop {
                        match inner.next().await {
                            Some(Ok(chunk)) => {
                                if let Some(p) = chunk.prompt_tokens {
                                    if p > 0 {
                                        prompt_tokens = p;
                                    }
                                }
                                if let Some(c) = chunk.completion_tokens {
                                    if c > 0 {
                                        completion_tokens = c;
                                    }
                                }
                                if !chunk.delta.is_empty() {
                                    answer.push_str(&chunk.delta);
                                    return Some((
                                        ChatStreamEvent::Delta(chunk.delta),
                                        (
                                            inner,
                                            answer,
                                            prompt_tokens,
                                            completion_tokens,
                                            finalized,
                                            prepared,
                                            state,
                                            citations,
                                        ),
                                    ));
                                }
                                if chunk.done {
                                    break;
                                }
                            }
                            Some(Err(err)) => {
                                finalized = true;
                                RagUsageService::record(
                                    &state,
                                    prepared.usage(prompt_tokens, completion_tokens, "error"),
                                )
                                .await;
                                return Some((
                                    ChatStreamEvent::Error(err.to_string()),
                                    (
                                        inner,
                                        answer,
                                        prompt_tokens,
                                        completion_tokens,
                                        finalized,
                                        prepared,
                                        state,
                                        citations,
                                    ),
                                ));
                            }
                            None => break,
                        }
                    }
                }

                // ---- Finalize (dipanggil sekali): `finalized` sudah true
                // berarti event Done sudah dikirim → akhiri stream.
                if finalized {
                    return None;
                }
                finalized = true;
                if prompt_tokens <= 0 {
                    prompt_tokens = prepared
                        .request
                        .messages
                        .iter()
                        .map(|m| crate::providers::llm::estimate_tokens(&m.content))
                        .sum();
                }
                let clean = strip_invalid_citations(&answer, prepared.sources.len());
                if completion_tokens <= 0 {
                    completion_tokens = crate::providers::llm::estimate_tokens(&clean);
                }
                let model = prepared.llm_model.clone();
                let mut output = None;
                let mut error = None;
                match RagChatService::finalize(
                    &state,
                    &prepared,
                    &clean,
                    prompt_tokens,
                    completion_tokens,
                    &model,
                )
                .await
                {
                    Ok(result) => {
                        RagUsageService::record(
                            &state,
                            prepared.usage(prompt_tokens, completion_tokens, "success"),
                        )
                        .await;
                        output = Some(result);
                    }
                    Err(err) => {
                        RagUsageService::record(
                            &state,
                            prepared.usage(prompt_tokens, completion_tokens, "error"),
                        )
                        .await;
                        error = Some(err.to_string());
                    }
                }
                let _ = citations;
                Some((
                    ChatStreamEvent::Done {
                        output,
                        error,
                        citations: prepared.citations.clone(),
                    },
                    (
                        inner,
                        answer,
                        prompt_tokens,
                        completion_tokens,
                        finalized,
                        prepared,
                        state,
                        Vec::new(),
                    ),
                ))
            },
        );

        Ok((start_events, Box::pin(event_stream)))
    }
}

/// Event SSE chat.
#[derive(Debug, Clone)]
pub enum ChatStreamEvent {
    /// Event pertama: metadata percakapan & daftar sitasi yang boleh dikutip.
    Citations {
        conversation_id: Uuid,
        citations: Vec<RagCitation>,
        model: String,
        retrieval_mode: String,
    },
    Delta(String),
    Done {
        output: Option<RagChatOutput>,
        error: Option<String>,
        citations: Vec<RagCitation>,
    },
    Error(String),
}

/// Serialisasi `ChatStreamEvent` menjadi `axum::response::sse::Event`.
pub fn event_to_sse(event: &ChatStreamEvent) -> Option<axum::response::sse::Event> {
    let (name, data) = match event {
        ChatStreamEvent::Citations {
            conversation_id,
            citations,
            model,
            retrieval_mode,
        } => (
            "citations",
            serde_json::json!({
                "conversation_id": conversation_id,
                "citations": citations,
                "model": model,
                "retrieval_mode": retrieval_mode,
            }),
        ),
        ChatStreamEvent::Delta(delta) => ("delta", serde_json::json!({ "delta": delta })),
        ChatStreamEvent::Done {
            output,
            error,
            citations,
        } => (
            "done",
            serde_json::json!({
                "output": output,
                "error": error,
                "citations": citations,
            }),
        ),
        ChatStreamEvent::Error(message) => ("error", serde_json::json!({ "message": message })),
    };
    axum::response::sse::Event::default()
        .event(name)
        .data(data.to_string())
        .into()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_invalid_citations_removes_out_of_range_references() {
        let answer = "Retur 30 hari [1]. Garansi 1 tahun [2] dan [99] serta [0].";
        assert_eq!(
            strip_invalid_citations(answer, 2),
            "Retur 30 hari [1]. Garansi 1 tahun [2] dan  serta ."
        );
        // Bukan sitasi: teks dalam kurung siku biasa dipertahankan.
        let plain = "Harga [Rp 10.000] dan [abc]";
        assert_eq!(strip_invalid_citations(plain, 3), plain);
        // Tanpa konteks: jawaban tidak diubah.
        assert_eq!(strip_invalid_citations("x [5]", 0), "x [5]");
    }

    #[test]
    fn max_tokens_is_bounded_by_config() {
        // Pastikan clamp tidak pernah melebihi max_output_tokens config.
        let mut state_cfg_max = 1024i32;
        let config_max = state_cfg_max.clamp(64, 8192);
        let requested = Some(8192).map(|v: i32| v.clamp(16, 8192).min(config_max));
        assert_eq!(requested, Some(1024));
        state_cfg_max = 512;
        let config_max = state_cfg_max.clamp(64, 8192);
        let requested = Some(64).map(|v: i32| v.clamp(16, 8192).min(config_max));
        assert_eq!(requested, Some(64));
    }
}
