# AI Agent Information

This document contains architectural details, technical constraints, and conventions for working on the Reminders project.

## Architecture

- **Backend Stack**: Rust (edition 2021), Axum 0.8, Tokio, `reqwest` (rustls), `tokio-rusqlite` / `rusqlite` (bundled SQLite), `chrono`, `chrono-tz`, `ring`, `jsonwebtoken`, `cookie`, `tower-http`, `tracing`.
- **Frontend Stack**: React 19, TypeScript, Axios, Webpack 5 (custom `webpack.config.js`, no Vite/CRA), custom CSS design tokens (light/dark with `prefers-color-scheme` + manual toggle), inline SVGs.
- **Database & Migrations**: SQLite 3 (`reminders.db3` in `DB_FOLDER`) managed by a versioned migration runner in `backend/src/migrations.rs` with SQL files in `backend/migrations/` embedded via `include_str!` and tracked in `schema_migrations` with SHA-256 checksums:
  - `reminders` (`id`, `username`, `creation_time`, `reminder_message`, `trigger_type`, `trigger_at`, `recurrence_time`, `recurrence_days`, `next_trigger_at`, `last_triggered_at`)
  - `user_configs` (`username`, `api_key_hash`, `api_key_encrypted`, `notification_url`, `timezone`, `created_time`, `updated_time`, `api_key_last_used_time`)
- **Scheduling & Background Ticker**:
  - Four `trigger_type` modes: `webhook` (default), `webhook_not_before`, `scheduled`, and `recurring`.
  - Minute-precision canonical UTC timestamps (`YYYY-MM-DDTHH:MMZ`) for `trigger_at`, `next_trigger_at`, and `last_triggered_at`.
  - Background Tokio scheduler (`backend/src/scheduler.rs`) ticks every 60 seconds with graceful shutdown, handling `scheduled` and `recurring` reminders with optimistic concurrency, DST-safe `chrono-tz` calculation (`backend/src/schedule.rs`), and a 15-minute overdue grace window for recurring reminders.
- **Pure-Rust Crypto Constraint**: Do **not** introduce OpenSSL or C crypto dependencies. CI cross-compiles across `x86_64-linux`, `aarch64-linux` (via `cross`), `windows`, and `macos`. Stick to `ring`, `rustls`, and `jsonwebtoken` (with `ring`).

## Authentication & Security Design

- **Production (`APP_PROFILE != "dev"`)**:
  - Native OIDC Authorization Code Flow with PKCE (`S256`) implemented in `backend/src/oidc.rs`.
  - Startup fails fast in `Config::validate()` if `OIDC_ISSUER_URL`, `OIDC_CLIENT_ID`, or `SESSION_SECRET` (min 32 chars) is missing.
  - Unauthenticated browser requests to SPA routes (`/`, `/config`, etc.) redirect `302 Found` directly to the OIDC `authorization_endpoint` (no intermediate login page).
  - Unauthenticated `/api/*` requests return `401 Unauthorized` JSON `{"error":"unauthorized","login_url":"/auth/login"}` (never `302`).
  - Transaction (`reminders_oidc_tx`) and session (`reminders_session`) cookies are AEAD-encrypted (`CHACHA20_POLY1305`) using HKDF-SHA256 keys derived from `SESSION_SECRET`, with `HttpOnly`, `SameSite=Lax`, `Path=/`, and `Secure` auto-enabled on `https://`.
  - CSRF protection (`Origin` / `Sec-Fetch-Site` / `Referer`) is enforced on cookie-authenticated mutating requests (`POST`/`PUT`/`DELETE`) on `/api/*` and `/auth/logout`.
  - Never reintroduce proxy-header trust (`X-authentik-*`).
- **Development (`APP_PROFILE=dev`)**:
  - Skips OIDC completely and uses `DEV_USERNAME` (default `dev_user`) and `DEV_NAME` (default `Dev User`).
  - Uses a deterministic dev fallback secret when `SESSION_SECRET` is unset so encrypted API keys remain viewable across restarts.
- **Per-User API Keys & Scoped Triggering**:
  - `GET /api/config` auto-provisions a `rem_...` key stored as lowercase SHA-256 hex (`api_key_hash`) and AEAD-encrypted (`api_key_encrypted`, AAD bound to `username`, separate HKDF info label from cookies).
  - API keys (`Authorization: Bearer <key>` or `X-API-Key: <key>`) are accepted **only** on `PUT /api/trigger-reminders` and rejected on `/api/reminders*`, `/api/config*`, and `/api/user-info`.
  - `PUT /api/trigger-reminders` scopes strictly to the authenticated user's `webhook` and due `webhook_not_before` reminders and POSTs directly to that user's `notification_url`.
- **Log Hygiene**:
  - Never log `Cookie`, `Set-Cookie`, `Authorization`, `X-API-Key`, OIDC `code`, `notification_url`, or secrets in handlers or background tasks.

## Verification Commands

- Backend formatting: `cargo fmt --manifest-path backend/Cargo.toml -- --check`
- Backend lints: `cargo clippy --manifest-path backend/Cargo.toml --all-targets -- -D warnings`
- Backend tests: `cargo test --manifest-path backend/Cargo.toml`
- Frontend build: `cd frontend && npm install && npm run build`

## Build & Deployment Notes

- Do **not** commit `public/` or `frontend/dist/` build artifacts to Git; `Dockerfile` compiles the frontend in a multi-stage build and copies `frontend/dist/` to `/app/public/`.
- Production webpack builds emit content-hashed bundles at `assets/bundle.[contenthash:8].js` (with `output.clean: true` and `publicPath: '/'`); dev builds emit `bundle.js` for HMR.
- Backend `Cache-Control` policy (`backend/src/middleware.rs`): public icon routes (`/favicon.ico`, `/favicon.png`, `/apple-touch-icon.png`) are mounted outside `spa_auth_middleware` as exact `ServeFile` routes (404 when missing, never falling back to `index.html`) and return `public, max-age=86400` on `200`/`304` (`no-store` otherwise); `/assets/*` returns `private, max-age=31536000, immutable` only on `200 OK` non-HTML responses (`no-store` on non-200); HTML/SPA document routes (`/`, `/config`, `/index.html`, or any `text/html` response) return `no-cache, no-store, must-revalidate`; other static files return `no-cache` on `200`/`304` (`no-store` otherwise); `/api/*` and `/auth/*` return `no-store`.
- `frontend/webpack.config.js` proxies both `/api` and `/auth` to `http://localhost:8080` during local development.
