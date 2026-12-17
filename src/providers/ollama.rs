use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{json, Value};

use crate::providers::error::ProviderError;
use crate::providers::http::{get_json, send_json, HttpProviderConfig};
use crate::providers::llm::{
    estimate_tokens, normalize_role, validate_messages, EmbeddingProvider, LlmProvider, LlmStream,
    LlmStreamChunk,
};
use crate::providers::{LlmRequest, LlmResponse};

/// Provider lokal Ollama (chat + embeddings).
pub struct OllamaProvider {
    pub config: HttpProviderConfig,
    pub client: reqwest::Client,
    pub model: String,
    pub dimensions: usize,
}

impl OllamaProvider {
    fn chat_payload(&self, request: &LlmRequest, stream: bool) -> Value {
        let options = json!({
            "temperature": request.temperature.unwrap_or(0.2),
            "num_predict": request.max_tokens,
        });
        let messages: Vec<Value> = request
            .messages
            .iter()
            .map(|message| {
                json!({
                    "role": normalize_role(&message.role),
                    "content": message.content,
                })
            })
            .collect();

        let mut payload = json!({
            "model": self.model,
            "messages": messages,
            "stream": stream,
            "options": options,
        });
        if stream {
            payload["stream"] = json!(true);
        }
        if request.json_response && !stream {
            payload["format"] = json!("json");
        }
        payload
    }
}

