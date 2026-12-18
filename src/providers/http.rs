use std::time::Duration;

use serde_json::Value;

use crate::providers::error::ProviderError;

/// Parameter koneksi provider (sudah didekripsi di memori).
#[derive(Debug, Clone)]
pub struct HttpProviderConfig {
    pub base_url: String,
    pub api_key: Option<String>,
    pub timeout: Duration,
    pub max_retries: usize,
}

impl HttpProviderConfig {
    /// Validasi ringan konfigurasi transport.
    pub fn validate(&self) -> Result<(), ProviderError> {
        if !(self.base_url.starts_with("http://") || self.base_url.starts_with("https://")) {
            return Err(ProviderError::Config(
                "base_url harus diawali http:// atau https://".to_string(),
            ));
        }
        if self.base_url.len() > 500 {
            return Err(ProviderError::Config(
                "base_url terlalu panjang".to_string(),
            ));
        }
        Ok(())
    }

    /// URL absolut: `base_url` + `path` (menghindari slash ganda).
    pub fn endpoint(&self, path: &str) -> String {
        let base = self.base_url.trim_end_matches('/');
        let path = path.trim_start_matches('/');
        format!("{base}/{path}")
    }

    /// Jalankan request dengan retry eksponensial untuk error sementara.
    /// `build` dipanggil berulang (per attempt) karena body request tidak
    /// selalu bisa di-clone.
    pub async fn send_with_retry<F>(
        &self,
        _client: &reqwest::Client,
        build: F,
    ) -> Result<reqwest::Response, ProviderError>
    where
        F: Fn() -> reqwest::RequestBuilder,
    {
        let max_attempts = self.max_retries.min(5) + 1;
        let mut last_error = None;
        for attempt in 0..max_attempts {
            let request = build();
            let result = tokio::time::timeout(self.timeout, request.send()).await;
            let outcome = match result {
                Err(_) => Err(ProviderError::Timeout(format!(
                    "permintaan melebihi {} detik",
                    self.timeout.as_secs().max(1)
                ))),
                Ok(Err(err)) => Err(ProviderError::from_reqwest(&err)),
                Ok(Ok(response)) => {
                    let status = response.status();
                    if status.is_success() {
                        return Ok(response);
                    }
                    let body = response.text().await.unwrap_or_default();
                    Err(ProviderError::from_status(status, &body))
                }
            };

            match outcome {
                Ok(response) => return Ok(response),
                Err(err) => {
                    if let Some(delay) = err.retryable_after(attempt) {
                        if attempt + 1 < max_attempts {
                            last_error = Some(err);
                            tokio::time::sleep(delay).await;
                            continue;
                        }
                    }
                    return Err(err);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| ProviderError::Unavailable("retry habis".to_string())))
    }
}

/// Kirim JSON body dan parse respons JSON dengan error yang aman.
pub async fn send_json(
    config: &HttpProviderConfig,
    client: &reqwest::Client,
    builder: impl Fn() -> reqwest::RequestBuilder + Send + Sync,
    body: &Value,
) -> Result<Value, ProviderError> {
    let body_bytes = serde_json::to_vec(body)
        .map_err(|_| ProviderError::Config("gagal menyusun body JSON".to_string()))?;
    let response = config
        .send_with_retry(client, || {
            builder()
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body_bytes.clone())
        })
        .await?;
    let text = response
        .text()
        .await
        .map_err(|err| ProviderError::from_reqwest(&err))?;
    serde_json::from_str::<Value>(&text)
        .map_err(|_| ProviderError::InvalidResponse("body bukan JSON yang valid".to_string()))
}

/// Request GET (mis. health check) tanpa retry panjang.
pub async fn get_json(
    config: &HttpProviderConfig,
    client: &reqwest::Client,
    url: &str,
    headers: &[(&str, String)],
) -> Result<Value, ProviderError> {
    let headers: Vec<(String, String)> = headers
        .iter()
        .map(|(name, value)| (name.to_string(), value.clone()))
        .collect();
    let response = config
        .send_with_retry(client, || {
            let mut builder = client.get(url);
            for (name, value) in &headers {
                builder = builder.header(name.as_str(), value.as_str());
            }
            builder
        })
        .await?;
    let text = response
        .text()
        .await
        .map_err(|err| ProviderError::from_reqwest(&err))?;
    serde_json::from_str::<Value>(&text)
        .map_err(|_| ProviderError::InvalidResponse("body bukan JSON yang valid".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_joins_without_double_slash() {
        let config = HttpProviderConfig {
            base_url: "https://api.openai.com/v1/".to_string(),
            api_key: None,
            timeout: Duration::from_secs(5),
            max_retries: 0,
        };
        assert_eq!(
            config.endpoint("/chat/completions"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            config.endpoint("embeddings"),
            "https://api.openai.com/v1/embeddings"
        );
    }

    #[test]
    fn base_url_must_be_http() {
        let mut config = HttpProviderConfig {
            base_url: "ftp://x".to_string(),
            api_key: None,
            timeout: Duration::from_secs(5),
            max_retries: 0,
        };
        assert!(config.validate().is_err());
        config.base_url = "https://api.openai.com/v1".to_string();
        assert!(config.validate().is_ok());
    }
}
