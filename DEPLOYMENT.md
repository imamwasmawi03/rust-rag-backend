# Deployment ke VPS Production

Target: **https://api-rag.trixora.id**

Pipeline GitHub Actions (`.github/workflows/deploy.yml`) berjalan otomatis saat
push ke `main`:

```text
push main
   └─ quality      : cargo fmt / clippy / build / test (PostgreSQL + pgvector)
      └─ build-image: build Docker image -> push GHCR (tag sha-<commit>, main, latest)
         └─ deploy  : SSH ke VPS -> pull image by digest -> migrate -> up app
                      -> health check lokal (127.0.0.1:3040) -> health check publik
```

File pendukung yang dipakai di server:

| File | Fungsi |
|---|---|
| `docker-compose.prod.yml` | Compose produksi: image dari GHCR, DB tanpa port publik, app bind loopback |
| `.env.production.example` | Template environment (salin jadi `.env.production`) |
| `deploy/nginx/api-rag.trixora.id.conf` | Reverse proxy + TLS + SSE tanpa buffering |
| `deploy/setup-vps.sh` | Bootstrap VPS sekali jalan (Docker, UFW, direktori) |

---

## Urutan langkah (sekali setup, lalu otomatis)

### 1. Prasyarat

- VPS Ubuntu 22.04/24.04 atau Debian 12, minimal **2 vCPU / 4 GB RAM / 40 GB disk**
  (build image dilakukan di GitHub, jadi VPS hanya menjalankan container; 2 GB
  cukup untuk app + PostgreSQL, tapi embedding/worker butuh ruang lebih).
- Domain `api-rag.trixora.id` yang bisa diatur DNS-nya.
- Akses SSH dengan **key** (bukan password) dan user ber-`sudo`.
- Repo GitHub: `imamwasmawi03/rust-rag-backend`.

### 2. Arahkan DNS

Buat record di DNS provider:

| Type | Name | Value | TTL |
|---|---|---|---|
| `A` | `api-rag` | `<IP_VPS>` | 300 |

Cek propagasi:

```bash
nslookup api-rag.trixora.id 8.8.8.8
# atau
dig +short api-rag.trixora.id
```

Sertifikat TLS (`certbot`) akan gagal selama DNS belum mengarah ke VPS, jadi
jangan lewati langkah ini.

### 3. Bootstrap VPS

Upload skrip lalu jalankan:

```bash
# dari komputer lokal
scp deploy/setup-vps.sh <user>@<IP_VPS>:/tmp/

# di VPS
bash /tmp/setup-vps.sh
```

Skrip memasang Docker + compose plugin, membuat `/opt/rust-rag-backend`,
mengaktifkan UFW (hanya 22/80/443), dan menyiapkan webroot ACME.

> Setelah skrip, logout/login sekali agar user masuk grup `docker`
> (atau sementara pakai `sudo docker`).

### 4. Siapkan direktori & environment di VPS

```bash
# dari komputer lokal (folder repo)
scp docker-compose.prod.yml <user>@<IP_VPS>:/opt/rust-rag-backend/
scp deploy/nginx/api-rag.trixora.id.conf <user>@<IP_VPS>:/opt/rust-rag-backend/
scp .env.production.example <user>@<IP_VPS>:/opt/rust-rag-backend/
```

Di VPS:

```bash
cd /opt/rust-rag-backend
cp .env.production.example .env.production
chmod 600 .env.production
nano .env.production
```

Nilai yang **wajib** diisi:

```dotenv
APP_ENV=production
POSTGRES_PASSWORD=<openssl rand -base64 24 | tr -d '/+='>
JWT_SECRET=<openssl rand -base64 48>
APP_ENCRYPTION_KEY=<openssl rand -base64 32>     # tepat 32 byte
CORS_ALLOWED_ORIGINS=https://trixora.id,https://www.trixora.id
RAG_EMBEDDING_ENABLED=true
```

Opsional:

```dotenv
SUPER_ADMIN_EMAIL=admin@trixora.id
SUPER_ADMIN_PASSWORD=<password kuat, min 12 karakter>
```

