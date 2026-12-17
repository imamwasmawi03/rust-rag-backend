//! Ekstraksi teks dari dokumen unggahan & halaman web.
//!
//! Ingestion pipeline:
//! `validate → store file → extract text → normalize → chunk → embed → store vectors`
//!
//! Semua operasi CPU-heavy (PDF/DOCX/HTML parsing) dijalankan dalam
//! `spawn_blocking` + `catch_unwind` agar file rusak tidak menjatuhkan server.
//! Setiap batas ukuran ditegakkan eksplisit (decompression bomb DOCX, ukuran
//! respons URL, jumlah halaman PDF, dst).

use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

use crate::dtos::dto_app_state::AppState;
use crate::services::chunking::{normalize_text, PageText};
use crate::services::error::ServiceError;

/// Batas keras agar dokumen raksasa tidak menghabiskan memori/CPU.
pub const MAX_PDF_PAGES: usize = 500;
pub const MAX_EXTRACTED_CHARS: usize = 4_000_000;
pub const MAX_DOCX_XML_BYTES: u64 = 50 * 1024 * 1024;
pub const MAX_URL_REDIRECTS: usize = 3;

#[derive(Debug, Clone)]
pub struct ExtractedDocument {
    pub pages: Vec<PageText>,
    pub page_count: Option<i32>,
    /// Metadata tambahan yang aman disimpan (mis. `extractor`), bukan rahasia.
    pub metadata: serde_json::Value,
}

/// Entry point ekstraksi berdasarkan ekstensi file.
pub async fn extract_file(path: &Path, extension: &str) -> Result<ExtractedDocument, ServiceError> {
    let extension = extension.to_ascii_lowercase();
    let path = path.to_path_buf();
    let result = tokio::task::spawn_blocking(move || {
        let guarded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            extract_file_sync(&path, &extension)
        }));
        match guarded {
            Ok(result) => result,
            Err(_) => Err(ServiceError::Validation(
                "Dokumen rusak atau tidak dapat dibaca".to_string(),
            )),
        }
    })
    .await
    .map_err(|err| ServiceError::internal(format!("extraction task: {err}")))?;
    result
}

fn extract_file_sync(path: &Path, extension: &str) -> Result<ExtractedDocument, ServiceError> {
    let bytes = std::fs::read(path)
        .map_err(|err| ServiceError::internal(format!("gagal membaca file dokumen: {err}")))?;
    let pages: Vec<PageText> = match extension {
        "pdf" => extract_pdf(&bytes)?,
        "docx" => extract_docx(&bytes)?,
        "html" | "htm" => vec![PageText {
            page_number: None,
            text: html_to_text(&String::from_utf8_lossy(&bytes)),
        }],
        "csv" => vec![PageText {
            page_number: None,
            text: csv_to_text(&String::from_utf8_lossy(&bytes)),
        }],
        "json" => vec![PageText {
            page_number: None,
            text: json_to_text(&String::from_utf8_lossy(&bytes))?,
        }],
        "txt" => vec![PageText {
            page_number: None,
            text: normalize_text(&String::from_utf8_lossy(&bytes)),
        }],
        "md" | "markdown" => vec![PageText {
            page_number: None,
            text: markdown_to_text(&String::from_utf8_lossy(&bytes)),
        }],
        other => {
            return Err(ServiceError::Validation(format!(
                "Ekstraksi untuk ekstensi .{other} tidak didukung"
            )))
        }
    };
    finish(pages)
}

fn finish(pages: Vec<PageText>) -> Result<ExtractedDocument, ServiceError> {
    let total_chars: usize = pages.iter().map(|page| page.text.chars().count()).sum();
    if total_chars > MAX_EXTRACTED_CHARS {
        return Err(ServiceError::Validation(
            "Dokumen terlalu besar setelah ekstraksi (maksimal 4 juta karakter)".to_string(),
        ));
    }
    let non_empty_pages = pages
        .iter()
        .filter(|page| !normalize_text(&page.text).is_empty())
        .count();
    if non_empty_pages == 0 {
        return Err(ServiceError::Validation(
            "Tidak ada teks yang dapat diekstrak dari dokumen".to_string(),
        ));
    }
    let page_count = pages.iter().filter_map(|page| page.page_number).max();
    Ok(ExtractedDocument {
        pages,
        page_count,
        metadata: serde_json::json!({}),
    })
}

// =====================================================================
// PDF
// =====================================================================

