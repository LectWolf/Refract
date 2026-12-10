# Stage 1: Build Frontend Console
FROM node:22-alpine AS web-builder
WORKDIR /app/web
RUN corepack enable
COPY web/package.json web/pnpm-lock.yaml web/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY web/ ./
RUN pnpm build

# Stage 2: Cache compiled Rust dependencies independently of source changes.
FROM rust:1-bookworm AS rust-base
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
    libssl-dev \
    ca-certificates \
  && rm -rf /var/lib/apt/lists/*
RUN cargo install cargo-chef --version 0.1.78 --locked

FROM rust-base AS rust-planner
COPY Cargo.toml Cargo.lock ./
COPY crates/ ./crates/
COPY tests/ ./tests/
RUN cargo chef prepare --recipe-path recipe.json

FROM rust-base AS rust-builder
COPY --from=rust-planner /app/recipe.json ./
RUN cargo chef cook --release --locked -p refract-server --recipe-path recipe.json
COPY Cargo.toml Cargo.lock ./
COPY crates/ ./crates/
COPY migrations/ ./migrations/
COPY tests/ ./tests/
RUN cargo build --release --locked -p refract-server

# Stage 3: Minimal Runtime Image
FROM debian:bookworm-slim AS runtime
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    tzdata \
    gzip \
  && rm -rf /var/lib/apt/lists/* \
  && useradd -m -u 10001 -s /bin/sh refract \
  && mkdir -p /app/data \
  && chown -R refract:refract /app

# Per-node Clash transport. Keep its API and proxy listeners on loopback.
RUN curl -fsSL https://github.com/MetaCubeX/mihomo/releases/download/v1.19.34/mihomo-linux-amd64-compatible-v1.19.34.gz -o /tmp/mihomo.gz \
  && echo '2763f5b414527f7baf6dc57e3f82f3ab561eedf34bfd7c2f2cde1f7e592efe06  /tmp/mihomo.gz' | sha256sum -c - \
  && gzip -dc /tmp/mihomo.gz > /usr/local/bin/mihomo \
  && chmod 755 /usr/local/bin/mihomo \
  && rm /tmp/mihomo.gz

COPY --from=rust-builder /app/target/release/refract-server /app/refract-server
COPY --from=web-builder /app/web/dist /app/web/dist
COPY --from=rust-builder /app/migrations /app/migrations

ENV REFRACT_LISTEN_ADDR=0.0.0.0:5173 \
    REFRACT_WEB_DIR=/app/web/dist \
    REFRACT_LOCAL_LOGS_PATH=/app/data/usage_logs.json

USER refract
EXPOSE 5173

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
  CMD curl -fsS http://127.0.0.1:5173/healthz || exit 1

ENTRYPOINT ["/app/refract-server"]