Catatan:
- Jangan pernah commit `.env.production` (sudah masuk `.gitignore`).
- `APP_ENCRYPTION_KEY` mengenkripsi API key provider. Simpan di password
  manager; bila hilang, semua API key tersimpan tidak dapat didekripsi.
- Provider AI (`llm`/`embedding`/`reranker`, hanya `openai_compatible`)
  dikonfigurasi masing-masing tenant lewat `/api/web/rag/providers`; tidak ada
  provider default dari environment dan tidak ada dukungan Ollama.
- File ini di-`source` oleh skrip deploy (POSIX shell), jadi **nilai yang
  mengandung spasi harus diberi tanda kutip**, mis. `SUPER_ADMIN_NAME="Super Admin"`.
- `APP_ENV`, `APP_HOST`, `APP_PORT`, `DATABASE_URL`, dan `STORAGE_DIR` sudah
  di-override oleh `docker-compose.prod.yml`; nilai di `.env.production`
  untuk variabel itu hanya dipakai saat interpolasi.
- Lakukan langkah 5 (Nginx + TLS) **sebelum** deploy pertama dari Actions,
  karena job deploy juga memverifikasi `https://api-rag.trixora.id/health`.

### 5. Nginx + TLS

```bash
sudo apt-get install -y nginx certbot python3-certbot-nginx
sudo cp /opt/rust-rag-backend/api-rag.trixora.id.conf /etc/nginx/sites-available/
sudo ln -sf /etc/nginx/sites-available/api-rag.trixora.id.conf /etc/nginx/sites-enabled/
sudo rm -f /etc/nginx/sites-enabled/default
sudo nginx -t && sudo systemctl reload nginx
sudo certbot --nginx -d api-rag.trixora.id
```

Verifikasi pembaruan sertifikat otomatis:

```bash
sudo systemctl list-timers | grep certbot
sudo certbot renew --dry-run
```

### 6. Set GitHub Secrets & Variables

**Settings → Secrets and variables → Actions → Secrets:**

| Secret | Nilai |
|---|---|
| `PRODUCTION_HOST` | IP atau hostname VPS |
| `PRODUCTION_USER` | user SSH (harus bisa `docker`) |
| `PRODUCTION_SSH_KEY` | isi private key (mis. `~/.ssh/id_ed25519`) |
| `GHCR_TOKEN` (opsional) | PAT `read:packages` bila image privat |
| `GHCR_USERNAME` (opsional) | username GitHub pemilik PAT |

**Variables:**

| Variable | Default | Keterangan |
|---|---|---|
| `PRODUCTION_PATH` | `/opt/rust-rag-backend` | folder deploy |
| `PRODUCTION_URL` | `https://api-rag.trixora.id` | domain publik |
| `PRODUCTION_SSH_PORT` | `22` | port SSH |

Membuat key khusus deploy di VPS:

```bash
ssh-keygen -t ed25519 -C "github-actions@api-rag" -f ~/.ssh/gha_deploy -N ""
cat ~/.ssh/gha_deploy.pub >> ~/.ssh/authorized_keys
# isi SECRET PRODUCTION_SSH_KEY dengan isi ~/.ssh/gha_deploy (private key)
```

### 7. Deploy pertama

Push ke `main` (atau jalankan `workflow_dispatch` dari tab Actions). Urutan
yang dilakukan otomatis:

1. `docker compose -f docker-compose.prod.yml up -d db`
2. `docker pull <image>@sha256:<digest>`
3. `docker compose ... run --rm migrate`
4. `docker compose ... up -d --no-deps --remove-orphans app`
5. Health check `http://127.0.0.1:3040/health` lalu `https://api-rag.trixora.id/health`

Deploy manual (bila Actions belum siap):

```bash
cd /opt/rust-rag-backend
export RAG_IMAGE=ghcr.io/imamwasmawi03/rust-rag-backend:latest
docker compose -f docker-compose.prod.yml run --rm migrate
docker compose -f docker-compose.prod.yml up -d
```

### 8. Verifikasi

```bash
curl -fsS https://api-rag.trixora.id/health
# {"status":"ok","database":"ok","version":"0.1.0","uptime_secs":...}

curl -fsS https://api-rag.trixora.id/api-docs/openapi.json | head -c 200
# Swagger UI: https://api-rag.trixora.id/swagger-ui
```