fn extract_pdf(bytes: &[u8]) -> Result<Vec<PageText>, ServiceError> {
    if !bytes.starts_with(b"%PDF-") {
        return Err(ServiceError::Validation(
            "Isi file bukan PDF yang valid".to_string(),
        ));
    }
    let raw_pages = pdf_extract::extract_text_from_mem_by_pages(bytes).map_err(|err| {
        tracing::warn!("[extract] pdf gagal: {err}");
        ServiceError::Validation("PDF rusak atau tidak dapat dibaca".to_string())
    })?;
    let pages: Vec<PageText> = raw_pages
        .into_iter()
        .take(MAX_PDF_PAGES)
        .enumerate()
        .map(|(index, text)| PageText {
            page_number: Some(index as i32 + 1),
            text: normalize_text(&text),
        })
        .collect();
    Ok(pages)
}

// =====================================================================
// DOCX (ZIP + word/document.xml)
// =====================================================================

fn extract_docx(bytes: &[u8]) -> Result<Vec<PageText>, ServiceError> {
    let reader = std::io::Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(reader)
        .map_err(|_| ServiceError::Validation("Isi file bukan DOCX yang valid".to_string()))?;
    let mut entry = archive
        .by_name("word/document.xml")
        .map_err(|_| ServiceError::Validation("DOCX tidak memuat word/document.xml".to_string()))?;
    if entry.size() > MAX_DOCX_XML_BYTES {
        return Err(ServiceError::Validation(
            "DOCX terlalu besar setelah dekompresi".to_string(),
        ));
    }

    let mut xml = String::new();
    (&mut entry)
        .take(MAX_DOCX_XML_BYTES + 1)
        .read_to_string(&mut xml)
        .map_err(|_| ServiceError::Validation("DOCX tidak dapat dibaca".to_string()))?;
    if xml.len() as u64 > MAX_DOCX_XML_BYTES {
        return Err(ServiceError::Validation(
            "DOCX terlalu besar setelah dekompresi".to_string(),
        ));
    }

    let text = docx_xml_to_text(&xml)?;
    Ok(vec![PageText {
        page_number: None,
        text,
    }])
}

/// Konversi XML `word/document.xml` menjadi teks per paragraf.
/// `<w:p>` menjadi baris baru, `<w:t>` menjadi isi teks, `<w:tab/>` & `<w:br/>`
/// dihormati; elemen lain diabaikan.
pub fn docx_xml_to_text(xml: &str) -> Result<String, ServiceError> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut output = String::new();
    let mut in_text = false;
    let mut paragraph = String::new();
    let mut buffer = Vec::new();

    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(event)) => {
                let name = event.name();
                if name.as_ref() == b"w:t" {
                    in_text = true;
                } else if name.as_ref() == b"w:tab" {
                    paragraph.push(' ');
                } else if name.as_ref() == b"w:br" || name.as_ref() == b"w:cr" {
                    paragraph.push('\n');
                }
            }
            Ok(Event::Empty(event)) => {
                let name = event.name();
                if name.as_ref() == b"w:tab" {
                    paragraph.push(' ');
                } else if name.as_ref() == b"w:br" || name.as_ref() == b"w:cr" {
                    paragraph.push('\n');
                }
            }
            Ok(Event::Text(event)) => {
                if in_text {
                    let decoded = event.unescape().map_err(|_| {
                        ServiceError::Validation("XML DOCX tidak valid".to_string())
                    })?;
                    paragraph.push_str(&decoded);
                }
            }
            Ok(Event::CData(event)) => {
                if in_text {
                    paragraph.push_str(&String::from_utf8_lossy(&event.into_inner()));
                }
            }
            Ok(Event::End(event)) => {
                let name = event.name();
                if name.as_ref() == b"w:t" {
                    in_text = false;
                } else if name.as_ref() == b"w:p" {
                    output.push_str(paragraph.trim());
                    output.push_str("\n\n");
                    paragraph.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => {
                return Err(ServiceError::Validation("XML DOCX tidak valid".to_string()));
            }
            _ => {}
        }
        buffer.clear();
    }
    if !paragraph.trim().is_empty() {
        output.push_str(paragraph.trim());
    }
    Ok(output)
}

// =====================================================================
// HTML
// =====================================================================

