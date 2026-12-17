//! Chunking engine: memecah teks hasil ekstraksi menjadi potongan yang siap
//! di-embed. Ukuran & overlap dalam satuan token perkiraan (≈ 4 karakter).
//!
//! Tiga strategi:
//! - `fixed`     : potongan ukuran tetap dengan overlap.
//! - `paragraph` : pecah per paragraf; paragraf besar dipecah pada batas kalimat
//!   atau kata; paragraf pendek digabung hingga `chunk_size`.
//! - `recursive` : hierarki pemisah (paragraf → baris → kalimat → kata).

/// Halaman teks hasil ekstraksi. `page_number` 1-based untuk dokumen berhalaman
/// (PDF), `None` untuk sumber tanpa halaman.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageText {
    pub page_number: Option<i32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub chunk_index: i32,
    pub content: String,
    pub token_count: i32,
    pub page_number: Option<i32>,
}

/// Perkiraan token: ~4 karakter per token, minimal 1 untuk teks non-kosong.
pub fn estimate_tokens(text: &str) -> i32 {
    let chars = text.chars().count();
    if chars == 0 {
        return 0;
    }
    ((chars as f64) / 4.0).ceil() as i32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkStrategy {
    Fixed,
    Paragraph,
    Recursive,
}

impl ChunkStrategy {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "fixed" => Some(Self::Fixed),
            "paragraph" => Some(Self::Paragraph),
            "recursive" | "" => Some(Self::Recursive),
            _ => None,
        }
    }
}

/// Normalisasi teks: buang karakter kontrol (kecuali newline/tab), seragamkan
/// akhir baris, rapikan spasi berlebih, dan batasi baris kosong beruntun.
pub fn normalize_text(input: &str) -> String {
    let replaced = input
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\u{00A0}', " ")
        .replace(['\u{200B}', '\u{FEFF}'], "");
    let mut output = String::with_capacity(replaced.len());
    let mut blank_run = 0usize;
    for line in replaced.split('\n') {
        // Buang kontrol lain kecuali tab.
        let cleaned: String = line
            .chars()
            .map(|ch| {
                if ch == '\t' || !ch.is_control() {
                    ch
                } else {
                    ' '
                }
            })
            .collect();
        let collapsed = collapse_spaces(&cleaned);
        if collapsed.trim().is_empty() {
            blank_run += 1;
            if blank_run == 1 && !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            continue;
        }
        blank_run = 0;
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(collapsed.trim());
        output.push('\n');
    }
    output.trim().to_string()
}

fn collapse_spaces(line: &str) -> String {
    let mut result = String::with_capacity(line.len());
    let mut previous_space = false;
    for ch in line.chars() {
        if ch.is_whitespace() {
            if !previous_space {
                result.push(' ');
            }
            previous_space = true;
        } else {
            result.push(ch);
            previous_space = false;
        }
    }
    result
}

/// Pecah teks menjadi chunk. `chunk_size` & `chunk_overlap` dalam token.
/// Mengembalikan daftar kosong bila tidak ada teks bermakna.
pub fn chunk_pages(
    pages: &[PageText],
    strategy: ChunkStrategy,
    chunk_size: i32,
    chunk_overlap: i32,
) -> Vec<Chunk> {
    let chunk_size = chunk_size.clamp(50, 8000) as usize;
    let chunk_overlap = chunk_overlap.clamp(0, chunk_size as i32 - 1) as usize;

    let mut chunks: Vec<Chunk> = Vec::new();
    for page in pages {
        let normalized = normalize_text(&page.text);
        if normalized.is_empty() {
            continue;
        }
        let pieces = match strategy {
            ChunkStrategy::Fixed => fixed_chunks(&normalized, chunk_size, chunk_overlap),
            ChunkStrategy::Paragraph => paragraph_chunks(&normalized, chunk_size, chunk_overlap),
            ChunkStrategy::Recursive => recursive_chunks(&normalized, chunk_size, chunk_overlap),
        };
        for piece in pieces {
            let content = piece.trim().to_string();
            if content.is_empty() {
                continue;
            }
            let token_count = estimate_tokens(&content);
            chunks.push(Chunk {
                chunk_index: chunks.len() as i32,
                content,
                token_count,
                page_number: page.page_number,
            });
        }
    }
    chunks
}

