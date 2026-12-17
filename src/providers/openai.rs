use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{json, Value};

use crate::providers::error::ProviderError;
use crate::providers::http::{get_json, send_json, HttpProviderConfig};
use crate::providers::llm::{
    estimate_tokens, normalize_role, validate_messages, EmbeddingProvider, LlmProvider, LlmStream,
    LlmStreamChunk,
};
use crate::providers::{EmbeddingResponse, LlmRequest, LlmResponse};

/// Provider kompatibel OpenAI (OpenAI, Azure-compatible gateway, vLLM, dsb).
pub struct OpenAiCompatibleProvider {
    pub config: HttpProviderConfig,
    pub client: reqwest::Client,
    pub model: String,
    pub dimensions: usize,
}

impl OpenAiCompatibleProvider {
    fn auth_header(&self) -> Option<(&'static str, String)> {
        self.config
            .api_key
            .as_ref()
            .filter(|key| !key.is_empty())
            .map(|key| ("Authorization", format!("Bearer {key}")))
    }

    fn build_request(&self, url: &str, body: &[u8], stream: bool) -> reqwest::RequestBuilder {
        let mut builder = self
            .client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.to_vec());
        if let Some((name, value)) = self.auth_header() {
            builder = builder.header(name, value);
        }
        if stream {
            builder = builder.header(reqwest::header::ACCEPT, "text/event-stream");
        }
        builder
    }
}

fn chat_messages(request: &LlmRequest) -> Vec<Value> {
    request
        .messages
        .iter()
        .map(|message| {
            json!({
                "role": normalize_role(&message.role),
                "content": message.content,
            })
        })
        .collect()
}