/// Ekstrak teks yang terlihat dari HTML. Seluruh isi dokumen di-walk; blok
/// `<script>/<style>/<head>/...` dilewati, tag blok menjadi baris baru.
pub fn html_to_text(html: &str) -> String {
    use scraper::node::Node;
    use scraper::Html;

    const BLOCK_TAGS: &[&str] = &[
        "p",
        "div",
        "section",
        "article",
        "header",
        "footer",
        "main",
        "aside",
        "nav",
        "li",
        "ul",
        "ol",
        "tr",
        "table",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "blockquote",
        "pre",
        "br",
        "hr",
        "dd",
        "dt",
        "dl",
        "figure",
        "figcaption",
        "td",
        "th",
    ];
    const SKIP_TAGS: &[&str] = &[
        "script", "style", "noscript", "template", "svg", "head", "iframe", "object", "embed",
    ];

    fn walk(
        node: ego_tree::NodeRef<'_, Node>,
        output: &mut String,
        inside_pre: bool,
        skip_depth: usize,
    ) {
        let mut skip_depth = skip_depth;
        match node.value() {
            Node::Text(text) => {
                if skip_depth > 0 {
                    return;
                }
                if inside_pre {
                    output.push_str(&text.text);
                } else {
                    for ch in text.text.chars() {
                        output.push(if ch.is_whitespace() { ' ' } else { ch });
                    }
                }
                return;
            }
            Node::Element(element) => {
                let name = element.name();
                if SKIP_TAGS.contains(&name) {
                    skip_depth += 1;
                }
                if skip_depth == 0 {
                    let is_block = BLOCK_TAGS.contains(&name);
                    let is_br = name == "br";
                    if is_block && !is_br {
                        output.push('\n');
                    }
                    for child in node.children() {
                        walk(child, output, inside_pre || name == "pre", skip_depth);
                    }
                    if is_br || is_block {
                        output.push('\n');
                    }
                    return;
                }
            }
            _ => {}
        }
        if skip_depth == 0 || matches!(node.value(), Node::Element(_)) {
            for child in node.children() {
                walk(child, output, inside_pre, skip_depth);
            }
        }
    }

    let document = Html::parse_document(html);
    let mut output = String::new();
    let root = document.tree.root();
    for child in root.children() {
        walk(child, &mut output, false, 0);
    }
    normalize_text(&output)
}
// =====================================================================
// CSV / JSON / Markdown / plain text
// =====================================================================

/// CSV → teks baris "kolom: nilai" agar konteks header tetap melekat.
pub fn csv_to_text(csv_text: &str) -> String {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .from_reader(csv_text.as_bytes());
    let headers: Vec<String> = match reader.headers() {
        Ok(record) => record
            .iter()
            .map(|value| value.trim().to_string())
            .collect(),
        Err(_) => return normalize_text(csv_text),
    };
    if headers.is_empty() {
        return normalize_text(csv_text);
    }
    let mut lines = vec![headers.join(" | ")];
    for record in reader.records().flatten().take(500_000) {
        let line = headers
            .iter()
            .enumerate()
            .map(|(index, header)| {
                let value = record.get(index).map(str::trim).unwrap_or("");
                if header.is_empty() {
                    value.to_string()
                } else {
                    format!("{header}: {value}")
                }
            })
            .collect::<Vec<_>>()
            .join("; ");
        if !line.trim().is_empty() {
            lines.push(line);
        }
    }
    lines.join("\n")
}

/// JSON → teks datar yang mudah di-chunk: array objek menjadi blok per item
/// `key: value`; objek/array bersarang diringkas dalam satu baris.
pub fn json_to_text(json_text: &str) -> Result<String, ServiceError> {
    let value: serde_json::Value = serde_json::from_str(json_text)
        .map_err(|_| ServiceError::Validation("JSON tidak valid".to_string()))?;
    let mut blocks: Vec<String> = Vec::new();
    match value {
        serde_json::Value::Array(items) => {
            for item in items.into_iter().take(200_000) {
                blocks.push(flatten_json_value(&item, 1));
            }
        }
        other => blocks.push(flatten_json_value(&other, 1)),
    }
    let text = blocks
        .into_iter()
        .filter(|block| !block.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        return Err(ServiceError::Validation(
            "JSON tidak memiliki nilai teks untuk diekstrak".to_string(),
        ));
    }
    Ok(text)
}

fn flatten_json_value(value: &serde_json::Value, _depth: usize) -> String {
    let join_inline = |items: &[serde_json::Value]| {
        items
            .iter()
            .map(|item| flatten_json_value(item, 0))
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match value {
        serde_json::Value::Null => String::new(),
        serde_json::Value::Bool(flag) => flag.to_string(),
        serde_json::Value::Number(number) => number.to_string(),
        serde_json::Value::String(text) => text.trim().to_string(),
        serde_json::Value::Array(items) => join_inline(items),
        serde_json::Value::Object(map) => {
            let mut parts = Vec::new();
            for (key, item) in map {
                let flat = match item {
                    serde_json::Value::Array(inner) => join_inline(inner),
                    other => flatten_json_value(other, 0),
                };
                if flat.is_empty() {
                    continue;
                }
                parts.push(format!("{key}: {flat}"));
            }
            parts.join("; ")
        }
    }
}
/// Markdown → teks: buang penanda sintaks (heading, list, tebal, kode, link
/// dipertahankan labelnya), gambar & blok kode dipertahankan isinya.
pub fn markdown_to_text(markdown: &str) -> String {
    let mut output = String::new();
    let mut in_code_block = false;
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block {
            output.push_str(line);
            output.push('\n');
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        let line = if (1..=6).contains(&hashes) && trimmed.chars().nth(hashes) == Some(' ') {
            trimmed[hashes..].trim_start()
        } else {
            trimmed
        };
        let line = line.trim_start_matches('>').trim_start();
        let line = if line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ") {
            &line[2..]
        } else if let Some(rest) = strip_ordered_list(line) {
            rest
        } else {
            line
        };
        let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
        if compact.len() >= 3 && compact.chars().all(|c| c == '-' || c == '*' || c == '_') {
            continue;
        }
        let processed = strip_inline_markdown(line);
        output.push_str(processed.trim());
        output.push('\n');
    }
    normalize_text(&output)
}

