//! Perakitan konteks retrieval untuk chat: memilih hit, membatasi jumlah
//! token konteks, dan memberi nomor sumber `[n]` yang dipakai untuk sitasi.
//!
//! Konteks retrieval selalu diperlakukan sebagai **data tidak tepercaya**:
//! isinya tidak pernah diterjemahkan sebagai instruksi (lihat
//! `prompt_builder`).

use crate::dtos::dto_rag::{RagCitation, RagSearchHit};

/// Batas aman perkiraan jumlah karakter per token. Estimasi dibuat
/// konservatif (lebih banyak token per karakter) agar batas token konteks
/// tidak terlampaui.
const CHARS_PER_TOKEN: usize = 4;
/// Panjang maksimum excerpt sitasi yang dikembalikan ke client.
pub const MAX_EXCERPT_CHARS: usize = 280;

/// Satu sumber konteks bernomor untuk prompt.
#[derive(Debug, Clone)]
pub struct ContextSource {
    /// Nomor sumber 1-based (`[1]`, `[2]`, ...).
    pub index: usize,
    pub chunk_id: uuid::Uuid,
    pub document_id: uuid::Uuid,
    pub document_title: String,
    pub page_number: Option<i32>,
    pub chunk_index: i32,
    pub url: Option<String>,
    pub content: String,
}

#[derive(Debug, Clone, Default)]
pub struct AssembledContext {
    pub sources: Vec<ContextSource>,
    pub estimated_tokens: usize,
    pub dropped: usize,
}

/// Perkiraan kasar jumlah token.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(CHARS_PER_TOKEN).max(1)
}

/// Buang karakter kontrol berbahaya (kecuali newline & tab) dari teks
/// dokumen sebelum dimasukkan ke prompt.
pub fn sanitize_context_text(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\r' | '\t'))
        .map(|ch| match ch {
            '\r' => ' ',
            other => other,
        })
        .collect()
}

/// Buat excerpt pendek satu baris untuk sitasi.
pub fn excerpt(text: &str) -> String {
    let normalized: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= MAX_EXCERPT_CHARS {
        return normalized;
    }
    let mut out: String = normalized.chars().take(MAX_EXCERPT_CHARS).collect();
    out.push('…');
    out
}

/// Susun konteks bernomor dari hasil pencarian, dibatasi `max_context_tokens`.
/// Sumber yang tidak muat dibuang (bukan dipotong diam-diam menjadi fragmen
/// yang menyesatkan); `dropped` mencatat jumlahnya.
pub fn assemble_context(hits: &[RagSearchHit], max_context_tokens: usize) -> AssembledContext {
    let budget = max_context_tokens.max(64);
    let mut assembled = AssembledContext::default();
    for hit in hits {
        let content = sanitize_context_text(&hit.content);
        if content.trim().is_empty() {
            continue;
        }
        let index = assembled.sources.len() + 1;
        let header = format!(
            "[{index}] {} (halaman: {})",
            hit.source.document_title,
            hit.page_number
                .map(|p| p.to_string())
                .unwrap_or_else(|| "-".to_string())
        );
        let token_cost = estimate_tokens(&header) + estimate_tokens(&content) + 8;
        if assembled.estimated_tokens + token_cost > budget {
            assembled.dropped += 1;
            continue;
        }
        assembled.estimated_tokens += token_cost;
        assembled.sources.push(ContextSource {
            index,
            chunk_id: hit.chunk_id,
            document_id: hit.document_id,
            document_title: hit.source.document_title.clone(),
            page_number: hit.page_number,
            chunk_index: hit.chunk_index,
            url: hit.source.url.clone(),
            content,
        });
    }
    assembled
}

/// Ubah sumber konteks menjadi sitasi publik (hanya sumber yang benar-benar
/// dimasukkan ke konteks yang boleh dikutip).
pub fn citations_from_sources(sources: &[ContextSource]) -> Vec<RagCitation> {
    sources
        .iter()
        .map(|source| RagCitation {
            index: source.index,
            chunk_id: source.chunk_id,
            document_id: source.document_id,
            document_title: source.document_title.clone(),
            page_number: source.page_number,
            chunk_index: source.chunk_index,
            url: source.url.clone(),
            excerpt: excerpt(&source.content),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dtos::dto_rag::RagSearchSource;

    fn hit(n: u8, content: &str) -> RagSearchHit {
        RagSearchHit {
            chunk_id: uuid::Uuid::from_bytes([n; 16]),
            document_id: uuid::Uuid::from_bytes([n + 100; 16]),
            collection_id: uuid::Uuid::from_bytes([1; 16]),
            content: content.to_string(),
            score: 0.5,
            semantic_score: Some(0.5),
            keyword_score: None,
            page_number: Some(1),
            chunk_index: 0,
            source: RagSearchSource {
                document_id: uuid::Uuid::from_bytes([n + 100; 16]),
                document_title: format!("Doc {n}"),
                page_number: Some(1),
                chunk_index: 0,
                url: None,
            },
        }
    }

    #[test]
    fn assemble_context_numbers_sources_and_respects_budget() {
        let hits = vec![
            hit(1, "Kebijakan retur berlaku 30 hari."),
            hit(2, &"Pengiriman kurir maksimal 2 hari kerja. ".repeat(50)),
            hit(3, "Garansi produk 1 tahun."),
        ];
        let assembled = assemble_context(&hits, 80);
        assert_eq!(assembled.sources[0].index, 1);
        // Sumber besar (hit ke-2) melebihi budget → dibuang.
        assert!(assembled.sources.iter().all(|s| s.index <= 2));
        assert!(assembled.dropped >= 1);
        assert!(assembled.estimated_tokens <= 80);
        let citations = citations_from_sources(&assembled.sources);
        assert_eq!(citations.len(), assembled.sources.len());
        assert_eq!(citations[0].index, 1);
        assert!(citations[0].excerpt.len() <= MAX_EXCERPT_CHARS + 4);
    }

    #[test]
    fn sanitize_strips_control_characters_keeping_newlines() {
        let dirty = "baris satu\u{0000}\u{0007}\nbaris dua\r\nselesai";
        let clean = sanitize_context_text(dirty);
        assert!(!clean.contains('\u{0000}'));
        assert!(!clean.contains('\u{0007}'));
        assert!(clean.contains('\n'));
        assert!(!clean.contains('\r'));
    }
}
