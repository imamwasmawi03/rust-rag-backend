use bytes::Bytes;
use std::{
    io::{Cursor, Read},
    path::{Path, PathBuf},
};
use thiserror::Error;
use tokio::{fs::OpenOptions, io::AsyncWriteExt};
use uuid::Uuid;

// ── Limits ────────────────────────────────────────────────────────────────────
const MAX_FILE_SIZE: usize = 50 * 1024 * 1024; // max upload size
const DOCX_MAX_ENTRIES: usize = 5_000;
const DOCX_MAX_TOTAL_UNCOMPRESSED: u64 = 100 * 1024 * 1024;
const DOCX_MAX_REQUIRED_XML: u64 = 50 * 1024 * 1024;
const XLSX_MAX_ENTRIES: usize = 5_000;
const XLSX_MAX_TOTAL_UNCOMPRESSED: u64 = 200 * 1024 * 1024;
const XLSX_MAX_REQUIRED_XML: u64 = 20 * 1024 * 1024;

/// Directory comes from config/env, not the current working directory.
/// New RAG uploads go to `STORAGE_DIR`; legacy `/uploads` helpers also respect
/// an explicit `UPLOAD_DIR`.
fn upload_dir() -> PathBuf {
    crate::config::upload_dir()
}

/// Resolve a safe path inside the configured storage root.
/// Only the basename is trusted, so a crafted filename can never escape.
pub fn resolve_storage_path(stored_name: &str) -> Result<PathBuf, UploadError> {
    if stored_name.is_empty()
        || stored_name.contains('/')
        || stored_name.contains('\\')
        || stored_name.contains("..")
        || stored_name.chars().any(|ch| ch == '\0')
    {
        return Err(UploadError::Internal(
            "nama file tersimpan tidak valid".to_string(),
        ));
    }
    Ok(upload_dir().join(stored_name))
}

/// Resolve path dokumen: nama file acak dari helper upload dicari di
/// `storage_root` (mis. `AppConfig::storage_dir`), sedangkan path absolut
/// warisan lama dipakai apa adanya. Relatif selain nama file ditolak.
pub fn resolve_document_path(
    storage_root: &Path,
    stored_path: &str,
) -> Result<PathBuf, UploadError> {
    let path = Path::new(stored_path);
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    let root = if storage_root.is_absolute() {
        storage_root.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| UploadError::internal("current dir", e))?
            .join(storage_root)
    };
    resolve_storage_path_at(&root, stored_path)
}

fn resolve_storage_path_at(root: &Path, stored_name: &str) -> Result<PathBuf, UploadError> {
    if stored_name.is_empty()
        || stored_name.contains('/')
        || stored_name.contains('\\')
        || stored_name.contains("..")
        || stored_name.chars().any(|ch| ch == '\0')
    {
        return Err(UploadError::Internal(
            "nama file tersimpan tidak valid".to_string(),
        ));
    }
    Ok(root.join(stored_name))
}

/// Resolve relative document path in the configured storage root.
pub fn resolve_storage_path_in(
    storage_root: &Path,
    stored_name: &str,
) -> Result<PathBuf, UploadError> {
    resolve_storage_path_at(storage_root, stored_name)
}

// ── Errors ────────────────────────────────────────────────────────────────────
#[derive(Debug, Error)]
pub enum UploadError {
    #[error("File is empty")]
    Empty,
    #[error("File size exceeds limit (max {0} bytes)")]
    TooLarge(usize),
    #[error("File has no extension")]
    NoExtension,
    #[error("File type not allowed")]
    UnsupportedType,
    #[error("MIME type does not match the file extension")]
    MimeMismatch,
    #[error("DOCX content does not match its extension")]
    InvalidContent,
    #[error("Spreadsheet is invalid or exceeds limits")]
    InvalidSpreadsheet,
    /// Detail is only for logs; never shown to the client.
    #[error("Internal server error")]
    Internal(String),
}