fn strip_ordered_list(line: &str) -> Option<&str> {
    let digits: String = line.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let rest = &line[digits.len()..];
    if let Some(after) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
        return Some(after);
    }
    None
}

fn strip_inline_markdown(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut result = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        // Gambar: `![alt](url)` → `alt`
        if ch == '!' && chars.get(i + 1) == Some(&'[') {
            if let Some((alt, next)) = parse_bracket(&chars, i + 2) {
                let alt = alt.trim();
                if !alt.is_empty() {
                    result.push_str(alt);
                }
                i = skip_parens(&chars, next);
                continue;
            }
        }
        // Link: `[label](url)` → `label` (atau url bila label kosong)
        if ch == '[' {
            if let Some((label, next)) = parse_bracket(&chars, i + 1) {
                if chars.get(next) == Some(&'(') {
                    let end = skip_parens(&chars, next);
                    let label_clean = strip_emphasis(&label);
                    if label_clean.trim().is_empty() {
                        let url: String = chars[next + 1..end.saturating_sub(1).min(chars.len())]
                            .iter()
                            .collect();
                        result.push_str(url.trim());
                    } else {
                        result.push_str(label_clean.trim());
                    }
                    i = end;
                    continue;
                }
            }
        }
        result.push(ch);
        i += 1;
    }
    strip_emphasis(&result)
}

