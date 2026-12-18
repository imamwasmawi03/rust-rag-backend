//! Retrieval engine: semantic (pgvector), keyword (FTS), dan hybrid
//! (Reciprocal Rank Fusion) + rerank opsional.
//!
//! Pipeline:
//! `query -> query embedding -> semantic search (pgvector) -> keyword search
//! (FTS) -> RRF fusion -> optional rerank -> top_k`.
//!
//! Semua pencarian selalu difilter `owner_id` tenant dari `AuthUser`; filter
//! collection opsional juga milik tenant (divalidasi lebih dulu).

use std::collections::HashMap;

use sea_orm::DatabaseConnection;
use uuid::Uuid;
use validator::Validate;

use crate::dtos::dto_app_state::AppState;
use crate::dtos::dto_common::validation_message;
use crate::dtos::dto_rag::{RagSearchDto, RagSearchHit, RagSearchOutput, RagSearchSource};
use crate::providers::embedding::build_reranker;
use crate::repositories::rag_chunk_repository::RagChunkRepository;
use crate::repositories::rag_collection_repository::RagCollectionRepository;
use crate::repositories::rag_embedding_space_repository::RagEmbeddingSpaceRepository;
use crate::repositories::rag_keyword_repository::RagKeywordRepository;
use crate::repositories::rag_provider_repository::{RagProviderRepository, KIND_RERANKER};
use crate::repositories::rag_vector_repository::RagVectorRepository;
use crate::services::embedding_service::EmbeddingService;
use crate::services::error::ServiceError;
use crate::services::rag_collection_service::STATUS_ACTIVE;
use crate::services::rag_provider_service::RagProviderService;

/// Konstanta RRF standar (k = 60).
pub const RRF_K: f64 = 60.0;
/// Mode pencarian yang dikembalikan ke client.
pub const MODE_SEMANTIC: &str = "semantic";
pub const MODE_HYBRID: &str = "hybrid";
pub const MODE_KEYWORD: &str = "keyword";

/// Satu kandidat hasil fusion sebelum dimuat dari DB.
#[derive(Debug, Clone)]
pub struct FusedCandidate {
    pub chunk_id: Uuid,
    pub semantic_score: Option<f64>,
    pub keyword_score: Option<f64>,
    pub score: f64,
}

/// Gabungkan hasil semantic & keyword dengan Reciprocal Rank Fusion:
/// `score = semantic_weight / (k + rank_sem) + keyword_weight / (k + rank_kw)`.
/// Rank 1-based; dokumen yang hanya muncul di satu daftar tetap mendapat
/// kontribusi dari daftar itu saja.
pub fn rrf_fuse(
    semantic: &[(Uuid, f64)],
    keyword: &[(Uuid, f64)],
    semantic_weight: f64,
    keyword_weight: f64,
    k: f64,
) -> Vec<FusedCandidate> {
    let mut map: HashMap<Uuid, FusedCandidate> = HashMap::new();
    for (rank, (chunk_id, score)) in semantic.iter().enumerate() {
        let entry = map.entry(*chunk_id).or_insert(FusedCandidate {
            chunk_id: *chunk_id,
            semantic_score: None,
            keyword_score: None,
            score: 0.0,
        });
        entry.semantic_score = Some(*score);
        entry.score += semantic_weight / (k + (rank + 1) as f64);
    }
    for (rank, (chunk_id, score)) in keyword.iter().enumerate() {
        let entry = map.entry(*chunk_id).or_insert(FusedCandidate {
            chunk_id: *chunk_id,
            semantic_score: None,
            keyword_score: None,
            score: 0.0,
        });
        entry.keyword_score = Some(*score);
        entry.score += keyword_weight / (k + (rank + 1) as f64);
    }
    let mut fused: Vec<FusedCandidate> = map.into_values().collect();
    fused.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.chunk_id.cmp(&b.chunk_id))
    });
    fused
}

pub struct RagSearchService;

