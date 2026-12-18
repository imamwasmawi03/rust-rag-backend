pub mod app_config;
pub mod openapi;

use std::path::PathBuf;

/// Directory untuk file upload (RAG documents dan helper upload lain).
/// Mengikuti `STORAGE_DIR`; fallback `./storage` saat testing/development.
pub fn upload_dir() -> PathBuf {
    match std::env::var("STORAGE_DIR") {
        Ok(dir) if !dir.trim().is_empty() => PathBuf::from(dir),
        _ => PathBuf::from("./storage"),
    }
}
