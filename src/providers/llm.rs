use std::pin::Pin;

use async_trait::async_trait;
use futures::Stream;

use crate::providers::error::ProviderError;
use crate::providers::{ChatMessage, LlmRequest, LlmResponse};

/// Potongan respons streaming LLM.
#[derive(Debug, Clone, Default)]
pub struct LlmStreamChunk {
    pub delta: String,
    /// Diisi pada chunk terakhir bila provider melaporkan usage.
    pub prompt_tokens: Option<i32>,
    pub completion_tokens: Option<i32>,
    pub done: bool,
}

pub type LlmStream = Pin<Box<dyn Stream<Item = Result<LlmStreamChunk, ProviderError>> + Send>>;

#[async_trait]
pub trait LlmProvider: Send + Sync {
    fn provider_name(&self) -> &'static str;
    fn model_name(&self) -> &str;

    async fn generate(&self, request: &LlmRequest) -> Result<LlmResponse, ProviderError>;

    /// Streaming SSE/NDJSON. Default: satu chunk berisi hasil `generate`.
    async fn generate_stream(&self, request: &LlmRequest) -> Result<LlmStream, ProviderError> {
        let response = self.generate(request).await?;
        let chunk = LlmStreamChunk {
            delta: response.content,
            prompt_tokens: Some(response.prompt_tokens),
            completion_tokens: Some(response.completion_tokens),
            done: true,
        };
        let stream = futures::stream::iter(vec![Ok(chunk)]);
        Ok(Box::pin(stream))
    }

    async fn health_check(&self) -> Result<(), ProviderError>;
}

#[async_trait]
pub trait EmbeddingProvider: Send + Sync {
    fn provider_name(&self) -> &'static str;
    fn model_name(&self) -> &str;
    fn dimensions(&self) -> usize;

    async fn embed_text(&self, text: &str) -> Result<Vec<f32>, ProviderError>;

    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, ProviderError>;

    async fn health_check(&self) -> Result<(), ProviderError>;
}

#[async_trait]
pub trait RerankerProvider: Send + Sync {
    fn provider_name(&self) -> &'static str;
    fn model_name(&self) -> &str;

    /// Kembalikan skor relevansi per dokumen (urutan sesuai input).
    async fn rerank(
        &self,
        query: &str,
        documents: &[String],
    ) -> Result<Vec<(usize, f64)>, ProviderError>;

    async fn health_check(&self) -> Result<(), ProviderError>;
}

/// Validasi jumlah & dimensi vektor hasil embedding terhadap ruang embedding
/// yang diharapkan. Mencegah vektor dari model/dimensi berbeda masuk ke index.
pub fn validate_embedding_result(
    vectors: &[Vec<f32>],
    expected_count: usize,
    expected_dims: usize,
) -> Result<(), ProviderError> {
    if vectors.len() != expected_count {
        return Err(ProviderError::InvalidResponse(format!(
            "jumlah vektor {} tidak sesuai jumlah input {expected_count}",
            vectors.len()
        )));
    }
    for vector in vectors {
        if vector.len() != expected_dims {
            return Err(ProviderError::ModelMismatch(format!(
                "dimensi vektor {} tidak sesuai dimensi ruang embedding {expected_dims}",
                vector.len()
            )));
        }
        if vector.iter().any(|value| !value.is_finite()) {
            return Err(ProviderError::InvalidResponse(
                "vektor mengandung nilai tidak valid".to_string(),
            ));
        }
    }
    Ok(())
}

/// Perkiraan kasar jumlah token (dipakai bila provider tidak melaporkan usage).
pub fn estimate_tokens(text: &str) -> i32 {
    let chars = text.chars().count();
    ((chars as f64) / 4.0).ceil() as i32
}

/// Helper: normalisasi role pesan agar hanya nilai yang dikenal provider.
pub fn normalize_role(role: &str) -> &'static str {
    match role.trim().to_ascii_lowercase().as_str() {
        "system" => "system",
        "assistant" => "assistant",
        "tool" => "tool",
        _ => "user",
    }
}

/// Helper untuk memastikan pesan tidak kosong.
pub fn validate_messages(messages: &[ChatMessage]) -> Result<(), ProviderError> {
    if messages.is_empty() {
        return Err(ProviderError::Config(
            "messages tidak boleh kosong".to_string(),
        ));
    }
    if messages
        .iter()
        .any(|message| message.content.trim().is_empty())
    {
        return Err(ProviderError::Config(
            "konten pesan tidak boleh kosong".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedding_validation_catches_count_dims_and_nan() {
        let ok = vec![vec![0.1, 0.2, 0.3]];
        assert!(validate_embedding_result(&ok, 1, 3).is_ok());

        let wrong_count = validate_embedding_result(&ok, 2, 3).unwrap_err();
        assert!(matches!(wrong_count, ProviderError::InvalidResponse(_)));

        let wrong_dims = validate_embedding_result(&ok, 1, 4).unwrap_err();
        assert!(matches!(wrong_dims, ProviderError::ModelMismatch(_)));

        let nan = vec![vec![f32::NAN, 0.0, 0.0]];
        assert!(validate_embedding_result(&nan, 1, 3).is_err());
    }

    #[test]
    fn role_normalization_and_message_validation() {
        assert_eq!(normalize_role("SYSTEM"), "system");
        assert_eq!(normalize_role("human"), "user");
        assert_eq!(normalize_role("assistant"), "assistant");
        assert!(validate_messages(&[]).is_err());
        assert!(validate_messages(&[ChatMessage::user("  ")]).is_err());
        assert!(validate_messages(&[ChatMessage::user("halo")]).is_ok());
    }

    #[test]
    fn token_estimate_is_positive_for_text() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
    }
}