impl UploadError {
    /// Suggested HTTP status code for the caller to map to.
    pub fn status(&self) -> u16 {
        match self {
            Self::Empty | Self::NoExtension | Self::InvalidContent | Self::InvalidSpreadsheet => {
                400
            }
            Self::TooLarge(_) => 413,
            Self::UnsupportedType | Self::MimeMismatch => 415,
            Self::Internal(_) => 500,
        }
    }

    fn internal(ctx: &str, e: impl std::fmt::Display) -> Self {
        Self::Internal(format!("{ctx}: {e}"))
    }
}

// ── File kinds ────────────────────────────────────────────────────────────────
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pdf,
    Docx,
    Txt,
    Markdown,
    Html,
    Csv,
    Json,
    Xlsx,
}

impl Kind {
    fn from_extension(ext: &str) -> Option<Self> {
        match ext {
            "pdf" => Some(Self::Pdf),
            "docx" => Some(Self::Docx),
            "txt" => Some(Self::Txt),
            "md" | "markdown" => Some(Self::Markdown),
            "html" | "htm" => Some(Self::Html),
            "csv" => Some(Self::Csv),
            "json" => Some(Self::Json),
            "xlsx" => Some(Self::Xlsx),
            _ => None,
        }
    }

    fn allowed_mimes(self) -> &'static [&'static str] {
        match self {
            Self::Pdf => &["application/pdf"],
            Self::Docx => &[
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                "application/zip",
            ],
            Self::Txt => &["text/plain", "application/octet-stream"],
            Self::Markdown => &["text/plain", "text/markdown", "text/x-markdown"],
            Self::Html => &["text/html", "application/xhtml+xml"],
            Self::Csv => &["text/csv", "application/csv", "text/plain"],
            Self::Json => &["application/json", "text/json", "text/plain"],
            Self::Xlsx => &["application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"],
        }
    }

    fn magic_ok(self, b: &[u8]) -> bool {
        match self {
            Self::Pdf => b.starts_with(b"%PDF-"),
            Self::Docx => b.starts_with(b"PK\x03\x04") || b.starts_with(b"PK\x05\x06"),
            Self::Txt | Self::Markdown | Self::Html | Self::Csv | Self::Json => {
                !b.contains(&0) && std::str::from_utf8(b).is_ok()
            }
            Self::Xlsx => b.starts_with(b"PK\x03\x04"),
        }
    }

    fn out_extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Docx => "docx",
            Self::Txt => "txt",
            Self::Markdown => "md",
            Self::Html => "html",
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Xlsx => "xlsx",
        }
    }
}

// ── File input / policy ───────────────────────────────────────────────────────
/// File yang diunggah: isi, nama asli, dan MIME dari klien.
#[derive(Debug, Clone)]
pub struct UploadFile {
    pub bytes: Bytes,
    pub filename: String,
    pub mime: String,
}

/// Batasan upload yang dapat disesuaikan per fitur.
///
/// Default mengizinkan semua tipe dokumen yang didukung helper dengan batas
/// global. Gunakan [`UploadPolicy::document`] untuk endpoint RAG.
#[derive(Debug, Clone, Copy)]
pub struct UploadPolicy {
    pub max_size: usize,
    /// Unused legacy flag retained for compatibility with existing callers.
    pub allow_jpeg: bool,
    /// Unused legacy flag retained for compatibility with existing callers.
    pub allow_png: bool,
    pub allow_xlsx: bool,
    /// Izin eksplisit CSV/JSON yang sebelumnya dipisah di service RAG.
    pub allow_csv: bool,
    pub allow_json: bool,
}

impl Default for UploadPolicy {
    fn default() -> Self {
        Self {
            max_size: MAX_FILE_SIZE,
            allow_jpeg: true,
            allow_png: true,
            allow_xlsx: true,
            allow_csv: true,
            allow_json: true,
        }
    }
}

