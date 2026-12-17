//! Konstruksi provider dari konfigurasi yang sudah di-resolve (`RagProviderService`).
//!
//! Modul ini satu-satunya tempat yang memetakan nama provider (ollama /
//! openai_compatible) ke implementasi trait. Service layer tidak pernah
//! menyentuh reqwest atau format wire provider.

use std::sync::Arc;

use crate::providers::error::ProviderError;
use crate::providers::http::HttpProviderConfig;
use crate::providers::llm::{EmbeddingProvider, LlmProvider, RerankerProvider};
use crate::providers::ollama::OllamaProvider;
use crate::providers::openai::OpenAiCompatibleProvider;
use crate::providers::rerank::OpenAiCompatibleReranker;
use crate::services::rag_provider_service::ResolvedProviderConfig;

fn transport(resolved: &ResolvedProviderConfig) -> HttpProviderConfig {
    HttpProviderConfig {
        base_url: resolved.base_url.clone(),
        api_key: resolved.api_key.clone(),
        timeout: std::time::Duration::from_secs(resolved.timeout_secs.max(1)),
        max_retries: resolved.max_retries,
    }
}

fn unsupported(provider: &str) -> ProviderError {
    ProviderError::Config(format!("provider tidak didukung: {provider}"))
}

/// Bangun LLM provider. `kind` tidak dipakai untuk memilih implementasi,
/// hanya nama provider.
pub fn build_llm(
    resolved: &ResolvedProviderConfig,
    client: reqwest::Client,
) -> Result<Arc<dyn LlmProvider>, ProviderError> {
    let config = transport(resolved);
    config.validate()?;
    match resolved.provider.to_ascii_lowercase().as_str() {
        "ollama" => Ok(Arc::new(OllamaProvider {
            config,
            client,
            model: resolved.model.clone(),
            dimensions: 0,
        })),
        "openai_compatible" => Ok(Arc::new(OpenAiCompatibleProvider {
            config,
            client,
            model: resolved.model.clone(),
            dimensions: 0,
        })),
        other => Err(unsupported(other)),
    }
}

pub fn build_embedding(
    resolved: &ResolvedProviderConfig,
    dimensions: usize,
    client: reqwest::Client,
) -> Result<Arc<dyn EmbeddingProvider>, ProviderError> {
    let config = transport(resolved);
    config.validate()?;
    if dimensions == 0 {
        return Err(ProviderError::Config(
            "dimensi embedding harus lebih dari 0".to_string(),
        ));
    }
    match resolved.provider.to_ascii_lowercase().as_str() {
        "ollama" => Ok(Arc::new(OllamaProvider {
            config,
            client,
            model: resolved.model.clone(),
            dimensions,
        })),
        "openai_compatible" => Ok(Arc::new(OpenAiCompatibleProvider {
            config,
            client,
            model: resolved.model.clone(),
            dimensions,
        })),
        other => Err(unsupported(other)),
    }
}

pub fn build_reranker(
    resolved: &ResolvedProviderConfig,
    client: reqwest::Client,
) -> Result<Arc<dyn RerankerProvider>, ProviderError> {
    let config = transport(resolved);
    config.validate()?;
    match resolved.provider.to_ascii_lowercase().as_str() {
        "openai_compatible" => Ok(Arc::new(OpenAiCompatibleReranker {
            config,
            client,
            model: resolved.model.clone(),
        })),
        other => Err(unsupported(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolved(provider: &str) -> ResolvedProviderConfig {
        ResolvedProviderConfig {
            provider: provider.to_string(),
            base_url: "http://127.0.0.1:9".to_string(),
            api_key: None,
            model: "m".to_string(),
            dimensions: Some(768),
            timeout_secs: 5,
            max_retries: 0,
        }
    }

    #[test]
    fn builders_select_expected_provider() {
        let client = reqwest::Client::new();
        let llm = build_llm(&resolved("ollama"), client.clone()).unwrap();
        assert_eq!(llm.provider_name(), "ollama");
        let llm = build_llm(&resolved("openai_compatible"), client.clone()).unwrap();
        assert_eq!(llm.provider_name(), "openai_compatible");

        let embed = build_embedding(&resolved("ollama"), 768, client.clone()).unwrap();
        assert_eq!(embed.dimensions(), 768);
        assert!(build_embedding(&resolved("ollama"), 0, client.clone()).is_err());

        let rerank = build_reranker(&resolved("openai_compatible"), client.clone()).unwrap();
        assert_eq!(rerank.provider_name(), "openai_compatible");
        assert!(build_reranker(&resolved("ollama"), client).is_err());

        assert!(build_llm(&resolved("unknown"), reqwest::Client::new()).is_err());
    }
}