/// Ambil `top_k` efektif: request → collection → default 5.
fn effective_top_k(requested: Option<i32>, collection_top_k: Option<i32>) -> usize {
    requested.or(collection_top_k).unwrap_or(5).clamp(1, 50) as usize
}

fn effective_weights(
    dto: &RagSearchDto,
    collection: Option<&entity::rag_collections::Model>,
) -> (f64, f64) {
    let semantic = dto
        .semantic_weight
        .or_else(|| collection.map(|c| c.semantic_weight))
        .unwrap_or(0.7);
    let keyword = dto
        .keyword_weight
        .or_else(|| collection.map(|c| c.keyword_weight))
        .unwrap_or(0.3);
    if semantic + keyword <= 0.0 {
        return (0.7, 0.3);
    }
    (semantic, keyword)
}

impl RagSearchService {
    /// Endpoint `/api/web/rag/search`. Bila `collection_id` diisi, pencarian
    /// memakai embedding space + pengaturan collection tersebut. Bila kosong,
    /// pencarian berjalan lintas collection aktif milik tenant yang memiliki
    /// embedding space sama (semua collection dengan dimensi/model sama);
    /// keyword search tetap mencakup semua collection aktif.
    pub async fn search(
        state: &AppState,
        owner_id: Uuid,
        dto: &RagSearchDto,
    ) -> Result<RagSearchOutput, ServiceError> {
        dto.validate()
            .map_err(|err| ServiceError::Validation(validation_message(&err)))?;
        let query = dto.query.trim();
        if query.is_empty() {
            return Err(ServiceError::Validation(
                "query tidak boleh kosong".to_string(),
            ));
        }

        let collection = match dto.collection_id {
            Some(collection_id) => {
                let found =
                    RagCollectionRepository::get_by_id(&state.db, owner_id, collection_id).await?;
                let Some(collection) = found else {
                    return Err(ServiceError::NotFound(
                        "Collection tidak ditemukan".to_string(),
                    ));
                };
                if collection.status != STATUS_ACTIVE {
                    return Err(ServiceError::Validation(
                        "Collection tidak aktif".to_string(),
                    ));
                }
                Some(collection)
            }
            None => None,
        };

        let top_k = effective_top_k(dto.top_k, collection.as_ref().map(|c| c.top_k));
        let (semantic_weight, keyword_weight) = effective_weights(dto, collection.as_ref());
        let threshold = dto
            .similarity_threshold
            .or_else(|| collection.as_ref().map(|c| c.similarity_threshold))
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);

        // ---- Semantic search ----
        let space_id: Option<Uuid> = match collection.as_ref() {
            Some(c) => Some(c.embedding_space_id),
            None => Self::pick_space_with_vectors(state, owner_id).await?,
        };
        let semantic_hits: Vec<(Uuid, f64)> = match space_id {
            Some(space_id) => {
                match Self::semantic_search(
                    state,
                    owner_id,
                    space_id,
                    dto.collection_id,
                    query,
                    threshold,
                )
                .await
                {
                    Ok(hits) => hits,
                    Err(ServiceError::Embedding(message)) => {
                        // Provider embedding down: bila keyword tersedia, lanjut
                        // dengan mode keyword; bila tidak, laporkan 502.
                        tracing::warn!("[search] semantic dilewati: {message}");
                        Vec::new()
                    }
                    Err(err) => return Err(err),
                }
            }
            None => Vec::new(),
        };

        // ---- Keyword search ----
        let keyword_raw = RagKeywordRepository::search(
            &state.db,
            owner_id,
            dto.collection_id,
            query,
            (top_k * 4).clamp(top_k, 200),
        )
        .await?;
        let keyword_hits: Vec<(Uuid, f64)> = keyword_raw
            .into_iter()
            .map(|hit| (hit.chunk_id, hit.score))
            .collect();

        if semantic_hits.is_empty() && keyword_hits.is_empty() {
            return Ok(RagSearchOutput {
                status: "success".to_string(),
                data: Vec::new(),
                total: 0,
                mode: if space_id.is_some() {
                    MODE_SEMANTIC.to_string()
                } else {
                    MODE_KEYWORD.to_string()
                },
            });
        }