/// Parse `[...]` mulai dari posisi `start` (setelah `[`). Mengembalikan isi
/// dan indeks setelah `]`.
fn parse_bracket(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut depth = 1;
    let mut i = start;
    while i < chars.len() {
        match chars[i] {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some((chars[start..i].iter().collect(), i + 1));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Bila `chars[start] == '('`, kembalikan indeks setelah `)` pasangannya.
fn skip_parens(chars: &[char], start: usize) -> usize {
    if chars.get(start) != Some(&'(') {
        return start;
    }
    let mut depth = 0usize;
    let mut i = start;
    while i < chars.len() {
        match chars[i] {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    chars.len()
}

/// Buang `**tebal**`, `*miring*`, `__garis__`, `` `kode` ``, `~~coret~~`.
/// Underscore di tengah kata (snake_case) tidak disentuh.
fn strip_emphasis(text: &str) -> String {
    let mut out = text.to_string();
    for marker in ["**", "__", "~~", "`", "*"] {
        while out.contains(marker) {
            out = out.replacen(marker, "", 1);
        }
    }
    strip_single_underscore(&out)
}

fn strip_single_underscore(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (index, ch) in chars.iter().enumerate() {
        if *ch == '_' {
            let prev_alnum = index > 0 && chars[index - 1].is_ascii_alphanumeric();
            let next_alnum = chars
                .get(index + 1)
                .is_some_and(|next| next.is_ascii_alphanumeric());
            if prev_alnum && next_alnum {
                out.push('_');
                continue;
            }
            continue;
        }
        out.push(*ch);
    }
    out
}

// =====================================================================
// URL + SSRF protection
// =====================================================================

/// URL yang sudah divalidasi. `addrs` berisi IP hasil resolusi DNS yang
/// semuanya publik (dipakai untuk mem-pin koneksi agar tidak bisa di-rebind).
#[derive(Debug, Clone)]
pub struct ValidatedUrl {
    pub url: url::Url,
    pub host: String,
    pub addrs: Vec<IpAddr>,
}

#[derive(Debug, Clone)]
pub struct UrlFetchResult {
    pub final_url: String,
    pub content_type: Option<String>,
    pub text: String,
}

/// Validasi sintaks URL + skema + kredensial + hostname terlarang + IP literal
/// (tanpa DNS). Dipakai oleh service saat enqueue.
pub fn parse_and_validate_url(raw: &str) -> Result<url::Url, ServiceError> {
    parse_and_validate_url_with_allowlist(raw, &[])
}

/// Seperti `parse_and_validate_url`, tetapi host di `extra_allowed_hosts`
/// (mis. IP loopback yang diizinkan eksplisit lewat
/// `RAG_URL_EXTRA_ALLOWED_HOSTS` untuk development) tidak ditolak di tahap
/// sintaks. Semua proteksi lain tetap berlaku.
pub fn parse_and_validate_url_with_allowlist(
    raw: &str,
    extra_allowed_hosts: &[String],
) -> Result<url::Url, ServiceError> {
    parse_and_validate_url_inner(raw, extra_allowed_hosts, true)
}

/// Implementasi validasi sintaks URL. enforce_ip_public = false dipakai oleh
/// alidate_url_with_dns yang memvalidasi IP setelah resolusi DNS (dengan
/// allowlist eksplisit).
fn parse_and_validate_url_inner(
    raw: &str,
    extra_allowed_hosts: &[String],
    enforce_ip_public: bool,
) -> Result<url::Url, ServiceError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServiceError::Validation("URL wajib diisi".to_string()));
    }
    if trimmed.chars().count() > 2000 {
        return Err(ServiceError::Validation(
            "URL maksimal 2000 karakter".to_string(),
        ));
    }
    let parsed = url::Url::parse(trimmed)
        .map_err(|_| ServiceError::Validation("URL tidak valid".to_string()))?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(ServiceError::Validation(
            "URL harus menggunakan http atau https".to_string(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ServiceError::Validation(
            "URL tidak boleh memuat kredensial".to_string(),
        ));
    }
    if parsed.port() == Some(0) {
        return Err(ServiceError::Validation("Port URL tidak valid".to_string()));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| ServiceError::Validation("URL tidak memiliki host".to_string()))?
        .to_ascii_lowercase();
    if host.is_empty() || host.len() > 253 {
        return Err(ServiceError::Validation("Host URL tidak valid".to_string()));
    }

    let extra_allowed_first = extra_allowed_hosts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&host));

    let blocked_suffixes = [
        ".local",
        ".internal",
        ".localhost",
        ".arpa",
        ".home.arpa",
        ".lan",
        ".intranet",
        ".corp",
        ".svc",
        ".cluster.local",
    ];
    let blocked_exact = [
        "localhost",
        "local",
        "internal",
        "metadata",
        "metadata.google.internal",
    ];
    if !extra_allowed_first
        && (blocked_exact.contains(&host.as_str())
            || blocked_suffixes.iter().any(|suffix| host.ends_with(suffix)))
    {
        return Err(ServiceError::Validation(
            "Host URL tidak diizinkan".to_string(),
        ));
    }

    // url::Url::host_str() untuk IPv6 mengembalikan [::1]; lepas kurung siku
    // sebelum parse IP.
    let bare_host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare_host.parse::<IpAddr>() {
        let extra_allowed = extra_allowed_hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&host));
        if enforce_ip_public && !extra_allowed && !is_public_ip(ip) {
            return Err(ServiceError::Validation(
                "Alamat IP privat/loopback tidak diizinkan".to_string(),
            ));
        }
    }

    Ok(parsed)
}

/// Apakah IP publik (bukan loopback/privat/CGNAT/link-local/multicast/dll).
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_v4(mapped);
            }
            let segments = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segments[0] & 0xfe00) == 0xfc00 // unique local fc00::/7
                || (segments[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
                || (segments[0] == 0x2001 && segments[1] == 0x0db8) // documentation
                || (segments[0] == 0x0100 && segments[1..4].iter().all(|s| *s == 0)))
            // discard
        }
    }
}

fn is_public_v4(v4: std::net::Ipv4Addr) -> bool {
    let octets = v4.octets();
    !(v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_documentation()
        || v4.is_unspecified()
        || v4.is_multicast()
        || octets[0] == 0
        || octets[0] >= 224
        || (octets[0] == 100 && (64..128).contains(&octets[1])) // CGNAT
        || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
        || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19)) // benchmarking
        || (octets[0] == 198 && octets[1] == 51 && octets[2] == 100) // TEST-NET-2
        || (octets[0] == 203 && octets[1] == 0 && octets[2] == 113)) // TEST-NET-3
}

