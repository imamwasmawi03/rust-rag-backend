# IMPLEMENTATION PLAN — MULTI-TENANT RAG ENGINE (GREENFIELD)

Status: **Phase 1 selesai — menunggu approval Phase 2**
Referensi standar: `GUIDE.MD`
Referensi konvensi kode: `D:\apps imam\apps_pos\backend_pos_rust` (Trixora POS API, dibaca saja, tidak diubah)

---

## 1. Temuan Phase 1

### 1.1 Environment
| Item | Hasil |
|---|---|
| Rust | `cargo 1.100.1` / `rustc 1.100.1` (edition 2021 OK) |
| Docker | `29.10.1`, Compose `v5.8.1` |
| PostgreSQL lokal | Native service di `127.0.0.1:5432` (PID 5356) → **port bentrok**, proyek baru pakai `5433` |
| Ollama | Tidak berjalan (`127.0.0.1:11434` unreachable) → provider local diuji via mock, integrasi nyata opsional |
| Direktori kerja | `D:\apps imam\RAG` hanya berisi `GUIDE.MD` → greenfield |

### 1.2 Konvensi repo referensi yang akan diadopsi
- Axum **0.8**, SeaORM **2.0** (`sqlx-postgres`, `runtime-tokio-rustls`), Utoipa 5 + `utoipa-axum`.
- Workspace 3 crate: root app + `entity` + `migration`; migrasi didaftarkan manual di `migration/src/lib.rs`.
- `AppState { db: DatabaseConnection, redis, ... }`, di-clone ke handler via `State<AppState>`.
- Error middleware `APIError { status_code, message, error_code }` → body `{status:"error", message, error_code}`.
- Role guard per-route: `middleware::from_fn(role_guard(vec!["OWNER"]))`.
- Handler: `#[utoipa::path]` + `AuthUser` extractor + `State` + `Json`/`Path`/`Query`, map error via `to_app_error()`.
- Response DTO: `ResponseOutput`, `ResponseUpdateOutput`, `PaginatedOutput { status, data, pagination }`, `PaginationMeta { current_page, page_size, total_items, total_pages }`.
- Repository: struct tanpa state, `async fn(..., db: &DatabaseConnection, ...) -> Result<T, String>`.
- Prefix API: `/api/web/<fitur>`; `security_headers()` + `ConcurrencyLimitLayer` rate limit per router.
- Test integrasi tunggal `tests/test.rs` (HTTP-level), helper `call*`, `unique_suffix`, token JWT di-mint dari `JWT_SECRET`.

### 1.3 Penyimpangan yang disetujui user
| Aturan GUIDE | Kondisi aktual | Keputusan |
|---|---|---|
| Integrasi ke repo Trixora existing | `RAG` kosong | **Greenfield** sesuai pilihan user |
| Reuse entity tenant/user existing | Tidak ada | Definisikan sendiri `users` + model tenancy `owner_id` (meniru `owner_id` Trixora) |
| ApiDoc existing | Tidak ada | Buat `ApiDoc` baru, didaftarkan lengkap |
| `tests/test.rs` existing | Tidak ada | Buat `tests/test.rs` baru sebagai satu-satunya file test integrasi |

---

## 2. Arsitektur Target

### 2.1 Struktur workspace
```
D:\apps imam\RAG
├── Cargo.toml                 # workspace: ".", "entity", "migration"
├── src/
│   ├── main.rs                # bootstrap: config, db, redis(optional), router, worker
│   ├── lib.rs                 # re-export modul (dipakai test unit)
│   ├── auth.rs                # AuthUser extractor (JWT bearer)
│   ├── config/                # app_config.rs, openapi.rs
│   ├── dtos/                  # dto_app_state.rs, dto_auth.rs, dto_rag.rs, dto_common.rs
│   ├── middlewares/           # api_error.rs, jwt.rs, role.rs, guards.rs
│   ├── helpers/               # security.rs (headers/cors), validate.rs
│   ├── repositories/          # rag_*_repository.rs (6)
│   ├── services/              # rag_*_service.rs (8) + rag_service_error.rs
│   ├── handlers/              # rag_*_handler.rs (6)
│   ├── routes/                # mod.rs, rag_routes.rs, auth_routes.rs
│   ├── providers/             # traits.rs, ollama.rs, openai_compatible.rs, embedding.rs, llm.rs, reranker.rs
│   ├── rag/                   # extraction.rs, chunking.rs, indexing.rs, hybrid_search.rs, reranking.rs, prompt_builder.rs, context_builder.rs
│   ├── workers/               # rag_indexing_worker.rs
│   └── redis/                 # cache.rs (optional, graceful)
├── entity/src/                # entity SeaORM + prelude
├── migration/src/             # migrasi berurutan + lib.rs
├── tests/test.rs              # SATU file test integrasi (22 skenario wajib)
├── docker-compose.yml         # db (pgvector), redis, app, worker, migrate
├── Dockerfile
├── .env.example
└── GUIDE.MD, PLAN.md
```