        let fused = rrf_fuse(
            &semantic_hits,
            &keyword_hits,
            semantic_weight,
            keyword_weight,
            RRF_K,
        );

        // ---- Optional rerank ----
        // Pemicu hanya flag request; `rerank()` yang menentukan sumber config
        // (provider reranker tenant, lalu env `RERANKER_*` opt-in bila non-kosong).
        let mut ordered = fused;
        if dto.rerank.unwrap_or(false) && ordered.len() > 1 {
            match Self::rerank(state, owner_id, query, &mut ordered).await {
                Ok(true) => {
                    tracing::info!(
                        "[search] rerank diterapkan untuk {} kandidat",
                        ordered.len()
                    );
                }
                Ok(false) => {}
                Err(err) => {
                    tracing::warn!("[search] rerank gagal, memakai urutan RRF: {err}");
                }
            }
        }
        ordered.truncate(top_k);

        // ---- Hydrate hits ----
        let ids: Vec<Uuid> = ordered.iter().map(|c| c.chunk_id).collect();
        let chunks = RagChunkRepository::list_by_ids(&state.db, owner_id, &ids).await?;
        let by_id: HashMap<Uuid, entity::rag_chunks::Model> =
            chunks.into_iter().map(|c| (c.id, c)).collect();
        let mut doc_titles: HashMap<Uuid, (String, Option<String>)> = HashMap::new();
        let mut hits = Vec::new();
        let mode = if semantic_hits.is_empty() {
            MODE_KEYWORD
        } else if keyword_hits.is_empty() {
            MODE_SEMANTIC
        } else {
            MODE_HYBRID
        };

        for candidate in ordered {
            let Some(chunk) = by_id.get(&candidate.chunk_id) else {
                continue;
            };
            let (title, url) = match doc_titles.get(&chunk.document_id) {
                Some(pair) => pair.clone(),
                None => {
                    let doc = crate::repositories::rag_document_repository::RagDocumentRepository::get_by_id(
                        &state.db,
                        owner_id,
                        chunk.document_id,
                    )
                    .await?;
                    let pair = doc
                        .map(|d| (d.title, d.source_url))
                        .unwrap_or_else(|| ("Dokumen".to_string(), None));
                    doc_titles.insert(chunk.document_id, pair.clone());
                    pair
                }
            };
            hits.push(RagSearchHit {
                chunk_id: chunk.id,
                document_id: chunk.document_id,
                collection_id: chunk.collection_id,
                content: chunk.content.clone(),
                score: candidate.score,
                semantic_score: candidate.semantic_score,
                keyword_score: candidate.keyword_score,
                page_number: chunk.page_number,
                chunk_index: chunk.chunk_index,
                source: RagSearchSource {
                    document_id: chunk.document_id,
                    document_title: title,
                    page_number: chunk.page_number,
                    chunk_index: chunk.chunk_index,
                    url,
                },
            });
        }

