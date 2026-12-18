# RAG Engine API

Backend **Retrieval-Augmented Generation (RAG)** multi-tenant berbasis **Rust + Axum + SeaORM + PostgreSQL + pgvector**.

Aplikasi ini menyediakan seluruh kebutuhan pipeline RAG dalam satu service:

- Manajemen collection dan dokumen (upload file / ingest URL)
- Ekstraksi teks, chunking, embedding, dan penyimpanan vektor di pgvector
- Pencarian **semantic**, **keyword (full-text search)**, dan **hybrid (RRF)**
- Chat RAG dengan sitasi, riwayat percakapan, dan streaming SSE
- Manajemen provider AI (Ollama / OpenAI-compatible) dengan API key terenkripsi
- Background worker untuk indexing dokumen
- Pencatatan usage dan audit log
- Autentikasi JWT dan isolasi data per tenant

> Dokumentasi deployment produksi ada di [`docs/PRODUCTION.md`](docs/PRODUCTION.md).  
> Arsitektur dan rencana implementasi ada di [`docs/PLAN.md`](docs/PLAN.md).  
> Panduan pengembangan lengkap ada di [`docs/GUIDE.md`](docs/GUIDE.md).

---

## Daftar Isi

1. [Fitur Utama](#1-fitur-utama)
2. [Tech Stack](#2-tech-stack)
3. [Arsitektur](#3-arsitektur)
4. [Struktur Proyek](#4-struktur-proyek)
5. [Kebutuhan Sistem](#5-kebutuhan-sistem)
6. [Konfigurasi Environment](#6-konfigurasi-environment)
7. [Menjalankan Aplikasi](#7-menjalankan-aplikasi)
8. [Autentikasi, Role, dan Multi-Tenancy](#8-autentikasi-role-dan-multi-tenancy)
9. [Konvensi API](#9-konvensi-api)
10. [Referensi Endpoint](#10-referensi-endpoint)
11. [Model Data](#11-model-data)
12. [Pipeline Ingestion Dokumen](#12-pipeline-ingestion-dokumen)
13. [Chunking](#13-chunking)
14. [Embedding dan pgvector](#14-embedding-dan-pgvector)
15. [Retrieval](#15-retrieval)
16. [Chat RAG dan Streaming SSE](#16-chat-rag-dan-streaming-sse)
17. [Provider AI](#17-provider-ai)
18. [Background Worker dan Indexing Job](#18-background-worker-dan-indexing-job)
19. [Usage dan Audit Log](#19-usage-dan-audit-log)
20. [Keamanan](#20-keamanan)
21. [Rate Limit dan Batas Request](#21-rate-limit-dan-batas-request)
22. [Testing](#22-testing)
23. [OpenAPI dan Swagger UI](#23-openapi-dan-swagger-ui)
24. [Deployment Produksi](#24-deployment-produksi)
25. [Batasan dan Catatan Penting](#25-batasan-dan-catatan-penting)

---

## 1. Fitur Utama

| Fitur | Keterangan |
|---|---|
| Multi-tenant | Setiap akun `OWNER` adalah satu tenant. Semua data RAG difilter berdasarkan `owner_id` dari JWT, tidak pernah dari payload. |
| Collection | Grup dokumen dengan pengaturan chunking, embedding space, top-k, threshold, dan bobot hybrid sendiri. |
| Upload dokumen | PDF, DOCX, TXT, Markdown, HTML, CSV, JSON. Validasi ekstensi, MIME, magic bytes, ukuran, dan path traversal. |
| Ingest URL | Mengambil halaman web dengan proteksi SSRF (DNS pinning, blokir IP privat/loopback, redirect terbatas). |
| Ekstraksi teks | PDF per halaman, DOCX, HTML, CSV, JSON, Markdown, dan teks biasa. Dijalankan di `spawn_blocking`. |
| Chunking | Strategi `fixed`, `paragraph`, dan `recursive` dengan ukuran/overlap berbasis perkiraan token. |
| Embedding | Provider Ollama atau OpenAI-compatible. Dimensi 384/768/1024/1536 dengan tabel vektor terpisah per dimensi. |
| Semantic search | Cosine similarity melalui index HNSW pgvector. |
| Keyword search | PostgreSQL Full Text Search (`tsvector` + GIN) dengan konfigurasi `simple`. |
| Hybrid search | Reciprocal Rank Fusion (RRF, `k = 60`) antara semantic dan keyword. |
| Rerank opsional | Reranker OpenAI-compatible (`/v1/rerank`). |
| Chat RAG | Jawaban hanya berdasarkan konteks retrieval, dilengkapi sitasi bernomor. |
| Streaming | `POST /chat/stream` mengirim event SSE `citations`, `delta`, `done`, dan `error`. |
| Riwayat percakapan | Conversation, pesan, sitasi, dan token usage tersimpan per tenant. |
| Provider management | CRUD provider LLM/embedding/reranker. API key disimpan terenkripsi AES-256-GCM. |
| Worker indexing | Job antrean dengan `FOR UPDATE SKIP LOCKED`, retry backoff, dan recovery re-embed. |
| Usage & audit | Usage log chat dan audit trail operasi tulis. |
| Keamanan | JWT HS256, Argon2id, enkripsi secret, rate limit per tenant, security headers, CORS allowlist. |
| OpenAPI | Dokumentasi interaktif di `/swagger-ui`. |

---

## 2. Tech Stack

| Komponen | Teknologi |
|---|---|
| Bahasa | Rust (edition 2021) |
| Web framework | Axum 0.8 |
| Async runtime | Tokio |
| ORM / database | SeaORM 2.0 (`sqlx-postgres`) |
| Database | PostgreSQL 17 + pgvector |
| Full-text search | PostgreSQL `tsvector` / GIN |
| Autentikasi | JWT HS256 (`jsonwebtoken`) |
| Password hashing | Argon2id |
| Enkripsi API key | AES-256-GCM (`aes-gcm`) |
| HTTP client | reqwest (rustls) |
| Dokumentasi API | Utoipa + Swagger UI |
| Validasi | `validator` |
| Parsing dokumen | `pdf-extract`, `quick-xml`, `zip`, `scraper`, `csv` |
| Testing | `cargo test`, `wiremock` |

Workspace Cargo terdiri dari tiga crate:

- `rag_api` — aplikasi utama (library + binary)
- `entity` — model SeaORM
- `migration` — migrasi database dan binary `migrate`

---

## 3. Arsitektur  
   
Alur request mengikuti layer yang konsisten:

```text
HTTP Request
    │
    ▼
Routes (src/routes)
    │  - auth / role guard
    │  - rate limit per tenant
    │  - body limit
    ▼
Handlers (src/handlers)
    │  - ekstraksi request (JSON, query, multipart, path)
    │  - mapping response & status code
    ▼
Services (src/services)
    │  - aturan bisnis, validasi, tenant scope
    │  - orchestration retrieval / chat / worker
    ▼
Repositories (src/repositories)
    │  - query SeaORM dan SQL terparameter
    │  - selalu memfilter owner_id
    ▼
PostgreSQL + pgvector
```

Layer pendukung:

- `src/providers` — semua akses jaringan ke Ollama / OpenAI-compatible.
- `src/rag` — penyusunan konteks dan prompt yang aman dari prompt injection.
- `src/middlewares` — JWT, role guard, rate limit, format error.
- `src/helpers` — enkripsi, password, CORS, security headers.
- `src/config` — pembacaan environment dan registri OpenAPI.

Prinsip penting:

1. **Tenant scope tidak pernah berasal dari input.** `owner_id` selalu diambil dari `AuthUser::tenant_id()`.
2. **Sumber daya tenant lain menghasilkan 404**, bukan 403, agar keberadaannya tidak bocor.
3. **Provider AI hanya diakses lewat trait** di layer `providers`; service tidak menyentuh format wire provider.
4. **API key hanya hidup di memori** dalam `ResolvedProviderConfig` dan tidak pernah diserialisasi ke response.
5. **Konteks retrieval diperlakukan sebagai data tidak tepercaya** saat menyusun prompt.

---

## 4. Struktur Proyek

```text
.
├── Cargo.toml
├── Dockerfile
├── docker-compose.yml
├── .env.example
├── README.md
├── docs/
│   ├── GUIDE.md
│   ├── PLAN.md
│   └── PRODUCTION.md
├── entity/
│   └── src/                     # Model SeaORM
├── migration/
│   └── src/                     # Migrasi + binary `migrate`
├── src/
│   ├── main.rs                  # Entry point, startup, worker, graceful shutdown
│   ├── lib.rs
│   ├── auth.rs                  # AuthUser dari request extension
│   ├── config/
│   │   ├── app_config.rs        # Semua environment variable
│   │   └── openapi.rs           # Registri OpenAPI/Swagger
│   ├── dtos/                    # Request/response schema
│   ├── handlers/                # HTTP handler
│   ├── middlewares/             # JWT, role guard, rate limit, API error
│   ├── providers/               # Ollama, OpenAI-compatible, reranker
│   ├── rag/                     # Context builder & prompt builder
│   ├── repositories/            # Akses database
│   ├── routes/                  # Definisi route
│   └── services/                # Logika bisnis, worker, extraction, chunking
└── tests/
    └── test.rs                  # Test integrasi
```

---

## 5. Kebutuhan Sistem

- **Rust** stable (disarankan versi terbaru; proyek memakai edition 2021)
- **PostgreSQL 17** dengan ekstensi **pgvector**
- **Docker** dan **Docker Compose** (opsional, disarankan untuk development)
- **Ollama** lokal atau API **OpenAI-compatible** untuk LLM/embedding
- (Opsional) **Redis 7** — hanya jika ingin cache terdistribusi; tidak wajib untuk CRUD, retrieval, chat, atau worker

---

## 6. Konfigurasi Environment

Salin contoh konfigurasi:

```bash
cp .env.example .env
```

### 6.1 Aplikasi

| Variable | Default | Keterangan |
|---|---|---|
| `APP_ENV` | `development` | `production` mewajibkan `APP_ENCRYPTION_KEY` eksplisit. |
| `APP_HOST` | `0.0.0.0` | Alamat bind server. |
| `APP_PORT` | `3040` | Port HTTP. |
| `RUN_MIGRATIONS_ON_START` | `false` | Jalankan migrasi otomatis saat startup. |
| `RUST_LOG` | `info,sqlx=warn,hyper=warn` | Filter logging. |

### 6.2 Database

| Variable | Default | Keterangan |
|---|---|---|
| `DATABASE_URL` | `postgres://rag:rag@127.0.0.1:5433/rag_db` | Koneksi PostgreSQL. |
| `DB_MAX_CONNECTIONS` | `10` | Ukuran connection pool. |

### 6.3 Autentikasi dan Secret

| Variable | Default | Keterangan |
|---|---|---|
| `JWT_SECRET` | — (wajib) | Minimal 32 karakter. Gunakan `openssl rand -base64 48`. |
| `JWT_EXPIRY_HOURS` | `1` | Masa berlaku access token. |
| `APP_ENCRYPTION_KEY` | — | Base64 32 byte untuk AES-256-GCM. Wajib di production. |
| `SUPER_ADMIN_EMAIL` | kosong | Jika diisi, migrasi membuat akun SUPER_ADMIN. |
| `SUPER_ADMIN_PASSWORD` | kosong | Minimal 12 karakter; jika kosong seed dilewati. |
| `SUPER_ADMIN_NAME` | `Super Admin` | Nama akun seed. |

> Di luar production, `APP_ENCRYPTION_KEY` boleh kosong dan kunci diturunkan dari `JWT_SECRET`. **Jangan** mengandalkan fallback ini di production.

### 6.4 Storage, Upload, dan URL

| Variable | Default | Keterangan |
|---|---|---|
| `STORAGE_DIR` | `./storage` | Direktori penyimpanan file asli. |
| `RAG_UPLOAD_MAX_BYTES` | `26214400` (25 MB) | Batas ukuran file upload. |
| `RAG_MAX_REQUEST_BODY_BYTES` | `1048576` (1 MB) | Batas body JSON non-upload. |
| `RAG_URL_MAX_BYTES` | `5242880` (5 MB) | Batas ukuran respons URL. |
| `RAG_URL_TIMEOUT_SECS` | `15` | Timeout fetch URL. |
| `RAG_URL_EXTRA_ALLOWED_HOSTS` | kosong | Host tambahan yang diizinkan (dipisah koma), misalnya untuk testing lokal. |
| `RAG_RATE_LIMIT_PER_MINUTE` | `240` | Rate limit per tenant per menit. `0` = nonaktif. |

### 6.5 CORS dan Redis

| Variable | Default | Keterangan |
|---|---|---|
| `CORS_ALLOWED_ORIGINS` | `http://localhost:5173,http://localhost:4173` | Daftar origin yang diizinkan, dipisah koma. |
| `REDIS_URL` | kosong | Kosong = Redis nonaktif. Redis tidak dipakai untuk fungsi inti. |

### 6.6 Worker

| Variable | Default | Keterangan |
|---|---|---|
| `WORKER_ENABLED` | `true` | Menjalankan worker indexing di proses yang sama. |
| `WORKER_INTERVAL_MS` | `1000` | Interval polling worker (minimum 250 ms). |
| `WORKER_BATCH` | `4` | Jumlah job per batch (1–32). |
| `WORKER_LOCK_SECS` | `300` | Batas waktu lock job (minimum 30 detik). |
| `EMBEDDING_BATCH_SIZE` | `32` | Jumlah teks per panggilan embedding (1–256). |
| `RAG_EMBEDDING_ENABLED` | `false` | Jika `false`, worker hanya menyimpan chunk tanpa vektor. |

### 6.7 Provider AI

| Variable | Default | Keterangan |
|---|---|---|
| `REQUEST_TIMEOUT_SECS` | `120` | Timeout default request ke provider. |
| `OLLAMA_BASE_URL` | `http://127.0.0.1:11434` | Base URL Ollama. |
| `OLLAMA_LLM_MODEL` | `llama3.1` | Model LLM default Ollama. |
| `OLLAMA_EMBED_MODEL` | `nomic-embed-text` | Model embedding default Ollama. |
| `OLLAMA_EMBED_DIMENSIONS` | `768` | Dimensi embedding Ollama. |
| `OPENAI_BASE_URL` | `https://api.openai.com/v1` | Base URL OpenAI-compatible. |
| `OPENAI_API_KEY` | kosong | API key OpenAI-compatible. |
| `OPENAI_LLM_MODEL` | `gpt-4o-mini` | Model LLM default. |
| `OPENAI_EMBED_MODEL` | `text-embedding-3-small` | Model embedding default. |
| `OPENAI_EMBED_DIMENSIONS` | `1536` | Dimensi embedding OpenAI. |
| `RERANKER_BASE_URL` | kosong | Base URL reranker (opsional). |
| `RERANKER_API_KEY` | kosong | API key reranker. |
| `RERANKER_MODEL` | kosong | Model reranker. |
| `RAG_AUTO_PROVIDER_BOOTSTRAP` | `true` | Membuat provider default per tenant dari environment. |
| `RAG_PROVIDER_FALLBACK_ENABLED` | `false` | Fallback provider eksplisit (opsional). |
| `RAG_LLM_FALLBACK_PROVIDER` | kosong | Provider fallback LLM. |
| `RAG_LLM_FALLBACK_MODEL` | kosong | Model fallback LLM. |

### 6.8 Default RAG

| Variable | Default | Keterangan |
|---|---|---|
| `RAG_DEFAULT_CHUNK_SIZE` | `700` | Ukuran chunk default (token perkiraan). |
| `RAG_DEFAULT_CHUNK_OVERLAP` | `100` | Overlap chunk default. |
| `RAG_DEFAULT_TOP_K` | `5` | Jumlah hasil retrieval default (1–50). |
| `RAG_MAX_CONTEXT_TOKENS` | `6000` | Batas token konteks yang dikirim ke LLM. |
| `RAG_MAX_OUTPUT_TOKENS` | `1024` | Batas token output LLM (64–8192). |
| `RAG_TEMPERATURE` | `0.2` | Temperatur default chat (0–2). |

> Jangan commit file `.env` atau `.env.production` yang berisi secret nyata.

---

## 7. Menjalankan Aplikasi

### 7.1 Menggunakan Docker Compose

```bash
# 1. Siapkan environment
cp .env.example .env.production
# Edit .env.production: isi JWT_SECRET, APP_ENCRYPTION_KEY, provider, dll.

# 2. Jalankan database, migrasi, lalu aplikasi
docker compose up --build
```

Service yang tersedia:

| Service | Image | Keterangan |
|---|---|---|
| `db` | `pgvector/pgvector:pg17` | PostgreSQL + pgvector. |
| `redis` | `redis:7-alpine` | Profil `cache`, opsional. |
| `migrate` | build lokal | One-shot `migrate up`. |
| `app` | build lokal | API pada port `3040`. |

Redis hanya dijalankan bila profil `cache` diaktifkan:

```bash
docker compose --profile cache up -d
```

### 7.2 Menjalankan Database Saja

```bash
docker compose up -d db
```

### 7.3 Migrasi Manual

```bash
# Menggunakan binary migration
cargo run -p migration -- up
cargo run -p migration -- status
cargo run -p migration -- down
cargo run -p migration -- redo
```

Atau dengan `RUN_MIGRATIONS_ON_START=true` saat menjalankan aplikasi.

### 7.4 Menjalankan Aplikasi Secara Lokal

```bash
cp .env.example .env
# Edit .env minimal: DATABASE_URL, JWT_SECRET

cargo run
```

Server default: `http://localhost:3040`.

Health check:

```bash
curl http://localhost:3040/health
```

### 7.5 Build Release

```bash
cargo build --release --workspace
```

Binary yang dihasilkan: `target/release/rag_api` dan `target/release/migration`.

---

## 8. Autentikasi, Role, dan Multi-Tenancy

### 8.1 Role

| Role | Akses |
|---|---|
| `OWNER` | Semua endpoint RAG untuk tenant miliknya. |
| `SUPER_ADMIN` | Semua endpoint RAG, tetapi tetap hanya untuk tenant miliknya. Tidak ada akses lintas-tenant ke konten privat. |

Registrasi publik selalu membuat akun `OWNER`. Akun `SUPER_ADMIN` dibuat melalui seed migrasi (`SUPER_ADMIN_EMAIL` + `SUPER_ADMIN_PASSWORD`).

### 8.2 Tenant

- Tenant identity = `users.id` dari pemanggil.
- `AuthUser::tenant_id()` selalu mengembalikan `id` tersebut.
- Setiap query repository memfilter `owner_id`; ID resource milik tenant lain akan menghasilkan `404`.

### 8.3 Alur Autentikasi

```text
POST /register atau /login
        │
        ▼
Access token JWT (HS256)
        │
        ▼
Authorization: Bearer <token>
        │
        ▼
role_guard:
  - verifikasi signature & expiry
  - tolak token refresh
  - muat ulang user dari database
  - cocokkan email
  - pastikan status ACTIVE
  - pastikan role diizinkan
        │
        ▼
AuthUser tersedia di handler
```

### 8.4 Register

```bash
curl -X POST http://localhost:3040/api/web/auth/register \
  -H "Content-Type: application/json" \
  -d '{
    "full_name": "Budi Santoso",
    "email": "budi@example.com",
    "password": "rahasia12345"
  }'
```

Response `201`:

```json
{
  "status": "success",
  "message": "Registrasi berhasil",
  "token": "<jwt>",
  "token_type": "Bearer",
  "expires_in": 3600,
  "user": {
    "id": "00000000-0000-0000-0000-000000000000",
    "full_name": "Budi Santoso",
    "email": "budi@example.com",
    "role": "OWNER",
    "status": "ACTIVE"
  }
}
```

### 8.5 Login

```bash
curl -X POST http://localhost:3040/api/web/auth/login \
  -H "Content-Type: application/json" \
  -d '{
    "email": "budi@example.com",
    "password": "rahasia12345"
  }'
```

### 8.6 Profil

```bash
curl http://localhost:3040/api/web/auth/me \
  -H "Authorization: Bearer $TOKEN"
```

---

## 9. Konvensi API

### 9.1 Base URL dan Header

- Base path RAG: `/api/web/rag`
- Base path auth: `/api/web/auth`
- Semua endpoint RAG memerlukan:

```http
Authorization: Bearer <access_token>
Content-Type: application/json
```

Untuk upload:

```http
Content-Type: multipart/form-data
```

### 9.2 Format Response Sukses

Operasi tunggal:

```json
{
  "status": "success",
  "message": "Collection berhasil dibuat",
  "data": {}
}
```

Daftar dengan pagination:

```json
{
  "status": "success",
  "data": [],
  "pagination": {
    "current_page": 1,
    "page_size": 20,
    "total_items": 0,
    "total_pages": 0
  }
}
```

Operasi hapus:

```json
{
  "status": "success",
  "message": "Dokumen berhasil dihapus"
}
```

### 9.3 Format Error

```json
{
  "status": "error",
  "message": "Pesan yang aman untuk client",
  "error_code": 20
}
```

| HTTP | `error_code` | Arti |
|---|---|---|
| `400` | `10` | Validasi gagal. |
| `401` | `40` / `41` | Token tidak ada / token tidak valid. |
| `403` | `43` | Role tidak mencukupi atau akun tidak aktif. |
| `404` | `20` | Resource tidak ditemukan atau bukan milik tenant. |
| `409` | `21` | Konflik, misalnya email sudah terdaftar. |
| `413` | `13` | Body terlalu besar. |
| `422` | `22` | Unprocessable entity. |
| `429` | `429` | Rate limit terlampaui. |
| `500` | `50` | Internal error. |
| `500` | `62` | Retrieval gagal diproses. |
| `502` | `60` | Provider AI gagal. |
| `503` | `503` | Layanan tidak tersedia. |

Detail internal (SQL, URL provider, secret) hanya masuk log dan tidak dikirim ke client.

### 9.4 Pagination

- `page` default `1`, minimum `1`.
- `page_size` default `20`, maksimum `100`.
- `total_pages` dihitung dengan pembulatan ke atas.

---

## 10. Referensi Endpoint

Ringkasan seluruh endpoint:

| Method | Path | Deskripsi |
|---|---|---|
| `GET` | `/health` | Health check aplikasi dan database. |
| `POST` | `/api/web/auth/register` | Registrasi OWNER baru. |
| `POST` | `/api/web/auth/login` | Login dan dapatkan token. |
| `GET` | `/api/web/auth/me` | Profil pemanggil. |
| `POST` | `/api/web/rag/collections` | Buat collection. |
| `GET` | `/api/web/rag/collections` | Daftar collection. |
| `GET` | `/api/web/rag/collections/{id}` | Detail collection. |
| `PATCH` | `/api/web/rag/collections/{id}` | Update collection. |
| `DELETE` | `/api/web/rag/collections/{id}` | Hapus collection. |
| `POST` | `/api/web/rag/documents/upload` | Upload dokumen (multipart). |
| `POST` | `/api/web/rag/documents/url` | Ingest dokumen dari URL. |
| `POST` | `/api/web/rag/documents/ingest-url` | Alias endpoint ingest URL. |
| `GET` | `/api/web/rag/documents` | Daftar dokumen. |
| `GET` | `/api/web/rag/documents/{id}` | Detail dokumen. |
| `DELETE` | `/api/web/rag/documents/{id}` | Hapus dokumen. |
| `POST` | `/api/web/rag/documents/{id}/reindex` | Antrekan ulang indexing. |
| `POST` | `/api/web/rag/search` | Pencarian semantic/keyword/hybrid. |
| `POST` | `/api/web/rag/search/hybrid` | Alias pencarian hybrid. |
| `POST` | `/api/web/rag/chat` | Chat RAG non-streaming. |
| `POST` | `/api/web/rag/chat/stream` | Chat RAG streaming SSE. |
| `GET` | `/api/web/rag/conversations` | Daftar percakapan. |
| `GET` | `/api/web/rag/conversations/{id}` | Detail percakapan. |
| `GET` | `/api/web/rag/conversations/{id}/messages` | Pesan dalam percakapan. |
| `DELETE` | `/api/web/rag/conversations/{id}` | Hapus percakapan. |
| `GET` | `/api/web/rag/providers` | Daftar provider config. |
| `POST` | `/api/web/rag/providers` | Buat provider config. |
| `PUT` | `/api/web/rag/providers/{id}` | Update provider config. |
| `DELETE` | `/api/web/rag/providers/{id}` | Hapus provider config. |
| `GET` | `/api/web/rag/providers/health` | Status kesehatan semua provider. |
| `POST` | `/api/web/rag/providers/test` | Uji koneksi satu provider. |
| `GET` | `/api/web/rag/embedding-spaces` | Daftar embedding space. |
| `POST` | `/api/web/rag/embedding-spaces` | Buat embedding space. |
| `DELETE` | `/api/web/rag/embedding-spaces/{id}` | Hapus embedding space. |
| `GET` | `/api/web/rag/usage` | Riwayat usage. |
| `GET` | `/api/web/rag/usage/summary` | Ringkasan usage. |

Semua endpoint `/api/web/rag/**` memerlukan role `OWNER` atau `SUPER_ADMIN`.

---

### 10.1 Health

`GET /health`

Response `200`:

```json
{
  "status": "ok",
  "database": "ok",
  "version": "0.1.0",
  "uptime_secs": 120
}
```

Jika database tidak dapat dihubungi, response `503` dengan `status: "degraded"` dan `database: "down"`.

---

### 10.2 Collections

#### `POST /api/web/rag/collections`

Request:

```json
{
  "name": "Kebijakan Perusahaan",
  "description": "Dokumen kebijakan internal",
  "embedding_space_id": null,
  "llm_provider_config_id": null,
  "chunk_size": 700,
  "chunk_overlap": 100,
  "chunk_strategy": "recursive",
  "top_k": 5,
  "similarity_threshold": 0.0,
  "semantic_weight": 0.7,
  "keyword_weight": 0.3
}
```

Aturan validasi:

| Field | Aturan |
|---|---|
| `name` | Wajib, 2–150 karakter. |
| `description` | Opsional, maksimum 2000 karakter. |
| `embedding_space_id` | Opsional; harus milik tenant dan aktif. Jika kosong, dibuat/dipilih dari konfigurasi embedding default. |
| `llm_provider_config_id` | Opsional; harus milik tenant dan berjenis `llm`. |
| `chunk_size` | 100–8000. Default dari `RAG_DEFAULT_CHUNK_SIZE`. |
| `chunk_overlap` | 0–7999 dan harus lebih kecil dari `chunk_size`. |
| `chunk_strategy` | `fixed`, `paragraph`, atau `recursive` (default `recursive`). |
| `top_k` | 1–50 (default `5`). |
| `similarity_threshold` | 0–1 (default `0`). |
| `semantic_weight` | 0–1 (default `0.7`). |
| `keyword_weight` | 0–1 (default `0.3`). Total bobot harus > 0. |

`slug` dibuat otomatis dari nama dan dijamin unik per tenant. Status awal `ACTIVE`.

#### `GET /api/web/rag/collections`

Query:

| Parameter | Keterangan |
|---|---|
| `page` | Halaman, default 1. |
| `page_size` | 1–100, default 20. |
| `search` | Pencarian nama/deskripsi. |
| `status` | Filter `ACTIVE` atau `ARCHIVED`. |

#### `PATCH /api/web/rag/collections/{id}`

Field yang dapat diubah: `name`, `description`, `status`, `llm_provider_config_id`, `chunk_size`, `chunk_overlap`, `chunk_strategy`, `top_k`, `similarity_threshold`, `semantic_weight`, `keyword_weight`.

`status` hanya boleh `ACTIVE` atau `ARCHIVED`.

#### `DELETE /api/web/rag/collections/{id}`

Menghapus collection beserta data turunannya sesuai constraint database (dokumen, chunk, vektor, job, percakapan terkait).

---

### 10.3 Documents

#### `POST /api/web/rag/documents/upload`

`multipart/form-data`:

| Field | Wajib | Keterangan |
|---|---|---|
| `collection_id` | Ya | UUID collection milik tenant. |
| `title` | Tidak | Maksimum 300 karakter; default nama file. |
| `file` | Ya | File dokumen. |

Ekstensi yang didukung: `pdf`, `docx`, `txt`, `md`, `markdown`, `html`, `htm`, `csv`, `json`.

Validasi:

- Nama file dibersihkan dari path traversal (`..`, `\0`).
- MIME harus sesuai ekstensi (jika dikirim).
- Magic bytes PDF (`%PDF-`) dan DOCX (`PK`) diperiksa.
- File kosong ditolak.
- Ukuran maksimum `RAG_UPLOAD_MAX_BYTES` (default 25 MB).
- Duplikat isi file dalam collection yang sama ditolak (checksum SHA-256 unik per `owner_id + collection_id + checksum`).

Contoh:

```bash
curl -X POST http://localhost:3040/api/web/rag/documents/upload \
  -H "Authorization: Bearer $TOKEN" \
  -F "collection_id=00000000-0000-0000-0000-000000000000" \
  -F "title=Kebijakan Retur" \
  -F "file=@./kebijakan.pdf"
```

Response `201`:

```json
{
  "status": "success",
  "message": "Dokumen berhasil diunggah dan sedang diproses",
  "data": {
    "id": "00000000-0000-0000-0000-000000000000",
    "collection_id": "00000000-0000-0000-0000-000000000000",
    "title": "Kebijakan Retur",
    "source_type": "file",
    "status": "pending",
    "chunk_count": 0
  }
}
```

File disimpan di:

```text
<STORAGE_DIR>/tenants/<owner_id>/<collection_id>/<document_id>.<ext>
```

#### `POST /api/web/rag/documents/url`

Request:

```json
{
  "collection_id": "00000000-0000-0000-0000-000000000000",
  "url": "https://example.com/kebijakan",
  "title": "Kebijakan dari Web"
}
```

Proteksi URL:

- Hanya skema `http` dan `https`.
- URL dengan kredensial ditolak.
- Hostname terlarang dan IP literal privat/loopback ditolak.
- DNS di-resolve dan **semua** alamat harus publik.
- Koneksi dipin ke IP hasil resolusi untuk mencegah DNS rebinding.
- Maksimum 3 redirect; setiap tujuan redirect divalidasi ulang.
- Ukuran respons maksimum `RAG_URL_MAX_BYTES`.
- Timeout `RAG_URL_TIMEOUT_SECS`.

`POST /api/web/rag/documents/ingest-url` adalah alias dengan perilaku identik.

#### `GET /api/web/rag/documents`

Query:

| Parameter | Keterangan |
|---|---|
| `page` | Default 1. |
| `page_size` | 1–100, default 20. |
| `search` | Pencarian judul. |
| `status` | Filter status dokumen. |
| `collection_id` | Filter berdasarkan collection. |

Status dokumen:

| Status | Arti |
|---|---|
| `pending` | Menunggu diproses worker. |
| `extracting` | Sedang mengekstrak teks. |
| `chunking` | Sedang memecah teks menjadi chunk. |
| `embedding` | Sedang menyimpan chunk/menghasilkan vektor. |
| `indexed` | Selesai dan siap dicari. |
| `failed` | Gagal permanen; lihat `error_message`. |

#### `POST /api/web/rag/documents/{id}/reindex`

Membatalkan job aktif yang masih `pending`/`retrying`, menghapus chunk/vektor lama saat worker berjalan, lalu membuat job baru.

---

### 10.4 Search

#### `POST /api/web/rag/search`

Request:

```json
{
  "query": "berapa lama garansi produk?",
  "collection_id": null,
  "top_k": 5,
  "similarity_threshold": 0.0,
  "semantic_weight": 0.7,
  "keyword_weight": 0.3,
  "rerank": false
}
```

Aturan:

| Field | Aturan |
|---|---|
| `query` | Wajib, 1–2000 karakter. |
| `collection_id` | Opsional. Jika diisi, harus milik tenant dan berstatus `ACTIVE`. |
| `top_k` | 1–50. Jika kosong, memakai `top_k` collection, lalu default 5. |
| `similarity_threshold` | 0–1. Jika kosong, memakai nilai collection, lalu 0. |
| `semantic_weight` | 0–1. Jika kosong, memakai nilai collection, lalu 0.7. |
| `keyword_weight` | 0–1. Jika kosong, memakai nilai collection, lalu 0.3. |
| `rerank` | Jika `true` dan reranker dikonfigurasi, hasil diurutkan ulang. |

Response:

```json
{
  "status": "success",
  "data": [
    {
      "chunk_id": "00000000-0000-0000-0000-000000000000",
      "document_id": "00000000-0000-0000-0000-000000000000",
      "collection_id": "00000000-0000-0000-0000-000000000000",
      "content": "Produk bergaransi 1 tahun sejak tanggal pembelian.",
      "score": 0.03278688524590164,
      "semantic_score": 0.8123,
      "keyword_score": 0.4211,
      "page_number": 2,
      "chunk_index": 7,
      "source": {
        "document_id": "00000000-0000-0000-0000-000000000000",
        "document_title": "Kebijakan Garansi",
        "page_number": 2,
        "chunk_index": 7,
        "url": null
      }
    }
  ],
  "total": 1,
  "mode": "hybrid"
}
```

Nilai `mode`:

| Mode | Arti |
|---|---|
| `semantic` | Hanya hasil semantic yang tersedia. |
| `keyword` | Hanya hasil keyword yang tersedia. |
| `hybrid` | Keduanya tersedia dan digabung dengan RRF. |

`POST /api/web/rag/search/hybrid` adalah alias dengan pipeline yang sama.

#### Perilaku saat provider embedding gagal

Jika pencarian semantic gagal karena provider embedding tidak tersedia, service tetap mencoba keyword search:

- Jika keyword menghasilkan data → response sukses dengan `mode: "keyword"`.
- Jika keduanya kosong → response sukses dengan `data: []`.
- Error provider yang tidak dapat ditangani dapat menghasilkan `502`.

---

### 10.5 Chat

#### `POST /api/web/rag/chat`

Request:

```json
{
  "message": "Apa syarat retur barang?",
  "conversation_id": null,
  "collection_id": null,
  "temperature": 0.2,
  "max_tokens": 1024,
  "top_k": 5,
  "rerank": false
}
```

Aturan:

| Field | Aturan |
|---|---|
| `message` | Wajib, 1–4000 karakter. |
| `conversation_id` | Opsional. Jika diisi, harus milik tenant. |
| `collection_id` | Opsional. Jika kosong, retrieval mencakup semua collection aktif tenant. Jika conversation sudah terikat collection, nilai harus konsisten. |
| `temperature` | 0–2; default `RAG_TEMPERATURE`. |
| `max_tokens` | 16–8192; dibatasi juga oleh `RAG_MAX_OUTPUT_TOKENS`. |
| `top_k` | Opsional; default mengikuti collection atau 5. |
| `rerank` | Opsional. |

Jika `conversation_id` kosong, conversation baru dibuat otomatis dengan judul dari 80 karakter pertama pesan.

Response `200`:

```json
{
  "status": "success",
  "conversation_id": "00000000-0000-0000-0000-000000000000",
  "message_id": "00000000-0000-0000-0000-000000000000",
  "answer": "Barang dapat diretur dalam 30 hari [1].",
  "citations": [
    {
      "index": 1,
      "chunk_id": "00000000-0000-0000-0000-000000000000",
      "document_id": "00000000-0000-0000-0000-000000000000",
      "document_title": "Kebijakan Retur",
      "page_number": 1,
      "chunk_index": 3,
      "url": null,
      "excerpt": "Retur dapat dilakukan maksimal 30 hari setelah pembelian..."
    }
  ],
  "model": "llama3.1",
  "prompt_tokens": 1200,
  "completion_tokens": 80
}
```

Perilaku penting:

- Konteks retrieval kosong → LLM **tidak dipanggil**; jawaban standar disimpan dan dikembalikan tanpa sitasi.
- Sitasi `[n]` yang merujuk nomor sumber di luar konteks dibuang dari jawaban.
- Riwayat yang dikirim ke prompt maksimum 12 pesan terakhir.
- Pesan `system` dari client tidak diteruskan.
- Konteks dokumen dibungkus sebagai data tidak tepercaya dan di-escape.

#### `POST /api/web/rag/chat/stream`

Request sama dengan `/chat`, response `text/event-stream`.

Urutan event:

1. `citations`
2. `delta` (nol atau lebih)
3. `done` atau `error`

Contoh event:

```text
event: citations
data: {"conversation_id":"...","citations":[...],"model":"llama3.1","retrieval_mode":"hybrid"}

event: delta
data: {"delta":"Barang dapat "}

event: delta
data: {"delta":"diretur dalam 30 hari [1]."}

event: done
data: {"output":{...},"error":null,"citations":[...]}
```

Jika terjadi kegagalan stream:

```text
event: error
data: {"message":"..."}
```

Response SSE menambahkan header `Cache-Control: no-cache` dan `X-Accel-Buffering: no` agar reverse proxy tidak menahan stream.

#### Riwayat Percakapan

| Method | Path | Keterangan |
|---|---|---|
| `GET` | `/conversations` | Daftar percakapan tenant (`page`, `page_size`). |
| `GET` | `/conversations/{id}` | Detail percakapan. |
| `GET` | `/conversations/{id}/messages` | Daftar pesan (`page`, `page_size`). |
| `DELETE` | `/conversations/{id}` | Hapus percakapan dan pesannya. |

Setiap pesan menyimpan `role`, `content`, `citations`, `prompt_tokens`, dan `completion_tokens`.

---

### 10.6 Providers

#### `GET /api/web/rag/providers`

Mengembalikan semua provider config milik tenant. API key tidak pernah dikembalikan; response hanya memuat `has_api_key`.

#### `POST /api/web/rag/providers`

Request:

```json
{
  "kind": "embedding",
  "provider": "ollama",
  "label": "Embedding lokal",
  "base_url": "http://127.0.0.1:11434",
  "api_key": null,
  "model": "nomic-embed-text",
  "dimensions": 768,
  "timeout_secs": 60,
  "max_retries": 2,
  "is_default": true,
  "is_active": true
}
```

Aturan:

| Field | Aturan |
|---|---|
| `kind` | `llm`, `embedding`, atau `reranker`. |
| `provider` | `ollama` atau `openai_compatible`. |
| `base_url` | Wajib diawali `http://` atau `https://`, maksimum 500 karakter. |
| `api_key` | Opsional; 8–4096 karakter; disimpan terenkripsi. |
| `model` | Wajib, 1–150 karakter. |
| `dimensions` | Wajib untuk `embedding`; harus 384/768/1024/1536. |
| `timeout_secs` | 5–600; default 60. |
| `max_retries` | 0–10; default 2. |
| `is_default` | Jika `true`, config default lain untuk `kind` yang sama dinonaktifkan sebagai default. |
| `is_active` | Default `true`. |

`kind` dan `provider` tidak dapat diubah saat update; buat config baru jika ingin mengganti identitas provider.

Provider embedding yang sedang dipakai embedding space tidak dapat diubah `model`/`dimensions`-nya.

#### `POST /api/web/rag/providers/test`

```json
{
  "provider_config_id": "00000000-0000-0000-0000-000000000000"
}
```

Response berisi `healthy`, `latency_ms`, dan `message` (opsional). Kegagalan koneksi tidak membocorkan API key.

#### `GET /api/web/rag/providers/health`

Menguji seluruh provider config tenant dan mengembalikan status masing-masing.

---

### 10.7 Embedding Spaces

#### `POST /api/web/rag/embedding-spaces`

```json
{
  "provider": "ollama",
  "model": "nomic-embed-text",
  "dimensions": 768,
  "distance_metric": "cosine",
  "version": "v1",
  "provider_config_id": null,
  "is_active": true
}
```

Aturan:

- `provider`: `ollama` atau `openai_compatible`.
- `dimensions`: harus **384, 768, 1024, atau 1536**.
- `distance_metric`: `cosine`, `l2`, atau `inner_product` (default `cosine`).
- `version`: default `v1`.
- `provider_config_id` opsional; jika diisi harus berjenis `embedding` dan model/dimensi/provider harus sama.
- Jika kosong, sistem otomatis mencari provider config embedding yang identitasnya cocok.

> Saat ini penyimpanan dan pencarian vektor memakai **cosine distance** (`<=>`) dengan index HNSW `vector_cosine_ops`. Field `distance_metric` disimpan untuk kompatibilitas dan pengembangan berikutnya.

#### `DELETE /api/web/rag/embedding-spaces/{id}`

Ditolak (`400`) jika embedding space masih dipakai collection.

---

### 10.8 Usage

#### `GET /api/web/rag/usage`

Query:

| Parameter | Keterangan |
|---|---|
| `page` | Default 1. |
| `page_size` | 1–100, default 20. |
| `operation` | Filter operasi, misalnya `chat`. |
| `collection_id` | Filter collection. |

#### `GET /api/web/rag/usage/summary`

Query `days` (default 30, minimum 1, maksimum 365).

Response:

```json
{
  "status": "success",
  "data": {
    "from": "2026-11-17T00:00:00Z",
    "to": "2026-12-17T00:00:00Z",
    "total_requests": 120,
    "total_prompt_tokens": 152000,
    "total_completion_tokens": 9800,
    "total_embedding_tokens": 0,
    "total_vector_count": 610,
    "avg_latency_ms": 842.31,
    "by_operation": [
      {
        "operation": "chat",
        "requests": 120,
        "prompt_tokens": 152000,
        "completion_tokens": 9800,
        "embedding_tokens": 0
      }
    ]
  }
}
```

> Saat ini usage log diisi oleh alur chat (`operation = "chat"`). Tabel usage mendukung operasi lain untuk pengembangan berikutnya.

---

## 11. Model Data

Semua tabel RAG memiliki `owner_id` sebagai scope tenant, kecuali tabel referensi global.

| Tabel | Fungsi |
|---|---|
| `users` | Akun `OWNER` / `SUPER_ADMIN`, password Argon2id, status. |
| `rag_provider_configs` | Konfigurasi provider LLM/embedding/reranker, termasuk API key terenkripsi. |
| `rag_embedding_spaces` | Ruang embedding: provider, model, dimensi, metrik, versi, provider config. |
| `rag_collections` | Collection dokumen dan pengaturan retrieval/chunking. |
| `rag_documents` | Metadata dokumen file/URL, status indexing, checksum, storage path. |
| `rag_chunks` | Potongan teks, token count, nomor halaman, kolom generated `tsv` untuk FTS. |
| `rag_chunk_vectors_384` | Vektor 384 dimensi + index HNSW cosine. |
| `rag_chunk_vectors_768` | Vektor 768 dimensi + index HNSW cosine. |
| `rag_chunk_vectors_1024` | Vektor 1024 dimensi + index HNSW cosine. |
| `rag_chunk_vectors_1536` | Vektor 1536 dimensi + index HNSW cosine. |
| `rag_conversations` | Percakapan chat, collection terkait, provider LLM, model. |
| `rag_messages` | Pesan user/assistant, sitasi JSON, token usage. |
| `rag_indexing_jobs` | Antrean indexing, status, attempt, lock, backoff. |
| `rag_usage_logs` | Usage token, latency, operasi, provider, model. |
| `rag_audit_logs` | Audit trail operasi tulis. |

### 11.1 Detail Penting

- `rag_chunks.tsv` adalah **generated column** `tsvector` dengan konfigurasi `simple`. Index GIN `idx_rag_chunks_tsv` dipakai untuk keyword search.
- Vektor tidak disimpan di `rag_chunks`, tetapi di tabel terpisah sesuai dimensi.
- `rag_chunk_vectors_<dim>.chunk_id` adalah primary key sekaligus foreign key ke `rag_chunks(id)` dengan `ON DELETE CASCADE`.
- Checksum dokumen unik per kombinasi `owner_id + collection_id + checksum`, sehingga file yang sama tidak dapat diunggah dua kali ke collection yang sama.
- `slug` collection unik per tenant.

### 11.2 Migrasi

Urutan migrasi di `migration/src/`:

1. `m20261216_000001_enable_extensions`
2. `m20261216_000002_create_users`
3. `m20261216_000003_create_rag_provider_configs`
4. `m20261216_000004_create_rag_embedding_spaces`
5. `m20261216_000005_create_rag_collections`
6. `m20261216_000006_create_rag_documents`
7. `m20261216_000007_create_rag_chunks`
8. `m20261216_000008_create_rag_chunk_vectors`
9. `m20261216_000009_create_rag_conversations`
10. `m20261216_000010_create_rag_messages`
11. `m20261216_000011_create_rag_indexing_jobs`
12. `m20261216_000012_create_rag_usage_logs`
13. `m20261216_000013_create_rag_audit_logs`
14. `m20261216_000014_seed_super_admin`

---

## 12. Pipeline Ingestion Dokumen

```text
Upload / URL
    │
    ▼
Validasi (ekstensi, MIME, magic bytes, ukuran, SSRF)
    │
    ▼
Simpan file asli (jika upload)
    │
    ▼
Buat record rag_documents + job rag_indexing_jobs (pending)
    │
    ▼
Worker:
  1. extracting  → ekstraksi teks (PDF/DOCX/HTML/CSV/JSON/teks/URL)
  2. chunking    → pecah teks sesuai strategi collection
  3. embedding   → simpan chunk; jika RAG_EMBEDDING_ENABLED=true, hasilkan vektor
  4. indexed     → dokumen siap dicari
    │
    ▼
Search / Chat
```

### 12.1 Ekstraksi Teks

| Format | Metode |
|---|---|
| PDF | `pdf-extract`, teks per halaman. |
| DOCX | Baca `word/document.xml` dari arsip ZIP. |
| HTML/HTM | `scraper`, ambil teks yang terlihat. |
| CSV | Baca baris dan gabungkan sebagai teks. |
| JSON | Serialisasi teks yang mudah dibaca. |
| Markdown/TXT | Teks langsung. |
| URL | Fetch HTTP(S), ekstraksi HTML atau teks. |

Batas ekstraksi:

- Maksimum 500 halaman PDF.
- Maksimum 4.000.000 karakter hasil ekstraksi.
- Maksimum 50 MB XML DOCX (proteksi decompression bomb).
- Parsing CPU-heavy dijalankan di `spawn_blocking` + `catch_unwind`.

---

## 13. Chunking

Ukuran chunk dan overlap menggunakan **perkiraan token**, yaitu sekitar 4 karakter per token.

```text
token ≈ ceil(jumlah_karakter / 4)
```

Implementasi memakai batas karakter:

```text
maksimum_karakter = chunk_size × 4
overlap_karakter  = chunk_overlap × 4
```

Nilai efektif di engine:

- `chunk_size` di-clamp ke 50–8000.
- `chunk_overlap` di-clamp ke 0–(`chunk_size - 1`).

Strategi:

### `fixed`

Memotong teks pada ukuran karakter tetap dengan overlap. Cocok untuk teks tanpa struktur.

### `paragraph`

Memecah berdasarkan baris/paragraf. Paragraf yang terlalu panjang dipecah pada batas kalimat, lalu kata. Paragraf pendek digabung hingga mendekati `chunk_size`.

### `recursive`

Hierarki pemisah: paragraf → baris → kalimat → kata. Ini strategi default dan paling aman untuk dokumen campuran.

Sebelum chunking, teks dinormalisasi:

- `\r\n` dan `\r` diseragamkan menjadi `\n`.
- Karakter kontrol dibuang (kecuali tab dan newline).
- Spasi berlebih dirapikan.
- Baris kosong beruntun dibatasi.

Setiap chunk menyimpan `chunk_index`, `token_count`, `page_number` (jika ada), dan metadata sumber.

---

## 14. Embedding dan pgvector

### 14.1 Dimensi yang Didukung

Hanya empat dimensi berikut yang didukung:

```text
384, 768, 1024, 1536
```

Setiap dimensi memiliki tabel sendiri:

```text
rag_chunk_vectors_384
rag_chunk_vectors_768
rag_chunk_vectors_1024
rag_chunk_vectors_1536
```

Alasan:

- pgvector mewajibkan dimensi tetap untuk index HNSW.
- Index HNSW mendukung maksimum 2000 dimensi.
- Nama tabel hanya dibentuk dari allowlist statis di kode, tidak pernah dari input pengguna.

Dimensi di luar allowlist ditolak dengan error validasi.

### 14.2 Aturan Kecocokan

- Dimensi embedding space harus sama dengan dimensi provider config.
- Model dan provider provider config harus sama dengan embedding space.
- Vektor hasil provider harus memiliki panjang yang sama dengan dimensi space.
- Vektor yang mengandung `NaN`/`Inf` ditolak.
- Model/dimensi yang tidak cocok **tidak** dipakai diam-diam; job gagal permanen atau error validasi.

### 14.3 Batching

- Embedding dilakukan per batch (`EMBEDDING_BATCH_SIZE`, default 32).
- Jika provider mengembalikan jumlah vektor yang tidak sesuai, seluruh operasi gagal.
- Vektor disimpan secara transaksional: hapus vektor lama untuk chunk terkait, lalu insert batch.

### 14.4 Mode Embedding Worker

| `RAG_EMBEDDING_ENABLED` | Perilaku |
|---|---|
| `false` (default) | Worker hanya mengekstrak dan menyimpan chunk. Dokumen berstatus `indexed` tetapi belum punya vektor. Semantic search belum dapat menemukan dokumen. |
| `true` | Worker menghasilkan embedding dan menyimpan vektor sebelum dokumen ditandai `indexed`. |

Jika diubah dari `false` ke `true`, worker secara otomatis menjadwalkan ulang dokumen `indexed` yang belum memiliki vektor (`recover_pending_embeddings`).

### 14.5 Query Semantic

Pencarian memakai cosine similarity:

```sql
score = 1 - (embedding <=> query_vector)
```

- Index: HNSW `vector_cosine_ops`.
- Kandidat yang diambil lebih banyak dari `top_k` (50) untuk kebutuhan fusion.
- Filter `owner_id`, `collection_id`, dan `similarity_threshold` diterapkan setelah scan index.

---

## 15. Retrieval

### 15.1 Pipeline

```text
query
  │
  ├──► embedding query ──► semantic search (pgvector)
  │
  └──► keyword search (PostgreSQL FTS)
                │
                ▼
        Reciprocal Rank Fusion (RRF)
                │
                ▼
        Rerank opsional
                │
                ▼
        top_k hasil akhir
```

### 15.2 Semantic Search

- Query di-embed dengan embedding space collection (atau space default tenant jika lintas collection).
- Mengambil hingga 50 kandidat.
- Threshold similarity diterapkan.
- Jika provider embedding gagal, semantic dilewati dan keyword tetap dijalankan.

### 15.3 Keyword Search

- Menggunakan kolom generated `rag_chunks.tsv`.
- Konfigurasi teks PostgreSQL: `simple` (tanpa stemming, cocok untuk Bahasa Indonesia).
- Query dibersihkan dari karakter kontrol dan dibatasi panjangnya.
- Memakai `websearch_to_tsquery`.
- Ranking memakai `ts_rank_cd`.
- Index GIN `idx_rag_chunks_tsv`.
- Jumlah kandidat: `top_k × 4` (dibatasi 200).

### 15.4 Hybrid dengan RRF

Rumus:

```text
score = semantic_weight / (k + rank_semantic)
      + keyword_weight  / (k + rank_keyword)
```

- `k = 60`.
- Rank dimulai dari 1.
- Dokumen yang muncul di kedua daftar mendapat kontribusi dari keduanya.
- Bobot default `0.7` semantic dan `0.3` keyword.
- Jika total bobot ≤ 0, fallback ke `0.7 / 0.3`.

### 15.5 Rerank

- Opt-in melalui `"rerank": true`.
- Memerlukan reranker yang dikonfigurasi (DB tenant atau environment).
- Endpoint reranker: OpenAI-compatible `/v1/rerank`.
- Jika rerank gagal, urutan RRF tetap dipakai dan error hanya dicatat di log.
- Jika tidak ada reranker, permintaan rerank diabaikan.

### 15.6 Pencarian Lintas Collection

Jika `collection_id` kosong:

- Semantic search memilih embedding space yang memiliki vektor, diprioritaskan dari collection aktif terbaru.
- Keyword search mencakup seluruh collection aktif tenant.
- Hasil akhir tetap difilter `owner_id`.

---

## 16. Chat RAG dan Streaming SSE

### 16.1 Alur Chat

```text
Validasi payload
    │
    ▼
Resolve / buat conversation (tenant scope)
    │
    ▼
Ambil riwayat (maksimum 12 pesan terakhir)
    │
    ▼
Retrieval konteks (semantic + keyword + RRF + rerank opsional)
    │
    ▼
Susun konteks bernomor + prompt aman
    │
    ▼
Resolve provider LLM
    │
    ├── konteks kosong → jawaban standar tanpa memanggil LLM
    └── konteks ada    → generate / generate_stream
    │
    ▼
Simpan pesan user + assistant + sitasi
    │
    ▼
Catat usage
```

### 16.2 Urutan Resolusi Provider LLM

1. `conversation.llm_provider_config_id`
2. `collection.llm_provider_config_id`
3. Provider LLM default tenant (`is_default = true`)
4. Fallback environment (`OPENAI_API_KEY` → OpenAI-compatible, jika tidak ada → Ollama)

Jika provider yang dirujuk tidak aktif, bukan berjenis `llm`, atau bukan milik tenant, request ditolak.

### 16.3 Keamanan Prompt

- System prompt bersifat statis dan tidak pernah memuat input pengguna atau isi dokumen.
- Konteks retrieval dibungkus sebagai blok data tidak tepercaya.
- Teks dokumen di-escape agar tidak dapat menutup tag pembatas.
- Riwayat hanya meneruskan role `user` dan `assistant`.
- Pesan `system` dari client diabaikan.
- Batas token konteks, riwayat, dan output dihormati.
- Sitasi yang tidak valid dihapus dari jawaban.

### 16.4 Sitasi

- Sumber diberi nomor `[1]`, `[2]`, dan seterusnya.
- Setiap sitasi memuat `chunk_id`, `document_id`, `document_title`, `page_number`, `chunk_index`, `url`, dan `excerpt`.
- Panjang excerpt maksimum 280 karakter.
- Hanya sumber yang benar-benar dikirim ke LLM yang boleh dikutip.

### 16.5 Tanpa Konteks

Jika retrieval tidak menghasilkan konteks:

- LLM tidak dipanggil.
- Jawaban standar disimpan sebagai pesan assistant.
- `citations` kosong.
- Usage tetap dicatat dengan token 0.

### 16.6 SSE

Endpoint: `POST /api/web/rag/chat/stream`

| Event | Data |
|---|---|
| `citations` | `conversation_id`, `citations`, `model`, `retrieval_mode` |
| `delta` | `delta` (potongan teks) |
| `done` | `output` (RagChatOutput atau null), `error` (string atau null), `citations` |
| `error` | `message` |

Catatan:

- Pesan dan usage disimpan saat event `done` diproses.
- Stream memakai keep-alive bawaan Axum.
- Header `X-Accel-Buffering: no` diset untuk mencegah buffering di Nginx.

---

## 17. Provider AI

### 17.1 Jenis Provider

| `kind` | Fungsi |
|---|---|
| `llm` | Generasi jawaban chat. |
| `embedding` | Menghasilkan vektor untuk chunk dan query. |
| `reranker` | Mengurutkan ulang kandidat hasil retrieval. |

### 17.2 Implementasi Provider

| `provider` | Endpoint yang dipakai |
|---|---|
| `ollama` | `/api/chat`, `/api/embed`, `/api/tags` |
| `openai_compatible` | `/chat/completions`, `/embeddings`, `/v1/rerank` (reranker) |

Base URL harus diawali `http://` atau `https://`.

### 17.3 Bootstrap Provider Default

Jika `RAG_AUTO_PROVIDER_BOOTSTRAP=true` (default):

- Saat registrasi, tenant baru otomatis mendapat provider default.
- Saat startup, tenant lama di-backfill secara idempotent.
- Config default yang sudah ada tidak ditimpa.
- API key dari environment disalin **terenkripsi** ke baris milik tenant. Perubahan environment berikutnya tidak memengaruhi tenant yang sudah terbentuk.

Urutan pemilihan default:

1. Jika `OPENAI_API_KEY` diisi → provider `openai_compatible` untuk LLM dan embedding.
2. Jika tidak → provider `ollama` untuk LLM dan embedding.
3. Reranker hanya dibuat jika `RERANKER_BASE_URL` dan `RERANKER_MODEL` diisi.

### 17.4 Enkripsi API Key

- Algoritma: **AES-256-GCM**.
- Kunci: `APP_ENCRYPTION_KEY` (base64 32 byte).
- API key hanya didekripsi di memori saat provider akan dipanggil.
- Response API tidak pernah mengembalikan API key; hanya `has_api_key`.
- `api_key_hint` saat ini `null` karena ciphertext tidak menyimpan informasi yang berguna untuk hint.

### 17.5 Health Check

- `GET /providers/health` menguji semua provider config tenant.
- `POST /providers/test` menguji satu config.
- Config nonaktif dilaporkan `healthy: false`.
- Pesan error tidak memuat API key atau header Authorization.

---

## 18. Background Worker dan Indexing Job

Worker berjalan sebagai task latar belakang di proses `rag_api` yang sama. HTTP handler tidak pernah menunggu ekstraksi atau embedding.

### 18.1 Konfigurasi

| Variable | Default |
|---|---|
| `WORKER_ENABLED` | `true` |
| `WORKER_INTERVAL_MS` | `1000` |
| `WORKER_BATCH` | `4` |
| `WORKER_LOCK_SECS` | `300` |
| `EMBEDDING_BATCH_SIZE` | `32` |

### 18.2 Siklus Job

Status job:

| Status | Arti |
|---|---|
| `pending` | Menunggu dijalankan. |
| `processing` | Sedang dikerjakan worker. |
| `retrying` | Gagal sementara, dijadwalkan ulang. |
| `completed` | Selesai. |
| `failed` | Gagal permanen. |

Pengambilan job memakai:

```sql
FOR UPDATE SKIP LOCKED
```

sehingga beberapa worker tidak memproses job yang sama. Job `processing` yang lock-nya lebih lama dari `WORKER_LOCK_SECS` dianggap worker mati dan boleh diklaim ulang.

### 18.3 Status Dokumen

Selama pipeline, status dokumen berubah:

```text
pending → extracting → chunking → embedding → indexed
                                      │
                                      └── failed
```

Jika embedding dimatikan, dokumen tetap melewati status `embedding` lalu menjadi `indexed` tanpa vektor.

### 18.4 Retry

Error diklasifikasikan menjadi:

- **Fatal** — validasi, dokumen rusak, URL ditolak, collection hilang. Tidak di-retry.
- **Transient** — provider down, timeout, error database/IO. Di-retry.

Backoff:

```text
30 detik → 120 detik → 480 detik → ... maksimum 1800 detik
```

Jumlah percobaan default: 3 (`DEFAULT_JOB_MAX_ATTEMPTS`). Setelah habis, dokumen menjadi `failed` dengan `error_message`.

### 18.5 Recovery Re-embed

Saat `RAG_EMBEDDING_ENABLED=true`, worker mencari dokumen berstatus `indexed` yang belum memiliki vektor dan belum punya job aktif, lalu menjadwalkannya ulang. Proses ini idempotent.

### 18.6 Graceful Shutdown

Saat menerima `Ctrl+C` atau `SIGTERM`, server berhenti menerima request, lalu worker diberi sinyal shutdown dan ditunggu maksimum 10 detik.

---

## 19. Usage dan Audit Log

### 19.1 Usage Log

Usage dicatat secara **best-effort**: kegagalan pencatatan tidak menggagalkan request.

Data yang dicatat:

- `owner_id`
- `collection_id`
- `conversation_id`
- `operation` (saat ini `chat`)
- `provider` dan `model`
- `prompt_tokens`, `completion_tokens`, `embedding_tokens`
- `vector_count`
- `latency_ms`
- `status` (`success` / `error`)
- metadata JSON (misalnya `retrieval_mode`, jumlah sitasi, `no_context`)

Endpoint:

- `GET /usage`
- `GET /usage/summary?days=30`

### 19.2 Audit Log

Audit dicatat best-effort untuk operasi tulis penting:

- `collection.create`, `collection.update`, `collection.delete`
- `document.upload`, `document.ingest_url`, `document.delete`, `document.reindex`
- `provider_config.create`, `provider_config.update`, `provider_config.delete`, `provider_config.test`
- `embedding_space.create`, `embedding_space.delete`
- `conversation.delete`

Audit log tidak memiliki endpoint publik; data dapat dibaca langsung dari database oleh operator.

---

## 20. Keamanan

### 20.1 Autentikasi dan Otorisasi

- JWT HS256 dengan `JWT_SECRET` minimal 32 karakter.
- Token memiliki `id`, `email`, `role`, `is_refresh`, `iat`, dan `exp`.
- Token bertipe refresh ditolak.
- Setiap request memuat ulang user dari database:
  - email harus cocok,
  - status harus `ACTIVE`,
  - role harus diizinkan.
- Role yang diizinkan untuk RAG: `OWNER` dan `SUPER_ADMIN`.
- `SUPER_ADMIN` tidak memiliki akses lintas-tenant ke konten privat.

### 20.2 Password

- Hash: **Argon2id**.
- Password registrasi minimal 8 karakter.
- Password SUPER_ADMIN seed minimal 12 karakter.
- Tidak ada password default.

### 20.3 Enkripsi Secret

- API key provider disimpan dengan AES-256-GCM.
- Kunci berasal dari `APP_ENCRYPTION_KEY`.
- Di production, `APP_ENCRYPTION_KEY` wajib diisi.
- Di non-production, jika kosong, kunci diturunkan dari `JWT_SECRET` (hanya untuk kemudahan lokal).

### 20.4 Isolasi Tenant

- `owner_id` selalu dari `AuthUser`, bukan dari body/query/path.
- Repository memfilter `owner_id` pada setiap query.
- Resource tenant lain menghasilkan `404`.
- Foreign key dan validasi kepemilikan diterapkan pada collection, document, provider, embedding space, dan conversation.

### 20.5 Proteksi SSRF (Ingest URL)

- Hanya `http`/`https`.
- Kredensial dalam URL ditolak.
- Hostname terlarang dan IP literal privat/loopback ditolak.
- Semua hasil DNS harus publik.
- Koneksi dipin ke IP hasil resolusi.
- Setiap redirect divalidasi ulang.
- Maksimum 3 redirect.
- Batas ukuran respons dan timeout.
- Allowlist host tambahan eksplisit melalui `RAG_URL_EXTRA_ALLOWED_HOSTS` (untuk testing/internal).

### 20.6 Validasi Upload

- Allowlist ekstensi.
- Validasi MIME terhadap ekstensi.
- Validasi magic bytes PDF/DOCX.
- Nama file dibersihkan dari path traversal.
- Batas ukuran file.
- File disimpan di luar path yang dapat dieksekusi.
- File yatim dihapus jika insert database atau enqueue job gagal.

### 20.7 Prompt Injection

- Konteks dokumen adalah data tidak tepercaya.
- System prompt tidak pernah memuat input pengguna.
- Teks konteks di-escape dan dibungkus tag pembatas.
- Riwayat hanya `user`/`assistant`.
- Sitasi di luar rentang dihapus.

### 20.8 Header Keamanan

Semua response API menambahkan:

```text
X-Content-Type-Options: nosniff
X-Frame-Options: DENY
Referrer-Policy: no-referrer
Content-Security-Policy: default-src 'none'; frame-ancestors 'none'
Permissions-Policy: geolocation=(), microphone=(), camera=()
```

### 20.9 CORS

- Tidak memakai wildcard.
- Origin dibatasi oleh `CORS_ALLOWED_ORIGINS`.
- Method: `GET`, `POST`, `PATCH`, `PUT`, `DELETE`, `OPTIONS`.
- Header yang diizinkan: `Authorization`, `Content-Type`, `Accept`, `Origin`, `X-Requested-With`.
- Preflight cache: 600 detik.

---

## 21. Rate Limit dan Batas Request

### 21.1 Rate Limit

- In-memory, fixed window 60 detik.
- Kunci: `tenant:<user_id>` dari JWT; fallback `anonymous`.
- Default: 240 request per menit per tenant.
- `0` menonaktifkan rate limit.
- Response `429` menyertakan header `Retry-After`.

Catatan multi-replika:

> Limiter berjalan per proses. Jika aplikasi dijalankan dengan beberapa replika, aktifkan rate limit di reverse proxy/edge atau gunakan penyimpanan terdistribusi. Redis **tidak** dipakai oleh limiter ini.

### 21.2 Batas Body

| Konteks | Batas |
|---|---|
| JSON non-upload | `RAG_MAX_REQUEST_BODY_BYTES` (default 1 MB, range 16 KB–64 MB). |
| Upload multipart | `RAG_UPLOAD_MAX_BYTES` (default 25 MB), dibaca streaming. |
| URL ingestion | `RAG_URL_MAX_BYTES` (default 5 MB). |
| Hasil ekstraksi | 4.000.000 karakter. |
| Halaman PDF | 500 halaman. |
| XML DOCX | 50 MB. |

### 21.3 Concurrency

Router RAG memiliki `ConcurrencyLimitLayer(64)` dan router auth `ConcurrencyLimitLayer(40)`. Jika terlampaui, response `429`.

---

## 22. Testing

### 22.1 Perintah Pemeriksaan

```bash
cargo fmt --check
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

### 22.2 Test

```bash
cargo test --test test -- --nocapture
```

Atau seluruh workspace:

```bash
cargo test --workspace
```

### 22.3 Test Integrasi Database

Sebagian test membutuhkan PostgreSQL dengan schema migrasi. Test akan di-skip jika database tidak tersedia.

Variabel opsional:

```bash
# PowerShell
$env:RAG_TEST_DATABASE_URL="postgres://rag:rag_dev_password@127.0.0.1:5433/rag_db"
cargo test --test test -- --nocapture
```

```bash
# Bash
export RAG_TEST_DATABASE_URL="postgres://rag:rag_dev_password@127.0.0.1:5433/rag_db"
cargo test --test test -- --nocapture
```

`JWT_SECRET` juga diperlukan karena test memuat `AppConfig::from_env()`.

Cakupan test antara lain:

- Parsing response Ollama dan OpenAI-compatible.
- Streaming NDJSON/SSE.
- Embedding batch dan dimensi tidak cocok.
- Error provider tidak membocorkan secret.
- Bootstrap provider per tenant idempotent dan terisolasi.
- RRF dan bobot hybrid.
- Chunking dan normalisasi teks.
- Validasi URL/SSRF.
- Alur upload, indexing worker, search, chat, dan SSE (dengan database).
- Rate limiter dan helper keamanan.

---

## 23. OpenAPI dan Swagger UI

- Swagger UI: `http://localhost:3040/swagger-ui`
- Spesifikasi OpenAPI: `http://localhost:3040/api-docs/openapi.json`

Judul API: **Trixora RAG Engine API**  
Versi: `0.1.0`

Skema keamanan: `bearer_auth` (HTTP Bearer JWT).

Tag OpenAPI:

- `System`
- `Auth`
- `RAG Collections`
- `RAG Documents`
- `RAG Search`
- `RAG Chat`
- `RAG Providers`
- `RAG Embedding Spaces`
- `RAG Usage`

---

## 24. Deployment Produksi

Panduan lengkap CI/CD ke VPS ada di [`DEPLOYMENT.md`](DEPLOYMENT.md)
(target: `https://api-rag.trixora.id`). Ringkasnya:

- Pipeline: `.github/workflows/deploy.yml` (CI → build image GHCR → deploy SSH).
- Compose produksi: `docker-compose.prod.yml` (image dari GHCR, DB tanpa port publik).
- Reverse proxy + TLS: `deploy/nginx/api-rag.trixora.id.conf`.
- Bootstrap server: `deploy/setup-vps.sh`.
- Template environment: `.env.production.example`.

Deploy otomatis berjalan saat push ke `main`:

```text
quality (fmt, clippy, build, test, migration)
  └─ build-image (GHCR: sha-<commit>, main, latest)
       └─ deploy (pull digest → migrate → up app → health check lokal + publik)
```

Ringkasan langkah manual:

1. Siapkan PostgreSQL dengan ekstensi `pgvector`.
2. Set `.env.production`:
   - `APP_ENV=production`
   - `DATABASE_URL`
   - `JWT_SECRET` (acak, minimal 32 karakter)
   - `APP_ENCRYPTION_KEY` (base64 32 byte)
   - `CORS_ALLOWED_ORIGINS`
   - konfigurasi provider AI
3. Jalankan migrasi:
   ```bash
   docker compose run --rm migrate
   ```
4. Jalankan aplikasi:
   ```bash
   docker compose up -d app
   ```
5. Tempatkan reverse proxy (Nginx/Traefik/Caddy) di depan port `3040`.
6. Jangan ekspos port database ke publik.
7. Pastikan volume storage persistent.
8. Atur health check ke `/health`.
9. Backup database dan storage secara berkala.
10. Untuk streaming SSE, nonaktifkan buffering di reverse proxy.

Detail lengkap, termasuk contoh Nginx, Coolify, backup, dan checklist produksi, ada di [`docs/PRODUCTION.md`](docs/PRODUCTION.md).

---

## 25. Batasan dan Catatan Penting

1. **Dimensi embedding terbatas** pada 384/768/1024/1536. Dimensi 2048+ tidak didukung karena keterbatasan index HNSW.
2. **Satu tabel vektor per dimensi**; koleksi dengan dimensi berbeda menggunakan tabel berbeda.
3. **`distance_metric`** saat ini disimpan sebagai metadata, tetapi pencarian memakai cosine.
4. **`RAG_EMBEDDING_ENABLED=false`** secara default. Semantic search dan chat berbasis vektor memerlukan embedding aktif.
5. **Usage log** saat ini hanya diisi oleh alur chat.
6. **Rate limiter** bersifat per proses; multi-replika memerlukan rate limit di edge.
7. **Redis opsional** dan tidak dipakai untuk fungsi inti.
8. **Tidak ada akses lintas-tenant** untuk `SUPER_ADMIN`; role tersebut tetap terikat pada tenant miliknya.
9. **Provider fallback** tidak mencampur ruang embedding; fallback embedding hanya terjadi jika provider/model/dimensi identik.
10. **Seed SUPER_ADMIN** hanya berjalan saat migrasi dan hanya jika `SUPER_ADMIN_EMAIL` serta `SUPER_ADMIN_PASSWORD` valid.
11. **File asli** disimpan di disk lokal (`STORAGE_DIR`), bukan object storage. Untuk deployment multi-node, gunakan volume bersama atau sesuaikan layer storage.
12. **Audit log** tidak memiliki endpoint API; akses dilakukan langsung ke database.

---

## Lisensi

Belum ditentukan.