### 2.2 Request flow
`Router → security_headers → rate limit → role_guard → AuthUser extractor → Handler → Service → Repository/TenantTx → SeaORM → PostgreSQL`

Provider AI hanya dipanggil dari layer service, lewat trait — handler tidak pernah menyentuh HTTP provider.

---

## 3. Model Data & Migrasi

### 3.1 Tabel
| Tabel | Kunci poin |
|---|---|
| `users` | UUID PK, email unik, password_hash (Argon2), role `OWNER`/`SUPER_ADMIN`, status |
| `rag_collections` | `owner_id` (tenant), name, slug unik per owner, chunk config (size/overlap/top_k/weights), embedding_space_id, status |
| `rag_embedding_spaces` | owner_id, provider config ref, model, `dimensions`, distance metric, version, unik `(owner_id, provider_config_id, model, dimensions, version)` |
| `rag_documents` | owner_id, collection_id, source_type, original filename/url, storage path, mime, size, `checksum` unik per (owner, collection), page_count, status enum, error |
| `rag_chunks` | owner_id, document_id, collection_id, embedding_space_id, `chunk_index`, content, token_count, page_number, metadata JSONB, `tsv` generated + GIN |
| `rag_conversations` | owner_id, collection_id nullable, title, provider/model, timestamps |
| `rag_messages` | conversation_id, role (`user`/`assistant`/`system`), content, citations JSONB, token usage |
| `rag_indexing_jobs` | owner_id, document_id, status (`pending`,`processing`,`completed`,`failed`,`retrying`), attempts, max_attempts, `run_after`, `locked_at`, `locked_by`, last_error |
| `rag_provider_configs` | owner_id, kind (`llm`/`embedding`/`reranker`), provider (`ollama`/`openai_compatible`), base_url, model, dimensions nullable, timeout/retry, `api_key_encrypted` (AES-256-GCM), is_default |
| `rag_usage_logs` | owner_id, operation (`embedding`/`chat`/`search`/`rerank`), provider, model, tokens_in/out, vector_count, latency_ms, status |
| `rag_audit_logs` | owner_id, actor_id, action, resource_type/id, ip, metadata JSONB |

Semua PK UUID (`gen_random_uuid()`), FK dengan `ON DELETE CASCADE` sesuai kepemilikan, index tenant-first (`owner_id, ...`), `created_at`/`updated_at` timestamptz.

### 3.2 Strategi dimensi pgvector (tidak hardcode 1536)
- Allowlist dimensi: **384, 768, 1024, 1536** (semua ≤ 2000 → aman untuk index HNSW).
  - Catatan Phase 2: pgvector menolak index HNSW untuk vektor > 2000 dimensi, jadi 2048 dikeluarkan dari allowlist. Model 3072 dimensi (mis. `text-embedding-3-large`) tidak didukung pada desain ini; alternatifnya `halfvec` — dicatat sebagai future work.
- Tabel vektor terpisah per dimensi: `rag_chunk_vectors_384/768/1024/1536`
  - `chunk_id uuid PK REFERENCES rag_chunks(id) ON DELETE CASCADE`, `embedding vector(N) NOT NULL`, `created_at`.
  - Index HNSW `vector_cosine_ops` per tabel.
- `rag_embedding_spaces.dimensions` divalidasi ke allowlist; pencarian memilih tabel berdasarkan dimensi space, dan **menolak query bila dimensi query ≠ dimensi space** (error `EmbeddingDimensionMismatch`, 422).
- Ganti model/dimensi = buat embedding space baru + reindex; tidak pernah mencampur vektor beda dimensi/model.
- Semua query pgvector = SQL parameterized (`$1..$n`), nama tabel berasal dari allowlist statis (bukan input user).