#[async_trait]
impl LlmProvider for OpenAiCompatibleProvider {
    fn provider_name(&self) -> &'static str {
        "openai_compatible"
    }

    fn model_name(&self) -> &str {
        &self.model
    }

    async fn generate(&self, request: &LlmRequest) -> Result<LlmResponse, ProviderError> {
        validate_messages(&request.messages)?;
        self.config.validate()?;

        let url = self.config.endpoint("chat/completions");
        let mut payload = json!({
            "model": self.model,
            "messages": chat_messages(request),
            "stream": false,
        });
        if let Some(temperature) = request.temperature {
            payload["temperature"] = json!(temperature);
        }
        if let Some(max_tokens) = request.max_tokens {
            payload["max_tokens"] = json!(max_tokens);
        }
        if request.json_response {
            payload["response_format"] = json!({ "type": "json_object" });
        }

        let value = send_json(
            &self.config,
            &self.client,
            || self.build_request(&url, b"", false),
            &payload,
        )
        .await?;

        let content = value
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ProviderError::InvalidResponse(
                    "field choices[0].message.content tidak ditemukan".to_string(),
                )
            })?
            .to_string();

        Ok(LlmResponse {
            content,
            model: value
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or(&self.model)
                .to_string(),
            prompt_tokens: value
                .pointer("/usage/prompt_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32,
            completion_tokens: value
                .pointer("/usage/completion_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32,
        })
    }

    async fn generate_stream(&self, request: &LlmRequest) -> Result<LlmStream, ProviderError> {
        validate_messages(&request.messages)?;
        self.config.validate()?;

        let url = self.config.endpoint("chat/completions");
        let mut payload = json!({
            "model": self.model,
            "messages": chat_messages(request),
            "stream": true,
            "stream_options": { "include_usage": true },
        });
        if let Some(temperature) = request.temperature {
            payload["temperature"] = json!(temperature);
        }
        if let Some(max_tokens) = request.max_tokens {
            payload["max_tokens"] = json!(max_tokens);
        }
        let body_bytes = serde_json::to_vec(&payload)
            .map_err(|_| ProviderError::Config("gagal menyusun body JSON".to_string()))?;

        let response = self
            .config
            .send_with_retry(&self.client, || self.build_request(&url, &body_bytes, true))
            .await?;

        // SSE: baris `data: {...}` diakhiri `data: [DONE]`.
        let byte_stream = response.bytes_stream();
        let initial_state = StreamState::default();
        let stream = futures::stream::unfold(
            (byte_stream, String::new(), initial_state),
            |(mut bytes, mut buffer, mut state)| async move {
                loop {
                    if state.done {
                        return None;
                    }
                    if let Some(position) = buffer.find('\n') {
                        let line = buffer[..position].trim().to_string();
                        buffer.drain(..=position);
                        if line.is_empty() || line.starts_with(':') || line.starts_with("event:") {
                            continue;
                        }
                        let Some(data) = line.strip_prefix("data:") else {
                            continue;
                        };
                        let data = data.trim();
                        if data == "[DONE]" {
                            state.done = true;
                            return Some((
                                Ok(LlmStreamChunk {
                                    delta: String::new(),
                                    prompt_tokens: Some(state.prompt_tokens),
                                    completion_tokens: Some(state.completion_tokens),
                                    done: true,
                                }),
                                (bytes, buffer, state),
                            ));
                        }
                        match parse_sse_chunk(data, &mut state) {
                            Ok(Some(chunk)) => return Some((Ok(chunk), (bytes, buffer, state))),
                            Ok(None) => continue,
                            Err(err) => return Some((Err(err), (bytes, buffer, state))),
                        }
                    }

                    match bytes.next().await {
                        Some(Ok(chunk)) => buffer.push_str(&String::from_utf8_lossy(&chunk)),
                        Some(Err(err)) => {
                            let err = ProviderError::from_reqwest(&err);
                            return Some((Err(err), (bytes, buffer, state)));
                        }
                        None => {
                            state.done = true;
                            return Some((
                                Ok(LlmStreamChunk {
                                    delta: String::new(),
                                    prompt_tokens: Some(state.prompt_tokens),
                                    completion_tokens: Some(state.completion_tokens),
                                    done: true,
                                }),
                                (bytes, buffer, state),
                            ));
                        }
                    }
                }
            },
        );

        Ok(Box::pin(stream))
    }

    async fn health_check(&self) -> Result<(), ProviderError> {
        self.config.validate()?;
        let url = self.config.endpoint("models");
        let headers: Vec<(&str, String)> = self.auth_header().into_iter().collect();
        let _ = get_json(&self.config, &self.client, &url, &headers).await?;
        Ok(())
    }
}

#[derive(Default)]
struct StreamState {
    prompt_tokens: i32,
    completion_tokens: i32,
    done: bool,
}

fn parse_sse_chunk(
    data: &str,
    state: &mut StreamState,
) -> Result<Option<LlmStreamChunk>, ProviderError> {
    let value: Value = serde_json::from_str(data).map_err(|_| {
        ProviderError::InvalidResponse("chunk SSE bukan JSON yang valid".to_string())
    })?;
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("error dari provider")
            .to_string();
        return Err(ProviderError::InvalidResponse(message));
    }
    if let Some(usage) = value.get("usage").filter(|usage| usage.is_object()) {
        if let Some(prompt) = usage.get("prompt_tokens").and_then(Value::as_i64) {
            state.prompt_tokens = prompt as i32;
        }
        if let Some(completion) = usage.get("completion_tokens").and_then(Value::as_i64) {
            state.completion_tokens = completion as i32;
        }
    }
    let delta = value
        .pointer("/choices/0/delta/content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let finished = value
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        .is_some();
    if delta.is_empty() {
        if finished {
            return Ok(Some(LlmStreamChunk {
                delta: String::new(),
                prompt_tokens: Some(state.prompt_tokens),
                completion_tokens: Some(state.completion_tokens),
                done: false,
            }));
        }
        return Ok(None);
    }
    Ok(Some(LlmStreamChunk {
        delta,
        prompt_tokens: None,
        completion_tokens: None,
        done: false,
    }))
}