impl UploadPolicy {
    /// Policy dokumen RAG: PDF, DOCX, TXT, Markdown, HTML, CSV, JSON.
    pub fn document(max_size: usize) -> Self {
        Self {
            max_size,
            allow_jpeg: true,
            allow_png: true,
            allow_xlsx: false,
            allow_csv: true,
            allow_json: true,
        }
    }

    /// Hanya dokumen non-spreadsheet dengan batas ukuran tertentu.
    pub fn image(max_size: usize) -> Self {
        Self {
            max_size,
            allow_jpeg: true,
            allow_png: true,
            allow_xlsx: false,
            allow_csv: false,
            allow_json: false,
        }
    }

    fn allows(&self, kind: Kind) -> bool {
        match kind {
            Kind::Pdf | Kind::Docx | Kind::Txt | Kind::Markdown | Kind::Html => true,
            Kind::Csv => self.allow_csv,
            Kind::Json => self.allow_json,
            Kind::Xlsx => self.allow_xlsx,
        }
    }

    /// Validasi ringan (ukuran, ekstensi, MIME, magic bytes) tanpa decode.
    /// Dipakai pemanggil yang perlu memeriksa input sebelum proses mahal.
    pub fn check(&self, bytes: &[u8], filename: &str, mime: &str) -> Result<(), UploadError> {
        self.resolve(bytes, filename, mime).map(|_| ())
    }

    fn resolve(&self, bytes: &[u8], filename: &str, mime: &str) -> Result<Kind, UploadError> {
        // 1. Size
        if bytes.is_empty() {
            return Err(UploadError::Empty);
        }
        if bytes.len() > self.max_size {
            return Err(UploadError::TooLarge(self.max_size));
        }

        // 2. Extension (only the extension of the client name is ever used)
        let ext = Path::new(filename)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .ok_or(UploadError::NoExtension)?;
        let kind = Kind::from_extension(&ext).ok_or(UploadError::UnsupportedType)?;
        if !self.allows(kind) {
            return Err(UploadError::UnsupportedType);
        }

        // 3. MIME: client-supplied and advisory, but if present it must match exactly
        let mime_norm = mime
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !mime_norm.is_empty() && !kind.allowed_mimes().contains(&mime_norm.as_str()) {
            return Err(UploadError::MimeMismatch);
        }

        // 4. Magic bytes (cheap pre-check)
        if !kind.magic_ok(bytes) {
            return Err(UploadError::InvalidContent);
        }

        Ok(kind)
    }
}

// ── Public API ────────────────────────────────────────────────────────────────
/// Validates, sanitizes and stores an uploaded document using the default
/// policy. Returns the stored (random UUID) file name.
pub async fn process_upload(
    bytes: Bytes,
    filename: String,
    mime: String,
) -> Result<String, UploadError> {
    process_upload_with(bytes, filename, mime, &UploadPolicy::default()).await
}

/// Seperti [`process_upload`], tetapi memakai batasan/tipe file dari `policy`.
pub async fn process_upload_with(
    bytes: Bytes,
    filename: String,
    mime: String,
    policy: &UploadPolicy,
) -> Result<String, UploadError> {
    let kind = policy.resolve(&bytes, &filename, &mime)?;

    // Deep validation on a blocking thread. Images are never decoded here;
    // documents get structural checks only (ZIP structure for DOCX/XLSX).
    let (final_bytes, out_ext) = tokio::task::spawn_blocking(move || match kind {
        Kind::Docx => validate_docx(&bytes).map(|_| (bytes.to_vec(), kind.out_extension())),
        Kind::Xlsx => validate_xlsx(&bytes).map(|_| (bytes.to_vec(), kind.out_extension())),
        _ => Ok((bytes.to_vec(), kind.out_extension())),
    })
    .await
    .map_err(|e| UploadError::internal("worker task failed", e))??;

    let dir = upload_dir();
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| UploadError::internal("create upload dir", e))?;

    let unique_name = format!("{}.{}", Uuid::new_v4(), out_ext);
    let filepath = dir.join(&unique_name);

    if let Err(e) = write_file(&filepath, &final_bytes).await {
        let _ = tokio::fs::remove_file(&filepath).await; // no partial files left behind
        return Err(UploadError::internal("write file", e));
    }

    tracing::info!(
        stored_as = %unique_name,
        original_size = final_bytes.len(),
        "Upload stored"
    );
    Ok(unique_name)
}