### 3.3 FTS
`rag_chunks.tsv tsvector GENERATED ALWAYS AS (to_tsvector('simple', coalesce(content,''))) STORED` + GIN. Config `simple` (tanpa stemming) karena konten campuran ID/EN.

### 3.4 RLS (Phase 9)
- Policy pada tabel RAG: `owner_id = current_setting('app.tenant_id')::uuid` (SUPER_ADMIN via `app.is_super_admin='on'` bypass policy).
- Repo RAG dieksekusi dalam satu transaksi per request dengan `SET LOCAL app.tenant_id/app.is_super_admin`; layer kode tetap memfilter `owner_id` (defense in depth).
- Bila terbukti mengganggu operasi non-RAG, RLS diaktifkan hanya untuk tabel `rag_*`.

---

## 4. API (prefix `/api/web/rag`)

| Metode | Path | Role |
|---|---|---|
| POST/GET | `/collections` | OWNER |
| GET/PATCH/DELETE | `/collections/{id}` | OWNER |
| POST | `/documents/upload` (multipart) | OWNER |
| POST | `/documents/url` | OWNER |
| GET | `/documents`, `/documents/{id}` | OWNER |
| DELETE | `/documents/{id}` | OWNER |
| POST | `/documents/{id}/reindex` | OWNER |
| POST | `/search`, `/search/hybrid` | OWNER |
| POST | `/chat`, `/chat/stream` | OWNER |
| GET/DELETE | `/conversations`, `/conversations/{id}`, `/conversations/{id}/messages` | OWNER |
| GET | `/providers`, `/providers/health` | OWNER |
| POST | `/providers/test` | OWNER |
| GET | `/usage`, `/usage/summary` | OWNER |
| POST | `/auth/register`, `/auth/login` | publik |

Status code mengikuti GUIDE §16. SUPER_ADMIN tidak mendapat akses lintas-tenant ke konten; hanya konfigurasi platform/health.

---

## 5. Keamanan
- Auth: JWT HS256 (`JWT_SECRET`), `AuthUser` memuat user dari DB tiap request; guard `OWNER`/`SUPER_ADMIN`.
- Tenant: `owner_id` **selalu** dari `AuthUser`, tidak pernah dari body/query; path id diverifikasi kepemilikan (404 bila bukan milik tenant, bukan 403 → hindari kebocoran eksistensi).
- Validasi input: `validator` + batas ukuran upload (default 25 MB), allowlist MIME + ekstensi, cek magic bytes untuk PDF/ZIP.
- SSRF: allowlist skema http/https, blokir IP privat/loopback/link-local, resolusi DNS divalidasi tiap hop, redirect maks 3, timeout 15s, `Content-Length`/stream cap.
- Prompt injection: dokumen dibungkus delimiter + instruksi sistem eksplisit; tidak pernah menjalankan instruksi dari konteks.
- Secret: API key provider dienkripsi AES-256-GCM (`APP_ENCRYPTION_KEY` base64-32B), tidak pernah dikembalikan di response/log.
- Rate limit: `ConcurrencyLimitLayer` per router; Redis opsional untuk rate limit terdistribusi.
- Audit log untuk operasi mutasi + akses chat.

## 6. Provider
- `LLMProvider`: `generate`, `generate_stream`, `model_name`, `provider_name`, `health_check`.
- `EmbeddingProvider`: `embed_text`, `embed_batch`, `dimensions`, `model_name`, `provider_name`.
- Implementasi: `ollama.rs` (`/api/generate`, `/api/embed`), `openai_compatible.rs` (`/v1/chat/completions`, `/v1/embeddings`).
- Timeout/retry/batch dari `rag_provider_configs`; fallback hanya bila dikonfigurasi eksplisit; error dipetakan ke `ProviderError` (502/503).
- Streaming: SSE (`text/event-stream`) untuk `/chat/stream`.

## 7. Ingestion & Worker
- Format: PDF, DOCX, TXT, MD, HTML, CSV, JSON, URL. PDF via `pdf-extract`, DOCX via `zip`+`quick-xml`, HTML via `scraper`.
- Alur: upload → validasi ukuran/MIME/ekstensi → simpan file (storage/{tenant}/{doc}) → checksum → job `pending` → worker ekstraksi → normalisasi → chunking → embedding batch → simpan vektor → `indexed`/`failed`.
- Worker: polling `FOR UPDATE SKIP LOCKED`, `locked_at` + `locked_by`, backoff eksponensial, `max_attempts`, graceful shutdown via `CancellationToken`, update status dokumen, idempoten (hapus vektor lama sebelum tulis ulang).
- Chunking: fixed / paragraph / recursive, default 700 token, overlap 100, disimpan per collection.