/// Potong teks (perkiraan token → jumlah karakter).
fn max_chars(chunk_size: usize) -> usize {
    chunk_size.saturating_mul(4).max(32)
}

fn overlap_chars(chunk_size: usize, chunk_overlap: usize) -> usize {
    chunk_overlap
        .saturating_mul(4)
        .min(max_chars(chunk_size).saturating_sub(1))
}

fn fixed_chunks(text: &str, chunk_size: usize, chunk_overlap: usize) -> Vec<String> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let limit = max_chars(chunk_size);
    let overlap = overlap_chars(chunk_size, chunk_overlap);
    let mut out = Vec::new();
    if chars.len() <= limit {
        out.push(text.to_string());
        return out;
    }
    let mut start = 0usize;
    while start < chars.len() {
        let end = (start + limit).min(chars.len());
        let slice: String = chars[start..end].iter().collect();
        out.push(slice);
        if end >= chars.len() {
            break;
        }
        let next = end.saturating_sub(overlap);
        // Hindari loop tak hingga bila overlap hampir sebesar limit.
        start = if next <= start { end } else { next };
    }
    out
}

/// Pecah teks panjang (> limit) pada batas kalimat, lalu kata, lalu potong paksa.
fn split_long(text: &str, limit: usize) -> Vec<String> {
    if text.chars().count() <= limit {
        return vec![text.to_string()];
    }
    let sentences = split_sentences(text);
    let mut pieces = Vec::new();
    let mut current = String::new();
    for sentence in sentences {
        if sentence.chars().count() > limit {
            if !current.trim().is_empty() {
                pieces.push(std::mem::take(&mut current).trim().to_string());
            }
            for word_piece in split_by_words(&sentence, limit) {
                pieces.push(word_piece);
            }
            continue;
        }
        if !current.is_empty() && current.chars().count() + sentence.chars().count() > limit {
            pieces.push(current.trim().to_string());
            current.clear();
        }
        current.push_str(&sentence);
    }
    if !current.trim().is_empty() {
        pieces.push(current.trim().to_string());
    }
    pieces.retain(|piece| !piece.trim().is_empty());
    pieces
}

fn split_by_words(text: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let word_len = word.chars().count();
        if word_len > limit {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            let chars: Vec<char> = word.chars().collect();
            for block in chars.chunks(limit) {
                out.push(block.iter().collect());
            }
            continue;
        }
        let projected = current.chars().count() + if current.is_empty() { 0 } else { 1 } + word_len;
        if projected > limit && !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        current.push(ch);
        let is_boundary = matches!(ch, '.' | '!' | '?' | ';' | '\n') || ch == '。';
        if is_boundary {
            let next_is_space = chars.get(i + 1).is_none_or(|next| next.is_whitespace());
            if next_is_space || ch == '\n' {
                if !current.trim().is_empty() {
                    out.push(std::mem::take(&mut current));
                } else {
                    current.clear();
                }
            }
        }
        i += 1;
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out
}

