#!/usr/bin/env bash
# Bootstrap awal VPS (Ubuntu 22.04/24.04 atau Debian 12) untuk rust-rag-backend.
# Jalankan SEKALI sebagai user dengan sudo:
#   bash deploy/setup-vps.sh
#
# Yang dilakukan:
#   1. Install Docker Engine + plugin compose
#   2. Buat direktori deploy (/opt/rust-rag-backend)
#   3. Firewall UFW: 22, 80, 443 saja
#   4. Siapkan direktori webroot untuk ACME Certbot
#   5. Cek Docker berjalan
#
# TIDAK mengisi .env.production dan tidak menjalankan container;
# langkah itu manual karena berisi secret.

set -euo pipefail

DEPLOY_PATH="${DEPLOY_PATH:-/opt/rust-rag-backend}"
DOMAIN="${DOMAIN:-api-rag.trixora.id}"

log() { echo "[setup] $*"; }

if ! command -v sudo >/dev/null 2>&1; then
  echo "Butuh sudo. Jalankan sebagai user biasa yang punya sudo." >&2
  exit 1
fi

log "Update paket dasar"
sudo apt-get update -y
sudo apt-get install -y ca-certificates curl gnupg ufw git

if ! command -v docker >/dev/null 2>&1; then
  log "Install Docker Engine + compose plugin"
  sudo install -m 0755 -d /etc/apt/keyrings
  curl -fsSL https://download.docker.com/linux/"$(. /etc/os-release && echo "$ID")"/gpg \
    | sudo gpg --dearmor --yes -o /etc/apt/keyrings/docker.gpg
  sudo chmod a+r /etc/apt/keyrings/docker.gpg
  echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.gpg] \
https://download.docker.com/linux/$(. /etc/os-release && echo "$ID") \
$(. /etc/os-release && echo "$VERSION_CODENAME") stable" \
    | sudo tee /etc/apt/sources.list.d/docker.list >/dev/null
  sudo apt-get update -y
  sudo apt-get install -y docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin
else
  log "Docker sudah terpasang: $(docker --version)"
fi

if ! id -nG "$USER" | tr ' ' '\n' | grep -x docker >/dev/null; then
  log "Tambahkan $USER ke grup docker (perlu login ulang agar aktif)"
  sudo usermod -aG docker "$USER" || true
fi

log "Aktifkan Docker saat boot"
sudo systemctl enable --now docker

log "Siapkan direktori deploy: $DEPLOY_PATH"
sudo mkdir -p "$DEPLOY_PATH"
sudo chown -R "$USER":"$USER" "$DEPLOY_PATH"

log "Siapkan webroot ACME: /var/www/html"
sudo mkdir -p /var/www/html
sudo chown -R www-data:www-data /var/www/html

log "Konfigurasi firewall UFW (22, 80, 443)"
sudo ufw allow OpenSSH >/dev/null 2>&1 || sudo ufw allow 22/tcp
sudo ufw allow 80/tcp
sudo ufw allow 443/tcp
sudo ufw --force enable

log "Verifikasi Docker Compose"
docker compose version

cat <<EOF

============================================================
Bootstrap selesai. Langkah manual berikutnya:

1) (Opsional) Login ulang agar grup docker aktif, atau pakai sudo docker.
2) Salin file deploy ke server:
     scp docker-compose.prod.yml .env.production.example \\
         <user>@<ip>:$DEPLOY_PATH/
3) Buat environment produksi:
     cd $DEPLOY_PATH
     cp .env.production.example .env.production
     nano .env.production   # isi JWT_SECRET, APP_ENCRYPTION_KEY, POSTGRES_PASSWORD, CORS
4) Install Nginx + sertifikat TLS:
     sudo apt-get install -y nginx certbot python3-certbot-nginx
     sudo cp api-rag.trixora.id.conf /etc/nginx/sites-available/$DOMAIN
     sudo ln -sf /etc/nginx/sites-available/$DOMAIN /etc/nginx/sites-enabled/
     sudo rm -f /etc/nginx/sites-enabled/default
     sudo nginx -t && sudo systemctl reload nginx
     sudo certbot --nginx -d $DOMAIN
5) Jalankan deploy pertama dari GitHub Actions
   (push ke main) atau manual:
     export RAG_IMAGE=ghcr.io/<owner>/rust-rag-backend:latest
     docker compose -f docker-compose.prod.yml run --rm migrate
     docker compose -f docker-compose.prod.yml up -d
6) Cek: curl -fsS https://$DOMAIN/health
============================================================
EOF