## 8. Retrieval
Semantic (pgvector cosine) + Keyword (FTS `ts_rank`) → RRF (`1/(60+rank)`, bobot configurable) → rerank opsional → top_k → context builder dengan citation `[doc:filename#page:chunk]`.

## 9. Konfigurasi & Docker
| Env | Default |
|---|---|
| `DATABASE_URL` | `postgres://rag:rag@127.0.0.1:5433/rag_db` |
| `APP_PORT` | `3040` |
| `JWT_SECRET` | wajib |
| `APP_ENCRYPTION_KEY` | wajib (base64 32 byte) |
| `REDIS_URL` | kosong = cache/rate limit lokal |
| `STORAGE_DIR` | `./storage` |
| `RAG_UPLOAD_MAX_BYTES` | `26214400` |
| `OLLAMA_BASE_URL` / `OLLAMA_EMBED_MODEL` / `OLLAMA_LLM_MODEL` | `http://127.0.0.1:11434`, `nomic-embed-text`, `llama3.1` |
| `OPENAI_BASE_URL` / `OPENAI_API_KEY` | opsional |

Docker: `pgvector/pgvector:pg17` di host `5433`, redis `6380`, app `3040`, service `migrate` (one-shot), worker sebagai proses terpisah (`WORKER_ONLY=true`), semua tanpa publish DB/Redis.

---

## 10. Rencana Fase & Kriteria Lulus

| Fase | Deliverable | Kriteria |
|---|---|---|
| **1 (SELESAI)** | Inspeksi + plan ini | Disetujui user |
| 2 | Workspace scaffold, config, AppState, auth JWT, error, health, migrasi 11 tabel + pgvector, entity, `cargo check` | `cargo check` pass; migrasi naik/turun bersih di DB kosong |
| 3 | DTO + repository + service collection/document/tenant | `cargo check`; query tenant-scoped |
| 4 | Provider traits + Ollama + OpenAI-compatible + enkripsi secret | `cargo check`; unit test mapping error |
| 5 | Extraction + chunking + ingestion + job + worker | `cargo check`; unit test chunking |
| 6 | Embedding service + pgvector store/search | `cargo check`; test dimensi mismatch |
| 7 | Semantic + keyword + hybrid RRF + rerank | `cargo check`; unit test RRF |
| 8 | Prompt builder + context builder + chat + SSE + conversation | `cargo check`; unit test prompt anti-injection |
| 9 | Handler + routes + role guard + ApiDoc + RLS | `cargo clippy` bersih; swagger memuat semua path |
| 10 | `tests/test.rs` (22 skenario), Docker, dokumentasi deploy | `cargo fmt --check`, `cargo clippy`, `cargo test --test test` pass |

Setelah tiap fase: `cargo fmt` → `cargo check` → test relevan → laporan file berubah.

---

## 11. Risiko & Catatan
1. **PDF/DOCX extraction** adalah titik rapuh (crate PDF bisa panic pada file rusak) → ekstraksi dijalankan di `spawn_blocking` + `catch_unwind`, kegagalan = job `failed`, bukan crash server.
2. **pgvector allowlist** membatasi model non-standar; dimensi di luar allowlist ditolak dengan pesan jelas (bisa diperluas lewat migrasi).
3. **Ollama tidak tersedia** di mesin ini → verifikasi end-to-end provider lokal memakai mock HTTP (wiremock) + instruksi uji manual.
4. **RLS + connection pool**: `SET LOCAL` hanya valid dalam transaksi; repo RAG akan memakai transaksi per-request. Bila performa jadi masalah, RLS bisa dimatikan tanpa mengubah layer kode.
5. Test integrasi memerlukan server + DB berjalan (pola repo referensi), bukan in-memory.

---

## 12. Approval yang dibutuhkan
1. Setujui arsitektur & tabel di atas (terutama tenancy `owner_id` dan strategi dimensi allowlist).
2. Setujui greenfield + prefix `/api/web/rag` + port dev (app `3040`, DB `5433`).
3. Setujui masuk **Phase 2** (scaffold + migrasi + entity).
