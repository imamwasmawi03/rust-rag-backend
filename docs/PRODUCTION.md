# RAG Engine - Panduan Deployment Produksi

Dokumen ini melengkapi `GUIDE.MD` §24 (Docker & production). Arsitektur:
Rust (Axum) + SeaORM + PostgreSQL + pgvector. Redis **opsional** (tidak
diperlukan untuk CRUD, retrieval, chat, maupun worker).

## 1. Komponen

| Komponen | Image / binary | Publik? |
|---|---|---|
| `app` (`rag_api`) | build lokal (`Dockerfile`) | Ya, via reverse proxy (hanya port 3040 internal) |
| `migrate` | `/app/migrate` (one-shot) | Tidak |
| `db` | `pgvector/pgvector:pg17` | **Tidak** (hapus mapping port di produksi) |
| `redis` (profil `cache`) | `redis:7-alpine` | **Tidak** |
| Ollama / cloud LLM | host internal atau API HTTPS publik | Ollama tidak diekspos publik |

Worker indexing berjalan sebagai task latar belakang di proses `rag_api`
yang sama (`WORKER_ENABLED=true`, `WORKER_INTERVAL_MS=1000`). Tidak ada
server kedua.

## 2. Environment Variables

Salin `.env.example` menjadi `.env` lalu set minimal variabel berikut:

```dotenv
APP_ENV=production
APP_HOST=0.0.0.0
APP_PORT=3040
DATABASE_URL=postgres://rag:<password-kuat>@db:5432/rag_db
JWT_SECRET=<openssl rand -base64 48>
APP_ENCRYPTION_KEY=<openssl rand -base64 32>   # wajib 32 byte (base64)
CORS_ALLOWED_ORIGINS=https://app.domainanda.com
STORAGE_DIR=/app/storage
RUN_MIGRATIONS_ON_START=false
RAG_EMBEDDING_ENABLED=true
OLLAMA_BASE_URL=http://ollama:11434            # atau http://host.docker.internal:11434
OLLAMA_EMBED_MODEL=nomic-embed-text
OLLAMA_EMBED_DIMENSIONS=768                    # allowlist: 384/768/1024/1536
OLLAMA_LLM_MODEL=llama3.1
```

Catatan keamanan:
- `APP_ENCRYPTION_KEY` mengenkripsi API key provider di database
  (AES-256-GCM). Mengganti key membuat API key tersimpan tidak dapat
  didekripsi (perlu input ulang lewat API providers).
- `JWT_SECRET` minimal 32 karakter.
- `RAG_URL_EXTRA_ALLOWED_HOSTS` **hanya** untuk host internal tepercaya
  pada ingestion URL; jangan isi host publik tak dikenal (proteksi SSRF
  menolak loopback/private IP secara default).
- `RAG_RATE_LIMIT_PER_MINUTE` (default 240) membatasi request per tenant
  per menit (in-memory per proses; tambahkan rate limit di edge/reverse
  proxy untuk deployment multi-replika).
- `RAG_MAX_REQUEST_BODY_BYTES` (default 1 MB) membatasi body JSON;
  upload multipart dibatasi `RAG_UPLOAD_MAX_BYTES` (default 25 MB) secara
  streaming.
- Log memakai `tracing`; `RUST_LOG=info,sqlx=warn,hyper=warn`. Pesan error
  ke client selalu disanitasi (tanpa SQL, URL internal, atau rahasia).

## 3. PostgreSQL + pgvector

`docker-compose.yml` memakai image `pgvector/pgvector:pg17`. Ekstensi
`vector` dan `pg_trgm` diaktifkan oleh migrasi pertama
(`m20261216_000001_enable_extensions`), jadi tidak perlu init script
manual. Tabel vektor per dimensi (`rag_chunk_vectors_384/768/1024/1536`)
dibuat oleh migrasi `m20261216_000008_create_rag_chunk_vectors`.

Jika memakai PostgreSQL eksternal (RDS/Cloud SQL/Supabase), pastikan:

```sql
CREATE EXTENSION IF NOT EXISTS vector;
CREATE EXTENSION IF NOT EXISTS pg_trgm;
```

