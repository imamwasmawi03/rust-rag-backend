use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

/// Response standar operasi non-paginated.
#[derive(Debug, Serialize, ToSchema)]
pub struct ResponseOutput {
    pub status: String,
    pub message: String,
}

impl ResponseOutput {
    pub fn success(message: impl Into<String>) -> Self {
        Self {
            status: "success".to_string(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PaginationMeta {
    pub current_page: usize,
    pub page_size: usize,
    pub total_items: usize,
    pub total_pages: usize,
}

impl PaginationMeta {
    pub fn new(current_page: usize, page_size: usize, total_items: usize) -> Self {
        let total_pages = if page_size == 0 {
            0
        } else {
            total_items.div_ceil(page_size)
        };
        Self {
            current_page,
            page_size,
            total_items,
            total_pages,
        }
    }
}

/// Query parameter pagination standar.
#[derive(Debug, Clone, Serialize, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct QueryParams {
    /// Halaman (mulai 1).
    pub page: Option<usize>,
    /// Jumlah item per halaman (1..=100).
    pub page_size: Option<usize>,
    pub search: Option<String>,
    pub status: Option<String>,
}

impl QueryParams {
    pub fn page(&self) -> usize {
        self.page.unwrap_or(1).max(1)
    }

    pub fn page_size(&self) -> usize {
        self.page_size.unwrap_or(20).clamp(1, 100)
    }

    /// Offset 0-based untuk query `offset`.
    pub fn offset(&self) -> u64 {
        ((self.page() - 1) * self.page_size()) as u64
    }
}

/// Pembersihan pesan error validasi agar tidak membocorkan struktur internal.
pub fn validation_message(err: &validator::ValidationErrors) -> String {
    let mut messages = Vec::new();
    for (field, kind) in err.errors() {
        if let validator::ValidationErrorsKind::Field(errors) = kind {
            for error in errors {
                let detail = error
                    .message
                    .as_ref()
                    .map(|message| message.to_string())
                    .unwrap_or_else(|| error.code.to_string());
                messages.push(format!("{field}: {detail}"));
            }
        }
    }
    if messages.is_empty() {
        "data tidak valid".to_string()
    } else {
        messages.join("; ")
    }
}
