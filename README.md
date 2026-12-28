<div align="center">

# Refract

**High-Performance Multi-Protocol AI API Gateway & Commercial Console**

[![Version](https://img.shields.io/badge/version-v0.1.1.1-0ea5e9?style=flat-square)](https://github.com/LectWolf/Refract/releases)
[![Rust](https://img.shields.io/badge/Rust-2024_Edition-f97316?style=flat-square&logo=rust)](https://www.rust-lang.org/)
[![React](https://img.shields.io/badge/React-19_%2B_Vite_6-3b82f6?style=flat-square&logo=react)](https://react.dev/)
[![PostgreSQL](https://img.shields.io/badge/PostgreSQL-19-336791?style=flat-square&logo=postgresql)](https://www.postgresql.org/)
[![Redis](https://img.shields.io/badge/Redis-8-dc2626?style=flat-square&logo=redis)](https://redis.io/)
[![GHCR](https://img.shields.io/badge/GHCR-ghcr.io%2Flectwolf%2Frefract-22c55e?style=flat-square&logo=docker)](https://github.com/LectWolf/Refract/pkgs/container/refract)
[![License: MIT](https://img.shields.io/badge/License-MIT-a855f7?style=flat-square)](LICENSE)

Refract is a single-port, Rust-powered AI relay gateway and commercial management console supporting seamless fast-path passthrough, lossless cross-protocol transcoding, multi-pool primary/backup failover, OAuth `5h` / `7d` quota tracking, and 5-dimensional CNY billing.

[Architecture](#-architecture) · [Protocol Matrix](#-protocol-matrix) · [Screenshots](#-console-preview) · [Quick Start](#-quick-start) · [Configuration](#-environment-variables) · [Release](#-automated-builds--ghcr)

</div>

---

## Key Capabilities

- **Dual-Engine Scheduling (`FastPath` + `Canonical IR`)**
  - **Zero-Copy FastPath**: Identical ingress/upstream protocols stream verbatim with passive SSE side-tap telemetry (`TTFT`, decode `tok/s`, cache hit/creation metrics).
  - **Lossless Cross-Protocol IR**: Bidirectional translation across OpenAI Chat Completions, OpenAI Responses (including `/v1/responses/compact` remote compaction & `web_search` billing), Anthropic Messages (thinking signatures & prompt cache), and Google Gemini native endpoints.
- **Resilient Upstream Pool & OAuth Subscription Management**
  - Priority & weighted scheduling with pre-first-byte `5xx` / `429` automatic failover and timed `5m -> 10m` primary recovery probing.
  - PKCE browser authorization and refresh token exchange for ChatGPT/Codex, Claude, and Antigravity accounts, with quota and expiry tracking where available.
  - Per-account outbound routing: Direct, Static HTTP/SOCKS5 proxies, or Clash/Mihomo subscription groups with live latency testing.
- **Commercial Billing, Pricing & Risk Control**
  - Strict `403` pricing gate preventing unpriced model leaks, supporting shared aliases, per-model/per-group overrides, peak/off-peak UTC+8 multipliers, long-context length tiers, image resolution tiers, and `web_search` call fees.
  - `sk-` 64-char hex API keys, Alipay RSA2 / Epay online recharge & admin refund verification, redeem codes, invite affiliate (AFF) tracking, and User Self-Managed Accounts (`我的账号`).
  - Automatic request rectifier (thinking signature & budget constraints) and Cyber risk-control session isolation.
- **Flexible Storage Architecture**
  - Runs out of the box in zero-dependency local mode (JSON persistence) or scales seamlessly with **PostgreSQL 18** (`migrations/0001_init.sql`, `0002_full_runtime_state.sql`) + **Redis 8** for atomic concurrency, sticky sessions, rate limits, and distributed ledger flush.

---

## Architecture

```mermaid
flowchart LR
    Client["Client / SDK\n(OpenAI · Claude · Gemini)"] --> Edge["Refract Gateway (:5173)\nAuth · Rate Limit · Rectifier · 403 Price Gate"]
    Edge --> Router["Group & Account Router\nPrimary / Backup · Sticky Session · Cyber Block"]
    Router -->|Same Protocol Enabled| FastPath["FastPath Engine\nZero-Copy Stream + Side-Tap Usage"]
    Router -->|Cross-Protocol Required| IR["Canonical IR Codec\nLossless Request & SSE Translation"]
    FastPath --> Outbound["Outbound Pool\nDirect / Static Proxy / Mihomo"]
    IR --> Outbound
    Outbound --> Upstreams["Upstream Providers\nCodex / Claude / Antigravity OAuth · API Key Relays"]
    Edge --> Store["PostgreSQL 18 + Redis 8\n(or Zero-Dependency Local Store)"]
```

### Workspace Crates

| Crate | Responsibility |
| :--- | :--- |
| `crates/refract-ir` | Canonical IR types, stream barrier state machine, endpoint resolver, usage metrics |
| `crates/refract-codec` | Bidirectional OpenAI Chat / Responses / Compact, Anthropic Messages, Gemini & Image codecs |
| `crates/refract-router` | Multi-pool priority/weight scheduler and `5m -> 10m` failback state machine |
| `crates/refract-upstream` | OAuth PKCE & token refresh, rate-limit window probes, Mihomo/proxy client pool, HTTP driver |
| `crates/refract-store` | Exact nano-CNY pricing engine, PostgreSQL 18 ledger/state store, Redis 8 coordinator |
| `crates/refract-server` | Axum gateway router, request pipeline, billing, payment callbacks, static SPA hosting |
| `web/` | React 19 + TypeScript + Tailwind CSS 4 + Recharts commercial console |

---

## Protocol Matrix

| Ingress Endpoint | OpenAI Chat | OpenAI Responses | Anthropic Messages | Gemini Native |
| :--- | :---: | :---: | :---: | :---: |
| `POST /v1/chat/completions` | FastPath / IR | IR | IR | IR |
| `POST /v1/responses` | IR | FastPath / IR | IR | IR |
| `POST /v1/responses/compact` | - | FastPath | - | - |
| `POST /v1/messages` | IR | IR | FastPath / IR | IR |
| `POST /v1beta/models/*` | IR | IR | IR | FastPath / IR |
| `POST /v1/images/generations` & `/edits` | - | - | - | Image Codec |

---

## Console Preview

| Public Landing & Model Catalog | Channel Pool & OAuth Quota Windows |
| :---: | :---: |
| ![Landing](docs/screenshots/landing.png) | ![Channels](docs/screenshots/channels.png) |

| Model Pricing & Multi-Tier Rules | System Settings & Release Updater |
| :---: | :---: |
| ![Pricing](docs/screenshots/pricing.png) | ![Version](docs/screenshots/settings-version.png) |

---

## Quick Start

### 1. Docker Compose (Recommended for Production)

Deploy **Refract + PostgreSQL 18 + Redis 8** with prebuilt GHCR images:

```bash
git clone https://github.com/LectWolf/Refract.git
cd Refract
cp .env.example .env
# Edit .env to set strong credentials (REFRACT_ADMIN_TOKEN, POSTGRES_PASSWORD, REFRACT_DEFAULT_ADMIN_PASSWORD)
docker compose up -d
```

Once healthy, open `http://localhost:5173` and sign in with `REFRACT_DEFAULT_ADMIN_EMAIL` and the password set before the first boot.

For application-only updates, keep the existing PostgreSQL major version and data mount. To move an existing database to PostgreSQL 19, use `pg_upgrade` or restore a logical backup into a new PostgreSQL 19 instance. See [the single-primary deployment guide](docs/single-primary-cutover.md) for using an existing 1Panel PostgreSQL and Redis installation behind an OpenResty ingress.

To upgrade the application in an existing Docker Compose deployment:

```bash
docker compose pull refract
docker compose up -d --no-deps refract
```

### 2. Local Development (Zero-Dependency Mode)

Refract can start directly without PostgreSQL or Redis using local JSON persistence (`.refract-local/`):

**Prerequisites:** Rust toolchain (`1.85+` / 2024 edition), Node.js `22+`, `pnpm`

```powershell
# 1. Build frontend console
pnpm --dir web install --frozen-lockfile
pnpm --dir web build

# 2. Run gateway + console on single port (:5173)
cargo run -p refract-server
```

Or run backend (`:8080`) + Vite HMR dev server (`:5173`) together using the helper script:

```powershell
./scripts/dev-local.ps1
```

To run local **PostgreSQL 18** (`:5433`) and **Redis 8** (`:6380`) alongside local Cargo runs:

```bash
docker compose -f docker-compose.local.yml up -d
```

### 3. Reverse Proxy (OpenResty / Nginx)

See [deploy/openresty/refract.conf.example](deploy/openresty/refract.conf.example) for a production SSE-friendly reverse proxy configuration forwarding `X-Forwarded-For` / `X-Real-IP` with buffering disabled.

---

## Environment Variables

| Variable | Default | Description |
| :--- | :--- | :--- |
| `REFRACT_LISTEN_ADDR` | `127.0.0.1:5173` | HTTP listen address (`0.0.0.0:5173` in containers) |
| `REFRACT_ADMIN_TOKEN` | `refract-local-admin` in local development | Bearer admin API token. Set a unique secret of at least 24 characters for production. |
| `REFRACT_DEFAULT_ADMIN_USERNAME` | `Admin` | Initial seeded admin display name |
| `REFRACT_DEFAULT_ADMIN_EMAIL` | `admin@refract.dev` | Initial seeded admin login email |
| `REFRACT_DEFAULT_ADMIN_PASSWORD` | `refract123456` in local development | Initial admin password. Production requires at least 12 characters to enable password login for the seeded admin. |
| `REFRACT_TRUSTED_PROXY_IPS` | *(unset)* | Comma-separated IP addresses of trusted reverse proxy connections. Loopback is trusted by default. |
| `DATABASE_URL` | *(unset)* | PostgreSQL connection URI; falls back to local file persistence if unset |
| `REDIS_URL` | *(unset)* | Redis connection URI; falls back to in-memory state if unset |
| `PG_MAX_CONNECTIONS` | `10` | Maximum PostgreSQL connection pool size |
| `REFRACT_WEB_DIR` | `web/dist` | Directory containing built frontend assets |
| `REFRACT_ANTIGRAVITY_CLI` | Unset | Absolute path to the official Antigravity CLI executable (v1.5.22 or newer) for the admin quota view |
| `REFRACT_ANTIGRAVITY_QUOTA_DIR` | Unset | Absolute path to a directory of per-account Antigravity quota snapshots, named by Refract account UUID |
| `REFRACT_LOCAL_LOGS_PATH` | `.refract-local/usage_logs.json` | Local fallback path for usage logs and sibling `site_state.json` |
| `LEDGER_BATCH_SIZE` | `100` | Async request ledger flush batch size |
| `LEDGER_FLUSH_MS` | `300` | Async request ledger flush interval (ms) |
| `MIHOMO_CONTROLLER_URL` | *(unset)* | Optional Mihomo/Clash controller API URL |
| `MIHOMO_CONTROLLER_SECRET` | *(unset)* | Optional Mihomo controller secret |
| `MIHOMO_MIXED_PROXY_URL` | *(unset)* | Optional Mihomo mixed outbound proxy URL |

### Antigravity quota on account cards

Use the official Antigravity CLI v1.5.22 or later, signed in as the Google account you want to monitor. Export a quota snapshot for the matching Refract account UUID.

```bash
python3 scripts/export-antigravity-quota.py --account-id ACCOUNT_UUID --directory /path/to/quota
```

Point `REFRACT_ANTIGRAVITY_QUOTA_DIR` at the snapshot directory. For Docker, make that directory readable inside the container and set the variable to its container path. If exports run under separate system accounts, publish the resulting files through a trusted operator or job to the snapshot directory. Each recurring export replaces the previous snapshot for its account. Administrators see the snapshot on the channel row, and owners of self-hosted accounts see it in My Accounts.

---

## Automated Builds & GHCR

- **Continuous Integration ([.github/workflows/ci.yml](.github/workflows/ci.yml))**: Runs `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `pnpm --dir web build` on every push and pull request targeting `main`.
- **Tagged Releases ([.github/workflows/release.yml](.github/workflows/release.yml))**: Pushing any tag matching `v*` (for example `v0.1.1.1`) automatically:
  1. Builds the multi-stage Docker image and pushes `ghcr.io/lectwolf/refract:<tag>` and `ghcr.io/lectwolf/refract:latest`.
  2. Builds the Linux `x86_64` release binary + static web bundle (`refract-<tag>-linux-x86_64.tar.gz` + `.sha256`).
  3. Publishes a GitHub Release with auto-generated release notes.

```bash
git tag -a v0.1.1.1 -m "Release v0.1.1.1"
git push origin v0.1.1.1
```

---

## Verification & Testing

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm --dir web build
```

---

## License

Released under the [MIT License](LICENSE).