di database target sebelum menjalankan migrasi.

## 4. Migrasi

Jalankan sebagai job one-shot sebelum `app` start:

```bash
docker compose run --rm migrate
# atau di dalam container: /app/migrate up
```

Alternatif: set `RUN_MIGRATIONS_ON_START=true` pada proses `app`.
`SUPER_ADMIN_EMAIL`/`SUPER_ADMIN_PASSWORD` dipakai migrasi seed
`m20261216_000014_seed_super_admin`; kosongkan untuk melewati seed.
Migrasi bersifat idempotent (SeaORM `Migrator::up`).

## 5. Storage

- `STORAGE_DIR` (default `./storage`, di Compose `/app/storage`) adalah
  volume persisten untuk file asli dokumen yang diunggah.
- Di produksi mount volume (`rag_storage` atau bind mount/object storage
  via reverse proxy host). Jangan gunakan filesystem ephemeral container.
- Struktur: file disimpan di `STORAGE_DIR` dengan nama acak UUID dari
  helper upload terpusat (`src/helpers/upload.rs`, mis. `<uuid>.<ext>`).
  Kolom `rag_documents.storage_path` menyimpan nama file tersebut; worker
  dan proses hapus dokumen me-resolve-nya lewat helper yang sama.
  File dihapus saat dokumen dihapus (best-effort).

## 6. Provider AI

Ollama:
- Jalankan Ollama di host/jaringan internal (`OLLAMA_BASE_URL`), jangan
  publik ke internet. `ollama pull nomic-embed-text` dan model LLM.
- Atau konfigurasi per-tenant melalui `POST /api/web/rag/providers`
  (`kind`: `llm|embedding|reranker`, `provider`: `ollama|openai_compatible`).
  API key disimpan terenkripsi dan tidak pernah dikembalikan di response.

Cloud (OpenAI-compatible):
- `OPENAI_BASE_URL=https://api.openai.com/v1`, `OPENAI_API_KEY=...`,
  `OPENAI_EMBED_MODEL`, `OPENAI_EMBED_DIMENSIONS=1536`, `OPENAI_LLM_MODEL`.
- `base_url` untuk provider `openai_compatible` **harus diakhiri `/v1`**
  (prefix versi API). Aplikasi menambahkan `chat/completions`, `embeddings`,
  `models`, dan `rerank` langsung setelah `base_url`.
- Contoh Sumopod (gateway OpenAI-compatible):

  ```json
  POST /api/web/rag/providers
  {
    "kind": "llm",
    "provider": "openai_compatible",
    "label": "sumopod",
    "base_url": "https://ai.sumopod.com/v1",
    "api_key": "sk-...",
    "model": "<nama-model-sumopod>",
    "is_default": true
  }
  ```

  Lalu cek dengan `POST /api/web/rag/providers/test`
  (`{"provider_config_id": "<id>"}`). Jika Sumopod tidak menyediakan
  endpoint `/embeddings` atau `/models`, gunakan kind `llm` saja dan
  tetap pakai embedding lain (Ollama/OpenAI) untuk embedding space.
  Pastikan dimensi embedding yang dikembalikan sama dengan `dimensions`
  pada embedding space.
- Embedding space tidak boleh memakai model/dimensi berbeda dari vektor
  yang sudah terindeks (sistem menolak mismatch; reseed wajib re-index).

Reranker opsional: `RERANKER_BASE_URL`, `RERANKER_MODEL`, `RERANKER_API_KEY`.

Pemeriksaan kesehatan provider tersedia via `GET /api/web/rag/providers/health`
dan `POST /api/web/rag/providers/test` (tenant-scoped).

## 7. Reverse Proxy (Nginx/Traefik/Caddy)

- Terminasi TLS di proxy; teruskan `Host`, `X-Forwarded-For`,
  `X-Forwarded-Proto`.
- **SSE** (`POST /api/web/rag/chat/stream`): matikan buffering, contoh Nginx:

```nginx
location /api/web/rag/chat/stream {
    proxy_pass http://127.0.0.1:3040;
    proxy_http_version 1.1;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_buffering off;
    proxy_cache off;
    proxy_read_timeout 300s;
}
```

