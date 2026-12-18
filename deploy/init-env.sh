#!/usr/bin/env bash
# Isi otomatis secret di .env.production (jalankan di VPS, di folder deploy).
#
#   bash deploy/init-env.sh                 # dari .env.production.example
#   bash deploy/init-env.sh .env.production .env.production.example
#
# Perilaku:
#   - Jika .env.production belum ada, disalin dari template.
#   - POSTGRES_PASSWORD, JWT_SECRET, APP_ENCRYPTION_KEY digenerate dengan
#     openssl HANYA bila masih kosong atau masih placeholder "GANTI_...".
#     Nilai yang sudah terisi TIDAK ditimpa (aman dijalankan berulang).
#   - File di-chmod 600.
#
# CORS_ALLOWED_ORIGINS tidak digenerate: isi manual dengan origin frontend
# produksi, mis. https://trixora.id,https://www.trixora.id

set -euo pipefail

ENV_FILE="${1:-.env.production}"
TEMPLATE="${2:-.env.production.example}"

log() { echo "[init-env] $*"; }

if ! command -v openssl >/dev/null 2>&1; then
  echo "openssl tidak ditemukan. Install: sudo apt-get install -y openssl" >&2
  exit 1
fi

if [ ! -f "$ENV_FILE" ]; then
  if [ ! -f "$TEMPLATE" ]; then
    echo "Template '$TEMPLATE' tidak ada dan '$ENV_FILE' belum dibuat." >&2
    exit 1
  fi
  cp "$TEMPLATE" "$ENV_FILE"
  log "Dibuat $ENV_FILE dari $TEMPLATE"
fi

chmod 600 "$ENV_FILE"

get_kv() {
  awk -F= -v k="$1" '$1==k{sub(/^[^=]*=/,"");print;exit}' "$ENV_FILE"
}

set_kv() {
  local key="$1" value="$2"
  if grep -q "^${key}=" "$ENV_FILE"; then
    awk -v k="$key" -v v="$value" -F= 'BEGIN{OFS="="} $1==k{print k"="v; next} {print}' \
      "$ENV_FILE" > "${ENV_FILE}.tmp"
    mv "${ENV_FILE}.tmp" "$ENV_FILE"
  else
    printf '%s=%s\n' "$key" "$value" >> "$ENV_FILE"
  fi
}

ensure_secret() {
  local key="$1" generator="$2" current
  current="$(get_kv "$key")"
  if [ -z "$current" ] || [[ "$current" == GANTI_* ]]; then
    set_kv "$key" "$($generator)"
    log "generate $key"
  else
    log "pertahankan $key (sudah terisi)"
  fi
}

gen_db_password() { openssl rand -base64 24 | tr -d '/+=\n'; }
gen_jwt() { openssl rand -base64 48 | tr -d '\n'; }
gen_enc_key() { openssl rand -base64 32 | tr -d '\n'; }

ensure_secret POSTGRES_PASSWORD gen_db_password
ensure_secret JWT_SECRET gen_jwt
ensure_secret APP_ENCRYPTION_KEY gen_enc_key

chmod 600 "$ENV_FILE"

# ---- Verifikasi hasil ----
errors=0
jwt_len=$(printf '%s' "$(get_kv JWT_SECRET)" | wc -c | tr -d ' ')
enc_len=$(printf '%s' "$(get_kv APP_ENCRYPTION_KEY)" | wc -c | tr -d ' ')
db_len=$(printf '%s' "$(get_kv POSTGRES_PASSWORD)" | wc -c | tr -d ' ')

if [ "$jwt_len" -lt 32 ]; then
  echo "JWT_SECRET terlalu pendek ($jwt_len karakter, minimal 32)" >&2
  errors=1
fi
# base64 32 byte = 44 karakter
if [ "$enc_len" -ne 44 ]; then
  echo "APP_ENCRYPTION_KEY harus 44 karakter base64 dari 32 byte (sekarang $enc_len)" >&2
  errors=1
fi
if [ "$db_len" -lt 16 ]; then
  echo "POSTGRES_PASSWORD terlalu pendek ($db_len karakter)" >&2
  errors=1
fi

app_env="$(get_kv APP_ENV)"
if [ "$app_env" != "production" ]; then
  echo "APP_ENV masih '$app_env' (disarankan 'production')" >&2
fi

cors="$(get_kv CORS_ALLOWED_ORIGINS)"
if [ -z "$cors" ] || [[ "$cors" == *localhost* ]] || [[ "$cors" == *"*"* ]]; then
  echo "CORS_ALLOWED_ORIGINS belum produksi: '$cors'" >&2
  echo "  -> isi manual, mis. https://trixora.id,https://www.trixora.id" >&2
fi

if [ "$errors" -ne 0 ]; then
  echo "Ada nilai yang belum valid di $ENV_FILE" >&2
  exit 1
fi

log "Selesai. Ringkasan (nilai disamarkan):"
printf '  JWT_SECRET          : %s... (%s char)\n' "$(printf '%s' "$(get_kv JWT_SECRET)" | cut -c1-6)" "$jwt_len"
printf '  APP_ENCRYPTION_KEY  : %s... (%s char)\n' "$(printf '%s' "$(get_kv APP_ENCRYPTION_KEY)" | cut -c1-6)" "$enc_len"
printf '  POSTGRES_PASSWORD   : %s... (%s char)\n' "$(printf '%s' "$(get_kv POSTGRES_PASSWORD)" | cut -c1-4)" "$db_len"
printf '  CORS_ALLOWED_ORIGINS: %s\n' "$cors"
echo
log "Langkah berikutnya:"
echo "  1) Periksa seluruh isi:  nano $ENV_FILE"
echo "  2) Deploy:               export RAG_IMAGE=ghcr.io/imamwasmawi03/rust-rag-backend:latest"
echo "                           docker compose -f docker-compose.prod.yml run --rm migrate"
echo "                           docker compose -f docker-compose.prod.yml up -d"