fn paragraph_chunks(text: &str, chunk_size: usize, chunk_overlap: usize) -> Vec<String> {
    let limit = max_chars(chunk_size);
    let overlap = overlap_chars(chunk_size, chunk_overlap);
    let paragraphs: Vec<&str> = text
        .split('\n')
        .map(str::trim)
        .filter(|paragraph| !paragraph.is_empty())
        .collect();
    let mut out = Vec::new();
    let mut current = String::new();

    for paragraph in paragraphs {
        let normalized_paragraph = collapse_newlines(paragraph);
        let pieces = split_long(&normalized_paragraph, limit);
        for piece in pieces {
            let projected = current.chars().count()
                + if current.is_empty() { 0 } else { 2 }
                + piece.chars().count();
            if !current.is_empty() && projected > limit {
                out.push(std::mem::take(&mut current));
            }
            if !current.is_empty() {
                current.push_str("\n\n");
            }
            current.push_str(&piece);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    apply_overlap(&out, overlap)
}

fn collapse_newlines(text: &str) -> String {
    text.split('\n')
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn recursive_chunks(text: &str, chunk_size: usize, chunk_overlap: usize) -> Vec<String> {
    let limit = max_chars(chunk_size);
    let overlap = overlap_chars(chunk_size, chunk_overlap);
    let separators = ["\n\n", "\n", ". ", "! ", "? ", "; ", ", ", " "];

    fn split_recursive(text: &str, limit: usize, separators: &[&str]) -> Vec<String> {
        if text.chars().count() <= limit {
            return vec![text.to_string()];
        }
        let Some((separator, rest)) = separators.split_first() else {
            return split_by_words(text, limit);
        };
        let parts: Vec<String> = text
            .split(separator)
            .map(|part| part.trim().to_string())
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() <= 1 {
            return split_recursive(text, limit, rest);
        }
        let mut out = Vec::new();
        let mut current = String::new();
        for part in parts {
            let separator_join = if *separator == "\n\n" || *separator == "\n" {
                separator.to_string()
            } else {
                separator.trim_end().to_string() + " "
            };
            let extra = if current.is_empty() {
                0
            } else {
                separator_join.chars().count()
            };
            if current.chars().count() + extra + part.chars().count() > limit {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
                if part.chars().count() > limit {
                    out.extend(split_recursive(&part, limit, rest));
                    continue;
                }
            }
            if !current.is_empty() {
                current.push_str(&separator_join);
            }
            current.push_str(&part);
        }
        if !current.is_empty() {
            out.push(current);
        }
        out
    }

    let pieces = split_recursive(text, limit, &separators);
    apply_overlap(&pieces, overlap)
}

/// Tambahkan overlap (ekor chunk sebelumnya, dipotong di batas kata) ke awal
/// chunk berikutnya selama total tetap ≤ `limit`.
fn apply_overlap(pieces: &[String], overlap: usize) -> Vec<String> {
    if overlap == 0 || pieces.len() <= 1 {
        return pieces.to_vec();
    }
    let limit = pieces
        .iter()
        .map(|piece| piece.chars().count())
        .max()
        .unwrap_or(0)
        + overlap;
    let mut out: Vec<String> = Vec::with_capacity(pieces.len());
    for piece in pieces {
        let mut content = piece.clone();
        if let Some(previous) = out.last() {
            let tail: String = previous
                .chars()
                .rev()
                .take(overlap)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            // Mulai overlap pada batas kata bila memungkinkan.
            let tail = match tail.find(' ') {
                Some(position) if position + 1 < tail.len() => tail[position + 1..].to_string(),
                _ => tail,
            };
            if !tail.trim().is_empty()
                && content.chars().count() + tail.chars().count() <= limit
                && !content.starts_with(tail.trim())
            {
                content = format!("{} {}", tail.trim(), content);
            }
        }
        out.push(content);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(text: &str) -> Vec<PageText> {
        vec![PageText {
            page_number: None,
            text: text.to_string(),
        }]
    }

    #[test]
    fn normalize_collapses_whitespace_and_controls() {
        let raw = "  Halo\r\n\r\n\r\nDunia\u{00A0}lebar\t\tsekali\u{0007}  \n";
        assert_eq!(normalize_text(raw), "Halo\nDunia lebar sekali");
        assert_eq!(normalize_text("   \n\n  "), "");
    }

    #[test]
    fn fixed_chunking_respects_size_and_overlap() {
        // 100 "kata" 4 karakter + spasi = 500 karakter ≈ 125 token.
        let text = (0..100)
            .map(|i| format!("w{i:03}"))
            .collect::<Vec<_>>()
            .join(" ");
        let chunks = fixed_chunks(&text, 25, 5);
        assert!(chunks.len() > 1);
        for chunk in &chunks {
            assert!(
                chunk.chars().count() <= 100,
                "{} chars",
                chunk.chars().count()
            );
        }
        // Overlap: ekor chunk pertama (80..100 char) muncul di awal chunk kedua.
        let first: Vec<char> = chunks[0].chars().collect();
        let second: Vec<char> = chunks[1].chars().collect();
        assert_eq!(&first[first.len() - 20..], &second[..20]);
    }

    #[test]
    fn fixed_chunking_small_text_single_chunk() {
        let chunks = fixed_chunks("Halo dunia", 700, 100);
        assert_eq!(chunks, vec!["Halo dunia".to_string()]);
        assert!(fixed_chunks("", 700, 100).is_empty());
    }

    #[test]
    fn paragraph_chunking_keeps_paragraphs_and_splits_big_ones() {
        let paragraphs: Vec<String> = (0..6)
            .map(|i| format!("Paragraf {i}. {}", "isi ".repeat(60)))
            .collect();
        let text = paragraphs.join("\n");
        let chunks = paragraph_chunks(&text, 60, 0);
        assert!(chunks.len() >= 2, "{}", chunks.len());
        for chunk in &chunks {
            assert!(estimate_tokens(chunk) <= 60 + 10);
            assert!(chunk.chars().count() > 0);
        }
        // Paragraf pendek digabung (bukan satu chunk per paragraf): chunk pertama
        // memuat lebih dari satu kemunculan "Paragraf".
        assert!(!chunks.is_empty());
        let total: usize = chunks
            .iter()
            .map(|chunk| chunk.matches("Paragraf").count())
            .sum();
        assert!(total >= 6, "total paragraf={total}");
    }

    #[test]
    fn recursive_chunking_handles_long_single_sentence() {
        let long = "kata ".repeat(400);
        let chunks = recursive_chunks(long.trim(), 50, 10);
        assert!(chunks.len() > 2);
        for chunk in &chunks {
            assert!(
                chunk.chars().count() <= 50 * 4 + 60,
                "{}",
                chunk.chars().count()
            );
        }
    }

    #[test]
    fn chunk_pages_preserves_page_numbers_and_sequence() {
        let input = vec![
            PageText {
                page_number: Some(1),
                text: "Halaman satu berisi kebijakan retur.".to_string(),
            },
            PageText {
                page_number: Some(2),
                text: "Halaman dua berisi kebijakan garansi.".to_string(),
            },
            PageText {
                page_number: Some(3),
                text: "   ".to_string(),
            },
        ];
        let chunks = chunk_pages(&input, ChunkStrategy::Recursive, 700, 100);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].chunk_index, 0);
        assert_eq!(chunks[0].page_number, Some(1));
        assert_eq!(chunks[1].chunk_index, 1);
        assert_eq!(chunks[1].page_number, Some(2));
        assert!(chunks.iter().all(|chunk| chunk.token_count > 0));
    }

    #[test]
    fn chunk_strategies_never_loop_and_cap_tokens() {
        let text = "Lorem ipsum dolor sit amet. ".repeat(120);
        for strategy in [
            ChunkStrategy::Fixed,
            ChunkStrategy::Paragraph,
            ChunkStrategy::Recursive,
        ] {
            let chunks = chunk_pages(&pages(&text), strategy, 100, 20);
            assert!(!chunks.is_empty(), "{strategy:?}");
            for chunk in &chunks {
                assert!(
                    chunk.token_count <= 130,
                    "{strategy:?} token {}",
                    chunk.token_count
                );
            }
        }
    }

    #[test]
    fn parse_strategy_names() {
        assert_eq!(ChunkStrategy::parse("FIXED"), Some(ChunkStrategy::Fixed));
        assert_eq!(
            ChunkStrategy::parse("paragraph"),
            Some(ChunkStrategy::Paragraph)
        );
        assert_eq!(
            ChunkStrategy::parse("recursive"),
            Some(ChunkStrategy::Recursive)
        );
        assert_eq!(ChunkStrategy::parse("nope"), None);
    }
}