/// Validasi URL + resolusi DNS. Semua alamat hasil resolusi harus publik,
/// kecuali host ada di allowlist eksplisit (`RAG_URL_EXTRA_ALLOWED_HOSTS`).
pub async fn validate_url_with_dns(
    raw: &str,
    extra_allowed_hosts: &[String],
) -> Result<ValidatedUrl, ServiceError> {
    let parsed = parse_and_validate_url_inner(raw, extra_allowed_hosts, false)?;
    let host = parsed
        .host_str()
        .ok_or_else(|| ServiceError::Validation("URL tidak memiliki host".to_string()))?
        .to_ascii_lowercase();
    let extra_allowed = extra_allowed_hosts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&host));
    let bare_host = host.trim_start_matches('[').trim_end_matches(']');

    if let Ok(ip) = bare_host.parse::<IpAddr>() {
        if !extra_allowed && !is_public_ip(ip) {
            return Err(ServiceError::Validation(
                "Alamat IP privat/loopback tidak diizinkan".to_string(),
            ));
        }
        return Ok(ValidatedUrl {
            url: parsed,
            host,
            addrs: vec![ip],
        });
    }

    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| ServiceError::Validation("Port URL tidak valid".to_string()))?;
    let lookup_host = host.clone();
    let resolved = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || {
            (lookup_host.as_str(), port)
                .to_socket_addrs()
                .map(|addrs| addrs.map(|addr| addr.ip()).collect::<Vec<_>>())
                .unwrap_or_default()
        }),
    )
    .await
    .map_err(|_| ServiceError::Validation("Resolusi DNS URL timeout".to_string()))?
    .map_err(|err| ServiceError::internal(format!("dns task: {err}")))?;

    if resolved.is_empty() {
        return Err(ServiceError::Validation(format!(
            "Host {host} tidak dapat diresolusi"
        )));
    }
    if !extra_allowed && resolved.iter().any(|ip| !is_public_ip(*ip)) {
        return Err(ServiceError::Validation(
            "Host URL mengarah ke alamat privat/loopback yang tidak diizinkan".to_string(),
        ));
    }
    if extra_allowed && resolved.iter().any(|ip| !is_public_ip(*ip)) {
        tracing::warn!("[url] host {host} ada di allowlist eksplisit dan diizinkan (IP privat)");
    }

    Ok(ValidatedUrl {
        url: parsed,
        host,
        addrs: resolved,
    })
}

/// Fetch halaman web dengan proteksi SSRF penuh:
/// - validasi sintaks + hostname/IP + resolusi DNS (semua IP harus publik)
/// - redirect manual (maks 3) dengan validasi ulang di setiap lompatan
/// - timeout per request
/// - batas ukuran respons (streaming, berhenti bila melebihi batas)
/// - hanya tipe konten teks/HTML/JSON/XML/CSV
/// - koneksi di-resolve ke IP yang sudah tervalidasi (mitigasi DNS rebinding)
pub async fn fetch_url(state: &AppState, raw_url: &str) -> Result<UrlFetchResult, ServiceError> {
    let max_bytes = state.config.url_ingestion_max_bytes;
    let timeout = Duration::from_secs(state.config.url_ingestion_timeout_secs.max(3));
    let extra_hosts = &state.config.url_ingestion_extra_hosts;

    let mut current = validate_url_with_dns(raw_url, extra_hosts).await?;
    let mut redirects = 0usize;

    loop {
        let target = current.url.clone();
        let host = current.host.clone();
        let extra_allowed = extra_hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&host));
        let port = target.port_or_known_default().unwrap_or(80);

        let client = reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("rag-engine/0.1 (+url-ingestion)")
            .build()
            .map_err(|err| ServiceError::internal(format!("http client: {err}")))?;

        let bare_host_for_pin = host.trim_start_matches('[').trim_end_matches(']');
        let mut request = client.get(target.clone());
        // Host di allowlist eksplisit juga dipin ke IP hasil resolusi agar tidak
        // bisa di-rebind; host biasa wajib publik (sudah divalidasi di atas).
        if bare_host_for_pin.parse::<IpAddr>().is_err() {
            // Pin koneksi ke IP tervalidasi — hostname & SNI tetap asli.
            // `ClientBuilder::resolve` memetakan hostname → SocketAddr pada
            // tingkat DNS resolver sehingga tidak bisa di-rebind ke IP privat.
            if let Some(ip) = current
                .addrs
                .iter()
                .find(|ip| extra_allowed || is_public_ip(**ip))
            {
                let addr = SocketAddr::new(*ip, port);
                let pinned = reqwest::Client::builder()
                    .timeout(timeout)
                    .connect_timeout(Duration::from_secs(5))
                    .redirect(reqwest::redirect::Policy::none())
                    .user_agent("rag-engine/0.1 (+url-ingestion)")
                    .resolve(&host, addr)
                    .build()
                    .map_err(|err| ServiceError::internal(format!("http client: {err}")))?;
                request = pinned.get(target.clone());
            }
        }

        let response = tokio::time::timeout(timeout, request.send())
            .await
            .map_err(|_| ServiceError::Validation("Permintaan URL timeout".to_string()))?
            .map_err(|err| {
                tracing::warn!("[url] fetch gagal: {err}");
                ServiceError::Validation("Gagal mengambil URL tujuan".to_string())
            })?;

        let status = response.status();
        if status.is_redirection() {
            if redirects >= MAX_URL_REDIRECTS {
                return Err(ServiceError::Validation(
                    "Terlalu banyak redirect saat mengambil URL".to_string(),
                ));
            }
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| {
                    ServiceError::Validation("Redirect tanpa header Location".to_string())
                })?
                .to_string();
            let next = target
                .join(&location)
                .map_err(|_| ServiceError::Validation("URL redirect tidak valid".to_string()))?;
            current = validate_url_with_dns(next.as_str(), extra_hosts).await?;
            redirects += 1;
            continue;
        }

        if !status.is_success() {
            return Err(ServiceError::Validation(format!(
                "URL tujuan mengembalikan status {}",
                status.as_u16()
            )));
        }

        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            });
        if let Some(ref mime) = content_type {
            if !mime.is_empty()
                && !matches!(
                    mime.as_str(),
                    "text/html"
                        | "application/xhtml+xml"
                        | "text/plain"
                        | "text/markdown"
                        | "text/csv"
                        | "application/csv"
                        | "application/json"
                        | "text/json"
                        | "application/xml"
                        | "text/xml"
                )
            {
                return Err(ServiceError::Validation(format!(
                    "Tipe konten URL tidak didukung: {mime}"
                )));
            }
        }

        if let Some(length) = response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
        {
            if length > max_bytes as u64 {
                return Err(ServiceError::Validation(format!(
                    "Ukuran halaman melebihi batas ({} byte)",
                    max_bytes
                )));
            }
        }

        use futures::StreamExt;
        let mut stream = response.bytes_stream();
        let mut collected = Vec::new();
        while let Some(chunk) = tokio::time::timeout(timeout, stream.next())
            .await
            .map_err(|_| ServiceError::Validation("URL timeout saat membaca isi".to_string()))?
        {
            let chunk =
                chunk.map_err(|_| ServiceError::Validation("Gagal membaca isi URL".to_string()))?;
            if collected.len() + chunk.len() > max_bytes {
                return Err(ServiceError::Validation(format!(
                    "Ukuran halaman melebihi batas ({} byte)",
                    max_bytes
                )));
            }
            collected.extend_from_slice(&chunk);
        }

        let raw_text = String::from_utf8_lossy(&collected).to_string();
        let text = match content_type.as_deref() {
            Some("application/json") | Some("text/json") => {
                json_to_text(&raw_text).unwrap_or_else(|_| normalize_text(&raw_text))
            }
            Some("text/csv") | Some("application/csv") => csv_to_text(&raw_text),
            Some("application/xml") | Some("text/xml") => text_from_xml(&raw_text),
            _ => {
                if looks_like_html(&raw_text, &target) {
                    html_to_text(&raw_text)
                } else {
                    normalize_text(&raw_text)
                }
            }
        };
        if normalize_text(&text).is_empty() {
            return Err(ServiceError::Validation(
                "Tidak ada teks yang dapat diekstrak dari URL".to_string(),
            ));
        }

        return Ok(UrlFetchResult {
            final_url: target.to_string(),
            content_type,
            text,
        });
    }
}