#[async_trait]
impl LlmProvider for OllamaProvider {
    fn provider_name(&self) -> &'static str {
        "ollama"
    }

    fn model_name(&self) -> &str {
        &self.model
    }

    async fn generate(&self, request: &LlmRequest) -> Result<LlmResponse, ProviderError> {
        validate_messages(&request.messages)?;
        self.config.validate()?;

        let url = self.config.endpoint("/api/chat");
        let payload = self.chat_payload(request, false);
        let value = send_json(
            &self.config,
            &self.client,
            || self.client.post(&url),
            &payload,
        )
        .await?;

        let content = value
            .get("message")
            .and_then(|message| message.get("content"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ProviderError::InvalidResponse("field message.content tidak ditemukan".to_string())
            })?
            .to_string();

        let prompt_tokens = value
            .pointer("/prompt_eval_count")
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32;
        let completion_tokens = value
            .pointer("/eval_count")
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32;

        Ok(LlmResponse {
            content,
            model: value
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or(&self.model)
                .to_string(),
            prompt_tokens,
            completion_tokens,
        })
    }

    async fn generate_stream(&self, request: &LlmRequest) -> Result<LlmStream, ProviderError> {
        validate_messages(&request.messages)?;
        self.config.validate()?;

        let url = self.config.endpoint("/api/chat");
        let payload = self.chat_payload(request, true);
        let body_bytes = serde_json::to_vec(&payload)
            .map_err(|_| ProviderError::Config("gagal menyusun body JSON".to_string()))?;

        let response = self
            .config
            .send_with_retry(&self.client, || {
                self.client
                    .post(&url)
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(body_bytes.clone())
            })
            .await?;

        // Ollama streaming = NDJSON (satu objek JSON per baris).
        let state = StreamState::default();
        let byte_stream = response.bytes_stream();
        let stream = futures::stream::unfold(
            (byte_stream, String::new(), state),
            |(mut bytes, mut buffer, mut state)| async move {
                loop {
                    // Proses baris lengkap dari buffer.
                    if let Some(position) = buffer.find('\n') {
                        let line = buffer[..position].trim().to_string();
                        buffer.drain(..=position);
                        if line.is_empty() {
                            continue;
                        }
                        match parse_ollama_line(&line, &mut state) {
                            Ok(Some(chunk)) => {
                                return Some((Ok(chunk), (bytes, buffer, state)));
                            }
                            Ok(None) => continue,
                            Err(err) => return Some((Err(err), (bytes, buffer, state))),
                        }
                    }

                    match bytes.next().await {
                        Some(Ok(chunk)) => {
                            buffer.push_str(&String::from_utf8_lossy(&chunk));
                        }
                        Some(Err(err)) => {
                            let err = ProviderError::from_reqwest(&err);
                            return Some((Err(err), (bytes, buffer, state)));
                        }
                        None => {
                            let line = buffer.trim().to_string();
                            if !line.is_empty() {
                                buffer.clear();
                                if let Some(chunk) =
                                    parse_ollama_line(&line, &mut state).ok().flatten()
                                {
                                    return Some((Ok(chunk), (bytes, buffer, state)));
                                }
                            }
                            if state.finished {
                                return None;
                            }
                            state.finished = true;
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
        let tags_url = self.config.endpoint("/api/tags");
        let value = get_json(&self.config, &self.client, &tags_url, &[]).await?;
        let models = value
            .get("models")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                ProviderError::InvalidResponse("daftar model tidak ditemukan".to_string())
            })?;
        let found = models.iter().any(|model| {
            model
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| {
                    name == self.model
                        || name.starts_with(&format!("{}:", self.model))
                        || name == format!("{}:latest", self.model)
                })
        });
        if !found {
            return Err(ProviderError::BadStatus {
                status: 404,
                message: format!("model {} tidak tersedia di Ollama", self.model),
            });
        }
        Ok(())
    }
}

#[derive(Default)]
struct StreamState {
    prompt_tokens: i32,
    completion_tokens: i32,
    finished: bool,
}

fn parse_ollama_line(
    line: &str,
    state: &mut StreamState,
) -> Result<Option<LlmStreamChunk>, ProviderError> {
    let value: Value = serde_json::from_str(line)
        .map_err(|_| ProviderError::InvalidResponse("baris NDJSON tidak valid".to_string()))?;
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        return Err(ProviderError::InvalidResponse(error.to_string()));
    }
    let delta = value
        .pointer("/message/content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let prompt_tokens = value
        .pointer("/prompt_eval_count")
        .and_then(Value::as_i64)
        .map(|value| value as i32)
        .unwrap_or(state.prompt_tokens);
    let completion_tokens = value
        .pointer("/eval_count")
        .and_then(Value::as_i64)
        .map(|value| value as i32)
        .unwrap_or(state.completion_tokens);
    state.prompt_tokens = prompt_tokens;
    state.completion_tokens = completion_tokens;
    let done = value.get("done").and_then(Value::as_bool).unwrap_or(false);
    if done {
        state.finished = true;
    }
    if delta.is_empty() && !done {
        return Ok(None);
    }
    Ok(Some(LlmStreamChunk {
        delta,
        prompt_tokens: if done { Some(prompt_tokens) } else { None },
        completion_tokens: if done { Some(completion_tokens) } else { None },
        done,
    }))
}

#[async_trait]
impl EmbeddingProvider for OllamaProvider {
    fn provider_name(&self) -> &'static str {
        "ollama"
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

        // Endpoint `/api/embed` mendukung batch (array input).
        let url = self.config.endpoint("/api/embed");
        let payload = json!({ "model": self.model, "input": texts });
        let value = send_json(
            &self.config,
            &self.client,
            || self.client.post(&url),
            &payload,
        )
        .await?;

        let embeddings: Vec<Vec<f32>> = value
            .get("embeddings")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                ProviderError::InvalidResponse("field embeddings tidak ditemukan".to_string())
            })?
            .iter()
            .map(parse_vector)
            .collect::<Result<Vec<_>, _>>()?;

        super::llm::validate_embedding_result(&embeddings, texts.len(), self.dimensions)?;
        Ok(embeddings)
    }

    async fn health_check(&self) -> Result<(), ProviderError> {
        <Self as LlmProvider>::health_check(self).await
    }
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

/// Helper publik untuk test/verifikasi dimensi tanpa memanggil jaringan.
pub fn estimate_embedding_tokens(texts: &[String]) -> i32 {
    texts.iter().map(|text| estimate_tokens(text)).sum()
}