Aplikasi sudah mengirim `Cache-Control: no-cache` dan
`X-Accel-Buffering: no` pada response SSE.

- Batas ukuran body upload di Nginx harus >= `RAG_UPLOAD_MAX_BYTES`
  (mis. `client_max_body_size 30m;`).
- Health check proxy: `GET /health` (status `ok`/`degraded`, cek DB).
- Swagger UI: `/swagger-ui`, OpenAPI JSON: `/api-docs/openapi.json`.

## 8. Coolify

1. Buat project & resource **Docker Compose** dari repo ini.
2. Tambahkan environment variables dari `.env` (bagian 2) di tab
   Environment Coolify; jangan commit `.env`.
3. Hapus mapping port `db` (dan `redis` jika dipakai) dari compose
   produksi; Coolify hanya perlu mengekspos `app:3040` (domain + TLS
   otomatis via Traefik Coolify). Untuk Compose di Coolify, beri label
   domain pada service `app` atau arahkan proxy Coolify ke `app:3040`.
4. Pastikan volume `rag_pg_data` dan `rag_storage` terpasang persisten
   (named volume atau bind mount Coolify).
5. Jalankan `migrate` (service one-shot dengan `depends_on` sudah
   terkonfigurasi - `app` menunggu `migrate` selesai sukses).
6. Health check Coolify: path `/health`, port `3040`.
7. Ollama: jalankan sebagai resource terpisah (tanpa domain publik)
   dalam network Coolify yang sama, lalu set `OLLAMA_BASE_URL=http://<service-ollama>:11434`.
8. Simpan `APP_ENCRYPTION_KEY` dan `JWT_SECRET` di secrets Coolify;
   backup keduanya di tempat aman (key hilang = API key provider tidak
   dapat didekripsi).

## 9. Health Checks & Logging

- `GET /health` memeriksa koneksi database (dan komponen opsional) -
  dipakai `HEALTHCHECK` Docker dan Coolify.
- Container logs ke stdout/stderr (`docker compose logs -f app`),
  dirotasi oleh driver log Docker/Coolify.
- Worker mencatat error ekstraksi/embedding tanpa membocorkan konten
  atau secret; kegagalan sementara di-retry dengan backoff
  (30/120/480/1800 detik).

## 10. Backup & Restore

- **Database** (wajib, termasuk vektor):

```bash
docker exec rag_db pg_dump -U rag -d rag_db -Fc > rag_db_$(date +%F).dump
# restore:
docker exec -i rag_db pg_restore -U rag -d rag_db --clean --if-exists < rag_db_YYYY-MM-DD.dump
```

- **Storage** (file asli dokumen): backup volume `rag_storage` /
  `STORAGE_DIR` (rsync/snapshot volume). Dokumen dapat di-reindex dari
  file asli, tetapi file yang hilang tidak dapat direkonstruksi dari DB.
- **Secret**: simpan `APP_ENCRYPTION_KEY` dan `JWT_SECRET` di password
  manager; tanpa `APP_ENCRYPTION_KEY` API key provider tidak dapat
  didekripsi.
- Uji restore berkala di lingkungan terpisah.

## 11. Checklist Produksi

- [ ] `.env` produksi tidak berisi default dev; `JWT_SECRET` &
      `APP_ENCRYPTION_KEY` acak dan tersimpan aman.
- [ ] Port `db`/`redis`/Ollama tidak dipublikasikan ke internet.
- [ ] `CORS_ALLOWED_ORIGINS` hanya origin frontend produksi.
- [ ] Migrasi dijalankan dan `SUPER_ADMIN` seed aman (ganti password).
- [ ] `RAG_EMBEDDING_ENABLED=true`, model & dimensi embedding konsisten
      dengan allowlist (`384/768/1024/1536`).
- [ ] Volume `rag_pg_data` dan `rag_storage` persisten + backup terjadwal.
- [ ] Reverse proxy meneruskan SSE tanpa buffering.
- [ ] `/health` hijau; log terpantau.
