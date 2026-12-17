//! Layer provider AI (LLM, embedding, reranker).
//!
//! Semua akses jaringan ke Ollama / OpenAI-compatible berada di modul ini;
//! service layer hanya berbicara lewat trait. API key hanya hidup di memori
//! dalam `ResolvedProviderConfig` dan tidak pernah dicetak/di-serialisasi.

pub mod embedding;
pub mod error;
pub mod http;
pub mod llm;
pub mod ollama;
pub mod openai;
pub mod rerank;

pub use error::ProviderError;

/// Pesan yang dipakai bersama. `role`: system | user | assistant.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".to_string(),
            content: content.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct LlmRequest {
    pub messages: Vec<ChatMessage>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<i32>,
    /// Instruksi format JSON (mis. `{"type":"json_object"}`). Saat ini hanya
    /// dipakai provider OpenAI-compatible.
    pub json_response: bool,
}

impl LlmRequest {
    pub fn new(messages: Vec<ChatMessage>) -> Self {
        Self {
            messages,
            temperature: None,
            max_tokens: None,
            json_response: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct LlmResponse {
    pub content: String,
    pub model: String,
    pub prompt_tokens: i32,
    pub completion_tokens: i32,
}

#[derive(Debug, Clone)]
pub struct EmbeddingResponse {
    pub embeddings: Vec<Vec<f32>>,
    pub model: String,
    /// Perkiraan token yang dipakai (dari API bila tersedia, atau estimasi).
    pub embedding_tokens: i32,
}

#[derive(Debug, Clone)]
pub struct RerankRequest {
    pub query: String,
    pub documents: Vec<String>,
    pub top_n: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct RerankResult {
    /// `(original_index, relevance_score)` terurut menurun.
    pub scores: Vec<(usize, f64)>,
    pub model: String,
}