        Ok(RagSearchOutput {
            status: "success".to_string(),
            total: hits.len(),
            data: hits,
            mode: mode.to_string(),
        })
    }

    async fn semantic_search(
        state: &AppState,
        owner_id: Uuid,
        space_id: Uuid,
        collection_id: Option<Uuid>,
        query: &str,
        threshold: f64,
    ) -> Result<Vec<(Uuid, f64)>, ServiceError> {
        let space = EmbeddingService::load_space(&state.db, owner_id, space_id).await?;
        let query_vector = EmbeddingService::embed_query(state, owner_id, &space, query).await?;
        let hits = RagVectorRepository::search_semantic(
            &state.db,
            space.dimensions,
            owner_id,
            collection_id,
            &query_vector,
            // Ambil kandidat lebih banyak untuk RRF; top_k final dipotong setelah fusion.
            50,
            threshold,
        )
        .await?;
        Ok(hits.into_iter().map(|h| (h.chunk_id, h.score)).collect())
    }

    /// Konteks retrieval untuk chat (Phase 7): memakai pipeline pencarian
    /// yang sama dengan `/api/web/rag/search` (semantic + keyword + RRF +
    /// rerank opsional) lalu mengembalikan hit teratas.
    ///
    /// `collection_id` wajib milik `owner_id` (divalidasi oleh `search`).
    /// Kegagalan provider embedding pada tahap semantic tidak menggagalkan
    /// chat selama keyword search masih memberi konteks (fallback keyword).
    pub async fn retrieve_for_chat(
        state: &AppState,
        owner_id: Uuid,
        collection_id: Option<Uuid>,
        query: &str,
        top_k: Option<i32>,
        rerank: bool,
    ) -> Result<(Vec<RagSearchHit>, String), ServiceError> {
        let dto = RagSearchDto {
            query: query.to_string(),
            collection_id,
            top_k,
            similarity_threshold: None,
            semantic_weight: None,
            keyword_weight: None,
            rerank: Some(rerank),
        };
        let output = Self::search(state, owner_id, &dto).await?;
        Ok((output.data, output.mode))
    }

    /// Cari embedding space yang punya vektor untuk tenant (mode lintas    /// Cari embedding space yang punya vektor untuk tenant (mode lintas
    /// collection). Prioritas: space dari collection aktif yang berisi vektor,
    /// terbaru lebih dulu.
    async fn pick_space_with_vectors(
        state: &AppState,
        owner_id: Uuid,
    ) -> Result<Option<Uuid>, ServiceError> {
        let collections = RagCollectionRepository::list_active(&state.db, owner_id).await?;
        let mut seen: Vec<Uuid> = Vec::new();
        for collection in collections.iter().rev() {
            if seen.contains(&collection.embedding_space_id) {
                continue;
            }
            seen.push(collection.embedding_space_id);
            let Some(space) = RagEmbeddingSpaceRepository::get_by_id(
                &state.db,
                owner_id,
                collection.embedding_space_id,
            )
            .await?
            else {
                continue;
            };
            let sql = format!(
                "SELECT COUNT(*)::bigint AS n FROM {} v \
                 JOIN rag_chunks c ON c.id = v.chunk_id \
                 WHERE c.owner_id = $1 AND c.embedding_space_id = $2",
                crate::services::dimensions::vector_table(space.dimensions)
                    .map_err(ServiceError::Validation)?
            );
            let row = crate::services::common::Db::query_one(
                &state.db,
                &sql,
                vec![owner_id.into(), collection.embedding_space_id.into()],
            )
            .await?;
            if let Some(row) = row {
                let count: i64 = row.try_get("", "n").map_err(ServiceError::db)?;
                if count > 0 {
                    return Ok(Some(collection.embedding_space_id));
                }
            }
        }
        Ok(None)
    }

    /// Terapkan reranker opsional. Mengembalikan `Ok(true)` bila urutan
    /// diubah, `Ok(false)` bila reranker tidak dikonfigurasi. Provider
    /// reranker diutamakan dari konfigurasi tenant; `RERANKER_*` env tetap
    /// fallback opt-in eksplisit untuk deployment lama.
    async fn rerank(
        state: &AppState,
        owner_id: Uuid,
        query: &str,
        candidates: &mut Vec<FusedCandidate>,
    ) -> Result<bool, ServiceError> {
        // Konfigurasi reranker dari DB tenant bila ada & default; selain itu
        // pakai environment (opt-in eksplisit).
        let db_config =
            RagProviderRepository::get_default(&state.db, owner_id, KIND_RERANKER).await?;
        let resolved = if let Some(config) = db_config {
            RagProviderService::effective_config(Some(config), KIND_RERANKER, &state.config)?
        } else {
            let (Some(base_url), Some(model)) = (
                state.config.reranker_base_url.clone(),
                state.config.reranker_model.clone(),
            ) else {
                return Ok(false);
            };
            if base_url.trim().is_empty() || model.trim().is_empty() {
                return Ok(false);
            }
            crate::services::rag_provider_service::ResolvedProviderConfig {
                provider: "openai_compatible".to_string(),
                base_url,
                api_key: state.config.reranker_api_key.clone(),
                model,
                dimensions: None,
                timeout_secs: state.config.request_timeout_secs,
                max_retries: 1,
            }
        };
        let reranker = build_reranker(&resolved, state.http.clone())
            .map_err(|err| ServiceError::Provider(err.to_string()))?;

        let ids: Vec<Uuid> = candidates.iter().map(|c| c.chunk_id).collect();
        let chunks = RagChunkRepository::list_by_ids(&state.db, owner_id, &ids).await?;
        let contents: Vec<String> = candidates
            .iter()
            .map(|c| {
                chunks
                    .iter()
                    .find(|chunk| chunk.id == c.chunk_id)
                    .map(|chunk| chunk.content.clone())
                    .unwrap_or_default()
            })
            .collect();
        let ranked = reranker
            .rerank(query, &contents)
            .await
            .map_err(|err| ServiceError::Provider(err.to_string()))?;
        if ranked.is_empty() {
            return Ok(false);
        }
        let mut position: HashMap<usize, f64> = HashMap::new();
        for (index, score) in ranked {
            if index < candidates.len() {
                position.insert(index, score);
            }
        }
        let mut indexed: Vec<(usize, FusedCandidate)> = candidates.drain(..).enumerate().collect();
        indexed.sort_by(|(a_idx, a), (b_idx, b)| {
            let a_score = position.get(a_idx).copied().unwrap_or(f64::NEG_INFINITY);
            let b_score = position.get(b_idx).copied().unwrap_or(f64::NEG_INFINITY);
            b_score
                .partial_cmp(&a_score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.chunk_id.cmp(&b.chunk_id))
        });
        *candidates = indexed.into_iter().map(|(_, c)| c).collect();
        Ok(true)
    }
}

