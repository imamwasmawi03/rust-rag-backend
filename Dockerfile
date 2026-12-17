
# ==========================================
# BUILD STAGE
# ==========================================
FROM rust:1-slim-bookworm AS builder

WORKDIR /app

# Dependencies required during compilation
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        pkg-config \
        curl \
        ca-certificates \
        unzip \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock ./
COPY entity ./entity
COPY migration ./migration
COPY src ./src

# Compile Rust workspace
RUN cargo build --release --workspace


# ==========================================
# RUNTIME STAGE
# ==========================================
FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home rag

WORKDIR /app

COPY --from=builder /app/target/release/rag_api /app/rag_api
COPY --from=builder /app/target/release/migration /app/migrate

RUN mkdir -p /app/storage \
    && chown -R rag:rag /app

USER rag

EXPOSE 3040

HEALTHCHECK --interval=15s --timeout=5s --start-period=20s --retries=5 \
    CMD curl -fsS http://127.0.0.1:3040/health || exit 1

CMD ["/app/rag_api"]