/// Kompatibilitas: pembungkus `process_upload` dengan error berupa `String`.
///
/// Dipertahankan agar pemanggil lama (mis. spoofing) tidak perlu diubah;
/// validasi dan penyimpanan tetap memakai `process_upload`. Fitur yang butuh
/// batas khusus (produk, QRIS) sebaiknya memakai [`process_upload_with`].
pub async fn process_image(
    image_bytes: Bytes,
    filename: String,
    mime: String,
) -> Result<String, String> {
    process_upload(image_bytes, filename, mime)
        .await
        .map_err(|error| error.to_string())
}

async fn write_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true) // never overwrite an existing file
        .open(path)
        .await?;
    f.write_all(data).await?;
    f.flush().await?;
    f.sync_all().await
}

/// Hapus file hasil upload berdasarkan URL publik `/uploads/<nama>`.
///
/// Nama file divalidasi agar tidak bisa dipakai untuk path traversal. Bila URL
/// bukan berasal dari helper upload (mis. URL eksternal), file tidak disentuh.
pub async fn remove_local_upload(image_url: Option<&str>) {
    const UPLOAD_URL_PREFIX: &str = "/uploads/";

    let Some(filename) = image_url.and_then(|url| url.strip_prefix(UPLOAD_URL_PREFIX)) else {
        return;
    };

    if filename.is_empty()
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains("..")
    {
        tracing::warn!(filename, "Skip removing suspicious upload path");
        return;
    }

    let path = upload_dir().join(filename);
    if let Err(error) = tokio::fs::remove_file(&path).await {
        tracing::warn!(path = %path.display(), %error, "Gagal menghapus file upload lama");
    }
}

// ── DOCX ──────────────────────────────────────────────────────────────────────
/// Structural check of the OOXML package without touching document.xml.
/// Extraction in `services::extraction` still enforces its own XML size cap.
fn validate_docx(bytes: &[u8]) -> Result<(), UploadError> {
    let bad = |_| UploadError::InvalidContent;

    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(bad)?;

    if archive.is_empty() || archive.len() > DOCX_MAX_ENTRIES {
        return Err(UploadError::InvalidContent);
    }

    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let f = archive.by_index_raw(i).map_err(bad)?;
        let name = f.name().to_ascii_lowercase();

        // Zip-slip style names and macro payloads are never expected in .docx
        if name.contains("..") || name.starts_with('/') || name.contains('\\') {
            return Err(UploadError::InvalidContent);
        }
        if name.ends_with("vbaproject.bin") {
            return Err(UploadError::InvalidContent);
        }

        total = total.saturating_add(f.size());
        if total > DOCX_MAX_TOTAL_UNCOMPRESSED {
            return Err(UploadError::InvalidContent);
        }
    }

    // Required part must exist and decompress within a hard cap
    // (declared sizes can lie, so enforce the cap while actually reading).
    let entry = archive.by_name("word/document.xml").map_err(bad)?;
    let mut limited = entry.take(DOCX_MAX_REQUIRED_XML + 1);
    let copied = std::io::copy(&mut limited, &mut std::io::sink())
        .map_err(|_| UploadError::InvalidContent)?;
    if copied > DOCX_MAX_REQUIRED_XML {
        return Err(UploadError::InvalidContent);
    }

    Ok(())
}

