use std::time::Duration;

/// Error layer provider. Semua pesan aman untuk log: tidak memuat API key
/// maupun header Authorization.
#[derive(Debug, Clone, thiserror::Error)]
pub enum ProviderError {
    #[error("provider tidak dapat dihubungi: {0}")]
    Unavailable(String),
    #[error("provider timeout: {0}")]
    Timeout(String),
    #[error("provider menolak permintaan ({status}): {message}")]
    BadStatus { status: u16, message: String },
    #[error("rate limit provider ({status})")]
    RateLimited { status: u16 },
    #[error("respons provider tidak valid: {0}")]
    InvalidResponse(String),
    #[error("konfigurasi provider tidak valid: {0}")]
    Config(String),
    #[error("model embedding tidak cocok: {0}")]
    ModelMismatch(String),
}

impl ProviderError {
    /// Apakah error bersifat sementara sehingga fallback/retry masuk akal.
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::Unavailable(_) | Self::Timeout(_) | Self::RateLimited { .. }
        ) || matches!(self, Self::BadStatus { status, .. } if *status >= 500)
    }

    pub fn from_reqwest(err: &reqwest::Error) -> Self {
        if err.is_timeout() {
            return Self::Timeout("permintaan melebihi batas waktu".to_string());
        }
        if err.is_connect() || err.is_request() || err.is_body() {
            return Self::Unavailable("koneksi ke provider gagal".to_string());
        }
        Self::Unavailable("permintaan ke provider gagal".to_string())
    }

    /// Petakan status HTTP non-2xx dari provider menjadi error domain.
    /// Body error dipotong & dibersihkan agar tidak membocorkan apa pun.
    pub fn from_status(status: reqwest::StatusCode, body: &str) -> Self {
        let code = status.as_u16();
        if code == 429 {
            return Self::RateLimited { status: code };
        }
        let message = sanitize_provider_message(body);
        Self::BadStatus {
            status: code,
            message,
        }
    }

    pub fn retryable_after(&self, attempt: usize) -> Option<Duration> {
        if !self.is_transient() {
            return None;
        }
        let base_ms = match self {
            Self::RateLimited { .. } => 800u64,
            Self::Timeout(_) => 500,
            _ => 300,
        };
        let exponent = attempt.min(4) as u32;
        Some(Duration::from_millis(
            base_ms.saturating_mul(1u64 << exponent),
        ))
    }
}

/// Ambil pesan error provider (JSON `error.message` bila ada) lalu potong
/// menjadi 300 karakter. Tidak pernah memuat header.
pub fn sanitize_provider_message(body: &str) -> String {
    let trimmed = body.trim();
    let extracted = serde_json::from_str::<serde_json::Value>(trimmed)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(|error| {
                    error
                        .get("message")
                        .and_then(|msg| msg.as_str())
                        .or_else(|| error.as_str())
                })
                .map(|msg| msg.to_string())
                .or_else(|| {
                    value
                        .get("message")
                        .and_then(|m| m.as_str())
                        .map(str::to_string)
                })
        })
        .unwrap_or_else(|| trimmed.to_string());

    let cleaned: String = extracted
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let truncated: String = cleaned.trim().chars().take(300).collect();
    if truncated.is_empty() {
        "tanpa keterangan".to_string()
    } else {
        truncated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transience_classification() {
        assert!(ProviderError::RateLimited { status: 429 }.is_transient());
        assert!(ProviderError::BadStatus {
            status: 503,
            message: "down".into()
        }
        .is_transient());
        assert!(!ProviderError::BadStatus {
            status: 400,
            message: "bad request".into()
        }
        .is_transient());
        assert!(!ProviderError::Config("x".into()).is_transient());
        assert!(!ProviderError::ModelMismatch("x".into()).is_transient());
    }

    #[test]
    fn backoff_only_for_transient() {
        let err = ProviderError::BadStatus {
            status: 500,
            message: "x".into(),
        };
        assert_eq!(err.retryable_after(0), Some(Duration::from_millis(300)));
        assert_eq!(err.retryable_after(2), Some(Duration::from_millis(1200)));
        let fatal = ProviderError::BadStatus {
            status: 401,
            message: "x".into(),
        };
        assert_eq!(fatal.retryable_after(0), None);
    }

    #[test]
    fn sanitize_extracts_message_and_truncates() {
        assert_eq!(
            sanitize_provider_message(r#"{"error":{"message":"model not found"}}"#),
            "model not found"
        );
        assert_eq!(
            sanitize_provider_message(r#"{"error":"invalid key"}"#),
            "invalid key"
        );
        assert_eq!(sanitize_provider_message("plain\ntext"), "plain text");
        let long = "a".repeat(500);
        assert_eq!(sanitize_provider_message(&long).chars().count(), 300);
        assert_eq!(sanitize_provider_message(""), "tanpa keterangan");
    }
}
