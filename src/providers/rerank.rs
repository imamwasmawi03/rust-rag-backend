use async_trait::async_trait;
use serde_json::{json, Value};

use crate::providers::error::ProviderError;
use crate::providers::http::{send_json, HttpProviderConfig};
use crate::providers::llm::RerankerProvider;

/// Reranker OpenAI-compatible (`/v1/rerank`) — juga kompatibel dengan API
/// rerank Cohere/Jina/vLLM style.
pub struct OpenAiCompatibleReranker {
    pub config: HttpProviderConfig,
    pub client: reqwest::Client,
    pub model: String,
}

impl OpenAiCompatibleReranker {
    fn build_request(&self, url: &str) -> reqwest::RequestBuilder {
        let mut builder = self
            .client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json");
        if let Some(key) = self.config.api_key.as_ref().filter(|key| !key.is_empty()) {
            builder = builder.header(reqwest::header::AUTHORIZATION, format!("Bearer {key}"));
        }
        builder
    }
}

#[async_trait]
impl RerankerProvider for OpenAiCompatibleReranker {
    fn provider_name(&self) -> &'static str {
        "openai_compatible"
    }

    fn model_name(&self) -> &str {
        &self.model
    }

    async fn rerank(
        &self,
        query: &str,
        documents: &[String],
    ) -> Result<Vec<(usize, f64)>, ProviderError> {
        if query.trim().is_empty() {
            return Err(ProviderError::Config("query rerank kosong".to_string()));
        }
        if documents.is_empty() {
            return Ok(Vec::new());
        }
        self.config.validate()?;

        let url = self.config.endpoint("rerank");
        let payload = json!({
            "model": self.model,
            "query": query,
            "documents": documents,
        });
        let value = send_json(
            &self.config,
            &self.client,
            || self.build_request(&url),
            &payload,
        )
        .await?;

        let results = value
            .get("results")
            .and_then(Value::as_array)
            .or_else(|| value.get("data").and_then(Value::as_array))
            .ok_or_else(|| {
                ProviderError::InvalidResponse("field results tidak ditemukan".to_string())
            })?;

        let mut scores: Vec<(usize, f64)> = Vec::with_capacity(results.len());
        for item in results {
            let index = item.get("index").and_then(Value::as_u64).ok_or_else(|| {
                ProviderError::InvalidResponse("field index tidak ditemukan".to_string())
            })? as usize;
            if index >= documents.len() {
                return Err(ProviderError::InvalidResponse(
                    "index rerank di luar jangkauan".to_string(),
                ));
            }
            let score = item
                .get("relevance_score")
                .or_else(|| item.get("score"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let score = if score.is_finite() { score } else { 0.0 };
            scores.push((index, score));
        }
        if scores.len() != results.len() || scores.is_empty() {
            return Err(ProviderError::InvalidResponse(
                "hasil rerank kosong".to_string(),
            ));
        }
        scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        Ok(scores)
    }

    async fn health_check(&self) -> Result<(), ProviderError> {
        self.config.validate()?;
        // Reranker OpenAI-compatible tidak punya endpoint health khusus;
        // lakukan rerank minimal satu dokumen.
        let documents = vec!["health check".to_string()];
        self.rerank("health check", &documents).await.map(|_| ())
    }
}
