use chrono::{Duration, Utc};

use crate::auth::AuthUser;
use crate::dtos::dto_app_state::AppState;
use crate::dtos::dto_common::PaginationMeta;
use crate::dtos::dto_rag::{RagUsageOperationSummary, RagUsageOutput, RagUsageSummaryOutput};
use crate::repositories::rag_usage_repository::{NewUsageLog, RagUsageRepository};
use crate::services::error::ServiceError;

pub struct RagUsageService;

impl RagUsageService {
    pub async fn list(
        state: &AppState,
        user: &AuthUser,
        operation: Option<&str>,
        collection_id: Option<uuid::Uuid>,
        page: usize,
        page_size: usize,
    ) -> Result<(Vec<RagUsageOutput>, PaginationMeta), ServiceError> {
        let offset = ((page.max(1) - 1) * page_size) as u64;
        let (items, total) = RagUsageRepository::get_usage(
            &state.db,
            user.tenant_id(),
            operation,
            collection_id,
            page_size as u64,
            offset,
        )
        .await?;

        Ok((
            items.into_iter().map(RagUsageOutput::from).collect(),
            PaginationMeta::new(page, page_size, total as usize),
        ))
    }

    pub async fn summary(
        state: &AppState,
        user: &AuthUser,
        days: Option<i64>,
    ) -> Result<RagUsageSummaryOutput, ServiceError> {
        let days = days.unwrap_or(30).clamp(1, 365);
        let until = Utc::now();
        let since = until - Duration::days(days);

        let rows = RagUsageRepository::get_usage_summary(&state.db, user.tenant_id(), since, until)
            .await?;

        let mut summary = RagUsageSummaryOutput {
            from: since,
            to: until,
            total_requests: 0,
            total_prompt_tokens: 0,
            total_completion_tokens: 0,
            total_embedding_tokens: 0,
            total_vector_count: 0,
            avg_latency_ms: 0.0,
            by_operation: Vec::new(),
        };

        let mut weighted_latency = 0.0f64;
        for row in rows {
            summary.total_requests += row.requests;
            summary.total_prompt_tokens += row.prompt_tokens;
            summary.total_completion_tokens += row.completion_tokens;
            summary.total_embedding_tokens += row.embedding_tokens;
            summary.total_vector_count += row.vector_count;
            weighted_latency += row.avg_latency_ms * row.requests as f64;

            summary.by_operation.push(RagUsageOperationSummary {
                operation: row.operation,
                requests: row.requests,
                prompt_tokens: row.prompt_tokens,
                completion_tokens: row.completion_tokens,
                embedding_tokens: row.embedding_tokens,
            });
        }

        if summary.total_requests > 0 {
            summary.avg_latency_ms =
                (weighted_latency / summary.total_requests as f64 * 100.0).round() / 100.0;
        }

        Ok(summary)
    }

    /// Catat usage secara best-effort (tidak menggagalkan request bila gagal).
    pub async fn record(state: &AppState, entry: NewUsageLog) {
        if let Err(err) = RagUsageRepository::record_usage(&state.db, entry).await {
            tracing::error!("[usage] gagal mencatat usage: {}", err);
        }
    }
}
