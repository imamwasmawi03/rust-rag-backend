use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use base64::Engine as _;
use sha2::{Digest, Sha256};

/// Error konfigurasi. Pesan hanya menyebut nama environment variable —
/// tidak pernah memuat nilai rahasia.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("environment variable wajib tidak diisi: {0}")]
    Missing(&'static str),
    #[error("nilai environment variable tidak valid: {0}")]
    Invalid(&'static str),
}

/// Konfigurasi aplikasi, dibaca sekali saat startup dari environment.
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub app_env: String,
    pub app_host: String,
    pub app_port: u16,

    pub database_url: String,
    pub db_max_connections: u32,
    pub run_migrations_on_start: bool,

    pub jwt_secret: String,
    pub jwt_expiry_hours: i64,

    /// Kunci AES-256-GCM (32 byte) untuk enkripsi API key provider.
    pub encryption_key: Vec<u8>,

    pub storage_dir: PathBuf,
    pub upload_max_bytes: usize,
    pub cors_allowed_origins: Vec<String>,

    pub redis_url: Option<String>,

    pub worker_enabled: bool,
    pub worker_interval_ms: u64,
    pub worker_batch: i64,
    pub worker_lock_secs: i64,
    /// Jumlah teks per panggilan embed_batch saat indexing/pencarian.
    pub embedding_batch_size: usize,
    /// Bila false (default), worker berhenti setelah menyimpan chunk (Phase 5).
    /// Bila true, worker memanggil provider embedding untuk mengisi vektor.
    pub rag_embedding_enabled: bool,

    pub request_timeout_secs: u64,

    pub ollama_base_url: String,
    pub ollama_embed_model: String,
    pub ollama_llm_model: String,
    pub ollama_embed_dimensions: i32,

    pub openai_base_url: String,
    pub openai_api_key: Option<String>,
    pub openai_embed_model: String,
    pub openai_llm_model: String,
    pub openai_embed_dimensions: i32,

    /// Provider fallback eksplisit (opt-in). Hanya dipakai bila provider
    /// utama gagal dengan error sementara. Untuk embedding, fallback hanya
    /// terjadi bila model + dimensi + provider identik sehingga tidak pernah
    /// mencampur vektor dari ruang embedding berbeda.
    pub provider_fallback_enabled: bool,
    /// ollama | openai_compatible — fallback LLM.
    pub llm_fallback_provider: Option<String>,
    pub llm_fallback_model: Option<String>,
    /// Buat provider config default per tenant dari environment saat
    /// registrasi (dan backfill tenant lama saat startup). Idempotent.
    pub auto_provider_bootstrap: bool,
    /// Reranker OpenAI-compatible (opsional). Bila kosong, rerank dinonaktifkan.
    pub reranker_base_url: Option<String>,
    pub reranker_api_key: Option<String>,
    pub reranker_model: Option<String>,

    pub default_chunk_size: i32,
    pub default_chunk_overlap: i32,
    pub default_top_k: i32,
    pub max_context_tokens: i32,
    pub max_output_tokens: i32,
    pub temperature: f32,

    /// Batas ukuran body request JSON non-upload (default 1 MB).
    pub max_request_body_bytes: usize,
    /// Batas request per tenant per menit untuk router RAG (0 = nonaktif).
    pub rate_limit_per_minute: u32,
    /// Host tambahan yang diizinkan untuk ingestion URL (SSRF allowlist).
    pub url_ingestion_extra_hosts: Vec<String>,
    pub url_ingestion_max_bytes: usize,
    pub url_ingestion_timeout_secs: u64,
}