fn looks_like_html(body: &str, url: &url::Url) -> bool {
    let head: String = body
        .chars()
        .take(1024)
        .collect::<String>()
        .to_ascii_lowercase();
    head.contains("<html")
        || head.contains("<!doctype html")
        || head.contains("<body")
        || url
            .path()
            .rsplit('.')
            .next()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
}

fn text_from_xml(xml: &str) -> String {
    let mut out = String::new();
    let mut inside_tag = false;
    for ch in xml.chars() {
        match ch {
            '<' => inside_tag = true,
            '>' => {
                inside_tag = false;
                out.push(' ');
            }
            _ if !inside_tag => out.push(ch),
            _ => {}
        }
    }
    let decoded = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    normalize_text(&decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_extraction_skips_scripts_and_keeps_blocks() {
        let html = r#"<html><head><title>Judul</title><style>p{color:red}</style></head>
        <body><script>alert('xss')</script><h1>Kebijakan</h1><p>Retur berlaku
        <b>30 hari</b>.</p><ul><li>Satu</li><li>Dua</li></ul><!-- komentar --></body></html>"#;
        let text = html_to_text(html);
        assert!(text.contains("Kebijakan"));
        assert!(text.contains("Retur berlaku 30 hari"));
        assert!(text.contains("Satu"));
        assert!(text.contains("Dua"));
        assert!(!text.contains("alert"));
        assert!(!text.contains("color:red"));
        assert!(!text.contains("komentar"));
    }

    #[test]
    fn csv_extraction_attaches_headers() {
        let csv_text = "nama,harga\nApel,1000\nJeruk,2000\n";
        let text = csv_to_text(csv_text);
        assert!(text.contains("nama | harga"));
        assert!(text.contains("nama: Apel; harga: 1000"));
        assert!(text.contains("nama: Jeruk; harga: 2000"));
    }

    #[test]
    fn json_extraction_flattens_array_of_objects() {
        let text =
            json_to_text(r#"[{"nama":"Apel","harga":1000,"tags":["a","b"]},{"nama":"Jeruk"}]"#)
                .unwrap();
        assert!(
            text.contains("nama: Apel")
                && text.contains("harga: 1000")
                && text.contains("tags: a, b"),
            "{text}"
        );
        assert!(text.contains("nama: Jeruk"));
        assert!(json_to_text("bukan json").is_err());
    }

    #[test]
    fn markdown_extraction_strips_syntax_keeps_content() {
        let md = "# Judul\n\n- **Poin** satu\n- Lihat [dokumen](https://example.com/doc)\n\n```\nkode = 1\n```\n\n> kutipan _miring_ dan snake_case_name";
        let text = markdown_to_text(md);
        assert!(text.contains("Judul"));
        assert!(text.contains("Poin satu"));
        assert!(text.contains("Lihat dokumen"));
        assert!(!text.contains("https://example.com/doc"));
        assert!(text.contains("kode = 1"));
        assert!(text.contains("kutipan miring dan snake_case_name"));
        assert!(!text.contains("**"));
        assert!(!text.contains("```"));
    }

    #[test]
    fn docx_xml_extracts_paragraphs() {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
            <w:p><w:r><w:t>Halo </w:t></w:r><w:r><w:t>dunia</w:t></w:r></w:p>
            <w:p><w:r><w:t>Paragraf kedua &amp; lagi</w:t></w:r></w:p></w:body></w:document>"#;
        let text = docx_xml_to_text(xml).unwrap();
        assert!(text.contains("Halo dunia"));
        assert!(text.contains("Paragraf kedua & lagi"));
    }

    #[test]
    fn docx_zip_with_document_xml_is_extracted() {
        // Bangun DOCX minimal di memori.
        let mut buffer = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buffer);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer.start_file("word/document.xml", options).unwrap();
            std::io::Write::write_all(
                &mut writer,
                br#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Isi DOCX uji</w:t></w:r></w:p></w:body></w:document>"#,
            )
            .unwrap();
            writer.finish().unwrap();
        }
        let pages = extract_docx(buffer.get_ref()).unwrap();
        assert!(pages[0].text.contains("Isi DOCX uji"));
        // ZIP tanpa document.xml ditolak.
        let mut plain = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut plain);
            writer
                .start_file("lain.txt", zip::write::SimpleFileOptions::default())
                .unwrap();
            std::io::Write::write_all(&mut writer, b"x").unwrap();
            writer.finish().unwrap();
        }
        assert!(extract_docx(plain.get_ref()).is_err());
    }

    #[test]
    fn ssrf_blocks_private_loopback_and_special_hosts() {
        assert!(parse_and_validate_url("http://127.0.0.1/").is_err());
        assert!(parse_and_validate_url("http://10.0.0.1/").is_err());
        assert!(parse_and_validate_url("http://192.168.1.1/").is_err());
        assert!(parse_and_validate_url("http://169.254.169.254/latest/meta-data").is_err());
        assert!(parse_and_validate_url("http://100.64.0.1/").is_err());
        assert!(parse_and_validate_url("http://[::1]/").is_err());
        assert!(parse_and_validate_url("http://[::ffff:127.0.0.1]/").is_err());
        assert!(parse_and_validate_url("http://[fc00::1]/").is_err());
        assert!(parse_and_validate_url("http://localhost/").is_err());
        assert!(parse_and_validate_url("http://api.internal/").is_err());
        assert!(parse_and_validate_url("http://foo.localhost/").is_err());
        assert!(parse_and_validate_url("file:///etc/passwd").is_err());
        assert!(parse_and_validate_url("gopher://example.com/").is_err());
        assert!(parse_and_validate_url("http://user:pass@example.com/").is_err());
        assert!(parse_and_validate_url("https://example.com/path?q=1").is_ok());
        assert!(parse_and_validate_url("http://93.184.216.34/").is_ok());
    }

    #[test]
    fn public_ip_classification() {
        assert!(is_public_ip("93.184.216.34".parse().unwrap()));
        assert!(is_public_ip("8.8.8.8".parse().unwrap()));
        assert!(is_public_ip(
            "2606:2800:220:1:248:1893:25c8:1946".parse().unwrap()
        ));
        assert!(!is_public_ip("192.168.0.1".parse().unwrap()));
        assert!(!is_public_ip("172.16.0.1".parse().unwrap()));
        assert!(!is_public_ip("0.0.0.0".parse().unwrap()));
        assert!(!is_public_ip("224.0.0.1".parse().unwrap()));
        assert!(!is_public_ip("fe80::1".parse().unwrap()));
    }
}