Test registrasi + login:

```bash
curl -X POST https://api-rag.trixora.id/api/web/auth/register \
  -H "Content-Type: application/json" \
  -d '{"full_name":"Admin","email":"admin@trixora.id","password":"rahasia12345"}'
```

---

## Operasional

### Lihat log

```bash
cd /opt/rust-rag-backend
docker compose -f docker-compose.prod.yml logs -f app
docker compose -f docker-compose.prod.yml ps
```

### Restart / stop

```bash
docker compose -f docker-compose.prod.yml restart app
docker compose -f docker-compose.prod.yml down        # data tetap (named volume)
```

### Backup database

```bash
docker exec rag_db pg_dump -U rag -d rag_db -Fc > /root/backup/rag_db_$(date +%F).dump
```

Jadwalkan dengan cron harian:

```cron
0 2 * * * docker exec rag_db pg_dump -U rag -d rag_db -Fc > /root/backup/rag_db_$(date +\%F).dump
```

### Backup storage dokumen

```bash
docker run --rm -v rag-engine_rag_storage:/data -v /root/backup:/backup \
  alpine tar czf /backup/storage_$(date +%F).tar.gz -C /data .
```

### Restore

```bash
docker compose -f docker-compose.prod.yml stop app
docker exec -i rag_db pg_restore -U rag -d rag_db --clean --if-exists < /root/backup/rag_db_YYYY-MM-DD.dump
docker compose -f docker-compose.prod.yml start app
```

### Rollback ke versi sebelumnya

Setiap commit menghasilkan tag `sha-<commit>` yang immutable:

```bash
cd /opt/rust-rag-backend
export RAG_IMAGE=ghcr.io/imamwasmawi03/rust-rag-backend:sha-<commit-lama>
docker compose -f docker-compose.prod.yml up -d --no-deps app
```

Catatan: migrasi database bersifat maju (forward-only). Rollback image tidak
membatalkan migrasi; bila perubahan schema tidak kompatibel, siapkan migrasi
pemulih sebelum rollback.

---

## Troubleshooting

| Gejala | Penyebab umum | Solusi |
|---|---|---|
| Job `deploy` gagal di "Pull image" | server belum login GHCR / image privat | isi `GHCR_TOKEN` + `GHCR_USERNAME` |
| `Permission denied` saat SSH | public key belum ada di `authorized_keys` | tambahkan `gha_deploy.pub` |
| `docker: permission denied` | user belum di grup docker | `sudo usermod -aG docker $USER` lalu login ulang |
| `POSTGRES_PASSWORD kosong` | `.env.production` belum diisi | isi variabel di VPS |
| Health check lokal gagal | DB belum siap / config salah | `docker compose ... logs app` |
| Health check publik gagal | DNS/TLS/Nginx | `dig`, `sudo nginx -t`, `curl -I https://...` |
| `502 Bad Gateway` | app belum jalan / port beda | cek `APP_PORT` di `.env.production` dan upstream Nginx |
| SSE terputus | buffering proxy | pastikan blok `location = /api/web/rag/chat/stream` terpakai |
| Upload gagal 413 | limit Nginx | `client_max_body_size 30m;` (harus ≥ `RAG_UPLOAD_MAX_BYTES`) |
| Sertifikat habis | certbot timer mati | `sudo systemctl enable --now certbot.timer` |

---

## Checklist produksi

- [ ] DNS `api-rag.trixora.id` → IP VPS
- [ ] Docker + compose plugin terpasang, UFW aktif (22/80/443)
- [ ] `.env.production` berisi secret acak, `APP_ENV=production`, `chmod 600`
- [ ] Nginx + TLS aktif, SSE tanpa buffering, `client_max_body_size` ≥ 25 MB
- [ ] GitHub Secrets/Variables terisi, deploy sukses, `/health` = `ok`
- [ ] Port `3040` hanya bind `127.0.0.1`; DB tanpa port publik
- [ ] Backup database + volume storage terjadwal dan **diuji restore**
- [ ] `JWT_SECRET` & `APP_ENCRYPTION_KEY` tersimpan di password manager
- [ ] Password SUPER_ADMIN (bila di-seed) sudah diganti