#[async_trait]
impl EmbeddingProvider for OpenAiCompatibleProvider {
    fn provider_name(&self) -> &'static str {
        "openai_compatible"
    }

    fn model_name(&self) -> &str {
        &self.model
    }

    fn dimensions(&self) -> usize {
        self.dimensions
    }

    async fn embed_text(&self, text: &str) -> Result<Vec<f32>, ProviderError> {
        let mut batch = self.embed_batch(&[text.to_string()]).await?;
        batch.pop().ok_or_else(|| {
            ProviderError::InvalidResponse("provider tidak mengembalikan embedding".to_string())
        })
    }

    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, ProviderError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        if texts.iter().any(|text| text.trim().is_empty()) {
            return Err(ProviderError::Config(
                "teks untuk embedding tidak boleh kosong".to_string(),
            ));
        }
        self.config.validate()?;

        let url = self.config.endpoint("embeddings");
        let mut payload = json!({
            "model": self.model,
            "input": texts,
            "encoding_format": "float",
        });
        if self.dimensions > 0 {
            // Parameter `dimensions` didukung model OpenAI v3; gateway lain
            // umumnya mengabaikannya. Tetap dikirim eksplisit agar output
            // sesuai ruang embedding.
            payload["dimensions"] = json!(self.dimensions);
        }

        let value = send_json(
            &self.config,
            &self.client,
            || self.build_request(&url, b"", false),
            &payload,
        )
        .await?;

        let data = value.get("data").and_then(Value::as_array).ok_or_else(|| {
            ProviderError::InvalidResponse("field data tidak ditemukan".to_string())
        })?;

        // Urutkan berdasarkan `index` (API tidak menjamin urutan array).
        let mut ordered: Vec<(usize, Vec<f32>)> = Vec::with_capacity(data.len());
        for item in data {
            let index = item.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            let embedding = item
                .get("embedding")
                .ok_or_else(|| {
                    ProviderError::InvalidResponse("field embedding tidak ditemukan".to_string())
                })
                .and_then(parse_vector)?;
            ordered.push((index, embedding));
        }
        ordered.sort_by_key(|(index, _)| *index);
        let embeddings: Vec<Vec<f32>> = ordered.into_iter().map(|(_, vector)| vector).collect();

        super::llm::validate_embedding_result(&embeddings, texts.len(), self.dimensions)?;
        Ok(embeddings)
    }

    async fn health_check(&self) -> Result<(), ProviderError> {
        <Self as LlmProvider>::health_check(self).await
    }
}

/// Embedding untuk provider OpenAI-compatible tanpa memperdulikan `dimensions`
/// eksplisit di response (hanya validasi dimensi yang diharapkan).
pub fn expected_dims_hint(dimensions: usize) -> String {
    format!("dimensi yang diharapkan: {dimensions}")
}

fn parse_vector(value: &Value) -> Result<Vec<f32>, ProviderError> {
    let array = value
        .as_array()
        .ok_or_else(|| ProviderError::InvalidResponse("vektor bukan array".to_string()))?;
    let mut vector = Vec::with_capacity(array.len());
    for item in array {
        let number = item.as_f64().ok_or_else(|| {
            ProviderError::InvalidResponse("elemen vektor bukan angka".to_string())
        })?;
        vector.push(number as f32);
    }
    Ok(vector)
}

/// Estimasi token embedding untuk pelaporan usage bila provider tidak
/// menyertakan `usage`.
pub fn estimate_embedding_tokens(texts: &[String]) -> i32 {
    texts.iter().map(|text| estimate_tokens(text)).sum()
}

/// Dipakai oleh service yang perlu `EmbeddingResponse` lengkap.
pub fn embedding_response(
    model: &str,
    embeddings: Vec<Vec<f32>>,
    tokens: i32,
) -> EmbeddingResponse {
    EmbeddingResponse {
        embeddings,
        model: model.to_string(),
        embedding_tokens: tokens,
    }
}