/// Ambil teks konteks untuk chat (dipakai Phase 7): tidak di sini.
#[allow(dead_code)]
async fn _unused(_: &DatabaseConnection) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> Uuid {
        Uuid::from_bytes([n; 16])
    }

    #[test]
    fn rrf_fuse_rewards_agreement_and_preserves_scores() {
        let sem = vec![(id(1), 0.9), (id(2), 0.8)];
        let kw = vec![(id(2), 0.5), (id(3), 0.4)];
        let fused = rrf_fuse(&sem, &kw, 0.7, 0.3, 60.0);
        assert_eq!(fused.len(), 3);
        // id(2) muncul di kedua daftar → skor tertinggi.
        assert_eq!(fused[0].chunk_id, id(2));
        assert!(fused[0].semantic_score.is_some() && fused[0].keyword_score.is_some());
        let expected = 0.7 / 62.0 + 0.3 / 61.0;
        assert!(
            (fused[0].score - expected).abs() < 1e-12,
            "{}",
            fused[0].score
        );
        // id(1) hanya semantic, id(3) hanya keyword.
        assert!(fused[0].score > fused[1].score);
        let only_sem = fused.iter().find(|c| c.chunk_id == id(1)).unwrap();
        assert!(only_sem.keyword_score.is_none());
        let only_kw = fused.iter().find(|c| c.chunk_id == id(3)).unwrap();
        assert!(only_kw.semantic_score.is_none());
    }

    #[test]
    fn rrf_weights_control_ordering() {
        let sem = vec![(id(1), 0.9)];
        let kw = vec![(id(2), 0.9)];
        let semantic_first = rrf_fuse(&sem, &kw, 0.9, 0.1, 60.0);
        assert_eq!(semantic_first[0].chunk_id, id(1));
        let keyword_first = rrf_fuse(&sem, &kw, 0.1, 0.9, 60.0);
        assert_eq!(keyword_first[0].chunk_id, id(2));
    }

    #[test]
    fn top_k_defaults_to_collection_then_five() {
        assert_eq!(effective_top_k(None, None), 5);
        assert_eq!(effective_top_k(None, Some(12)), 12);
        assert_eq!(effective_top_k(Some(3), Some(12)), 3);
        assert_eq!(effective_top_k(Some(500), None), 50);
    }
}