// ── XLSX ──────────────────────────────────────────────────────────────────────
/// Structural check of the OOXML package. Does NOT decompress the whole archive.
/// Whatever parses the file later (e.g. calamine) must still enforce its own limits.
fn validate_xlsx(bytes: &[u8]) -> Result<(), UploadError> {
    let bad = |_| UploadError::InvalidSpreadsheet;

    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(bad)?;

    if archive.is_empty() || archive.len() > XLSX_MAX_ENTRIES {
        return Err(UploadError::InvalidSpreadsheet);
    }

    // Sum declared uncompressed sizes using raw entries (no decompression)
    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let f = archive.by_index_raw(i).map_err(bad)?;
        let name = f.name().to_ascii_lowercase();

        // Zip-slip style names and macro payloads are never expected in .xlsx
        if name.contains("..") || name.starts_with('/') || name.contains('\\') {
            return Err(UploadError::InvalidSpreadsheet);
        }
        if name.ends_with("vbaproject.bin") {
            return Err(UploadError::InvalidSpreadsheet);
        }

        total = total.saturating_add(f.size());
        if total > XLSX_MAX_TOTAL_UNCOMPRESSED {
            return Err(UploadError::InvalidSpreadsheet);
        }
    }

    // Required parts must exist and decompress within a hard cap
    // (declared sizes can lie, so enforce the cap while actually reading).
    for required in ["[Content_Types].xml", "xl/workbook.xml"] {
        let entry = archive.by_name(required).map_err(bad)?;
        let mut limited = entry.take(XLSX_MAX_REQUIRED_XML + 1);
        let copied = std::io::copy(&mut limited, &mut std::io::sink())
            .map_err(|_| UploadError::InvalidSpreadsheet)?;
        if copied > XLSX_MAX_REQUIRED_XML {
            return Err(UploadError::InvalidSpreadsheet);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG_HEADER: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00];

    #[test]
    fn document_policy_accepts_txt_docx_pdf() {
        let policy = UploadPolicy::document(1024 * 1024);
        assert!(policy.check(b"hello", "note.txt", "text/plain").is_ok());
        assert!(policy
            .check(b"%PDF-1.4 body", "doc.pdf", "application/pdf")
            .is_ok());
        assert!(policy
            .check(
                b"PK\x03\x04rest",
                "doc.docx",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            )
            .is_ok());
        assert!(policy.check(b"a,b\n1,2", "data.csv", "text/csv").is_ok());
        assert!(policy
            .check(b"{\"a\":1}", "data.json", "application/json")
            .is_ok());
    }

    #[test]
    fn document_policy_rejects_unsupported_types() {
        let policy = UploadPolicy::document(1024 * 1024);
        let result = policy.check(b"MZ", "evil.exe", "application/octet-stream");
        assert!(matches!(result, Err(UploadError::UnsupportedType)));
        let result = policy.check(b"hello", "note.txt", "application/x-msdownload");
        assert!(matches!(result, Err(UploadError::MimeMismatch)));
        let result = policy.check(b"bukan pdf", "fake.pdf", "application/pdf");
        assert!(matches!(result, Err(UploadError::InvalidContent)));
        let result = policy.check(b"", "empty.txt", "text/plain");
        assert!(matches!(result, Err(UploadError::Empty)));
    }

    #[test]
    fn document_policy_uses_custom_size_limit() {
        let policy = UploadPolicy::document(4);
        let result = policy.check(b"hello world", "note.txt", "text/plain");
        assert!(matches!(result, Err(UploadError::TooLarge(4))));
    }

    #[test]
    fn legacy_image_policy_rejects_images_after_refactor() {
        let policy = UploadPolicy::image(1024);
        let result = policy.check(PNG_HEADER, "gambar.png", "image/png");
        assert!(matches!(result, Err(UploadError::UnsupportedType)));
    }

    #[test]
    fn resolve_storage_path_blocks_traversal() {
        assert!(resolve_storage_path("abc.pdf").is_ok());
        assert!(resolve_storage_path("../secret.txt").is_err());
        assert!(resolve_storage_path("sub/dir.txt").is_err());
        assert!(resolve_storage_path("a\\b.txt").is_err());
    }
}