impl AppConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let app_env = env_or("APP_ENV", "development");
        let jwt_secret = env_opt("JWT_SECRET").ok_or(ConfigError::Missing("JWT_SECRET"))?;
        if jwt_secret.len() < 32 {
            return Err(ConfigError::Invalid("JWT_SECRET (minimal 32 karakter)"));
        }

        let encryption_key = match env_opt("APP_ENCRYPTION_KEY") {
            Some(encoded) => {
                let decoded = base64::engine::general_purpose::STANDARD
                    .decode(encoded.trim())
                    .map_err(|_| ConfigError::Invalid("APP_ENCRYPTION_KEY (base64)"))?;
                if decoded.len() != 32 {
                    return Err(ConfigError::Invalid(
                        "APP_ENCRYPTION_KEY (harus 32 byte base64)",
                    ));
                }
                decoded
            }
            None if app_env != "production" => {
                // Kemudahan pengembangan lokal: kunci diturunkan dari JWT_SECRET.
                // Produksi wajib menyetel APP_ENCRYPTION_KEY eksplisit.
                tracing::warn!(
                    "[config] APP_ENCRYPTION_KEY kosong; memakai kunci turunan JWT_SECRET \
                     (hanya untuk non-production)"
                );
                let digest = Sha256::digest(jwt_secret.as_bytes());
                digest.to_vec()
            }
            None => return Err(ConfigError::Missing("APP_ENCRYPTION_KEY")),
        };

        let upload_max_bytes = env_parse("RAG_UPLOAD_MAX_BYTES", 25 * 1024 * 1024_usize);
        if !(1024..=1024 * 1024 * 1024).contains(&upload_max_bytes) {
            return Err(ConfigError::Invalid("RAG_UPLOAD_MAX_BYTES"));
        }

        Ok(Self {
            app_env,
            app_host: env_or("APP_HOST", "0.0.0.0"),
            app_port: env_parse("APP_PORT", 3040_u16),
            database_url: env_or("DATABASE_URL", "postgres://rag:rag@127.0.0.1:5433/rag_db"),
            db_max_connections: env_parse("DB_MAX_CONNECTIONS", 10_u32),
            run_migrations_on_start: env_bool("RUN_MIGRATIONS_ON_START", false),
            jwt_secret,
            jwt_expiry_hours: env_parse("JWT_EXPIRY_HOURS", 1_i64),
            encryption_key,
            storage_dir: PathBuf::from(env_or("STORAGE_DIR", "./storage")),
            upload_max_bytes,
            cors_allowed_origins: env_list(
                "CORS_ALLOWED_ORIGINS",
                "http://localhost:5173,http://localhost:4173",
            ),
            redis_url: env_opt("REDIS_URL"),
            worker_enabled: env_bool("WORKER_ENABLED", true),
            worker_interval_ms: env_parse("WORKER_INTERVAL_MS", 1_000_u64).max(250),
            worker_batch: env_parse("WORKER_BATCH", 4_i64).clamp(1, 32),
            worker_lock_secs: env_parse("WORKER_LOCK_SECS", 300_i64).max(30),
            rag_embedding_enabled: env_bool("RAG_EMBEDDING_ENABLED", false),
            embedding_batch_size: env_parse("EMBEDDING_BATCH_SIZE", 32_usize).clamp(1, 256),
            request_timeout_secs: env_parse("REQUEST_TIMEOUT_SECS", 120_u64).max(5),
            ollama_base_url: env_or("OLLAMA_BASE_URL", "http://127.0.0.1:11434"),
            ollama_embed_model: env_or("OLLAMA_EMBED_MODEL", "nomic-embed-text"),
            ollama_llm_model: env_or("OLLAMA_LLM_MODEL", "llama3.1"),
            ollama_embed_dimensions: env_parse("OLLAMA_EMBED_DIMENSIONS", 768_i32),
            openai_base_url: env_or("OPENAI_BASE_URL", "https://api.openai.com/v1"),
            openai_api_key: env_opt("OPENAI_API_KEY"),
            openai_embed_model: env_or("OPENAI_EMBED_MODEL", "text-embedding-3-small"),
            openai_llm_model: env_or("OPENAI_LLM_MODEL", "gpt-4o-mini"),
            openai_embed_dimensions: env_parse("OPENAI_EMBED_DIMENSIONS", 1536_i32),
            provider_fallback_enabled: env_bool("RAG_PROVIDER_FALLBACK_ENABLED", false),
            llm_fallback_provider: env_opt("RAG_LLM_FALLBACK_PROVIDER")
                .map(|value| value.to_ascii_lowercase()),
            llm_fallback_model: env_opt("RAG_LLM_FALLBACK_MODEL"),
            auto_provider_bootstrap: env_bool("RAG_AUTO_PROVIDER_BOOTSTRAP", true),
            reranker_base_url: env_opt("RERANKER_BASE_URL"),
            reranker_api_key: env_opt("RERANKER_API_KEY"),
            reranker_model: env_opt("RERANKER_MODEL"),
            default_chunk_size: env_parse("RAG_DEFAULT_CHUNK_SIZE", 700_i32).clamp(100, 8000),
            default_chunk_overlap: env_parse("RAG_DEFAULT_CHUNK_OVERLAP", 100_i32).max(0),
            default_top_k: env_parse("RAG_DEFAULT_TOP_K", 5_i32).clamp(1, 50),
            max_context_tokens: env_parse("RAG_MAX_CONTEXT_TOKENS", 6000_i32).max(500),
            max_output_tokens: env_parse("RAG_MAX_OUTPUT_TOKENS", 1024_i32).clamp(64, 8192),
            temperature: env_parse("RAG_TEMPERATURE", 0.2_f32).clamp(0.0, 2.0),
            max_request_body_bytes: env_parse("RAG_MAX_REQUEST_BODY_BYTES", 1024 * 1024_usize)
                .clamp(16 * 1024, 64 * 1024 * 1024),
            rate_limit_per_minute: env_parse("RAG_RATE_LIMIT_PER_MINUTE", 240_u32),
            url_ingestion_extra_hosts: env_list("RAG_URL_EXTRA_ALLOWED_HOSTS", ""),
            url_ingestion_max_bytes: env_parse("RAG_URL_MAX_BYTES", 5 * 1024 * 1024_usize),
            url_ingestion_timeout_secs: env_parse("RAG_URL_TIMEOUT_SECS", 15_u64).max(3),
        })
    }

    pub fn socket_addr(&self) -> SocketAddr {
        let ip: IpAddr = self
            .app_host
            .parse()
            .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
        SocketAddr::new(ip, self.app_port)
    }

    pub fn is_production(&self) -> bool {
        self.app_env.eq_ignore_ascii_case("production")
    }
}

pub fn env_opt(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn env_or(key: &str, default: &str) -> String {
    env_opt(key).unwrap_or_else(|| default.to_string())
}

pub fn env_parse<T: std::str::FromStr>(key: &str, default: T) -> T {
    env_opt(key)
        .and_then(|value| value.parse::<T>().ok())
        .unwrap_or(default)
}

pub fn env_bool(key: &str, default: bool) -> bool {
    env_opt(key)
        .map(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(default)
}

pub fn env_list(key: &str, default: &str) -> Vec<String> {
    env_or(key, default)
        .split(',')
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect()
}
