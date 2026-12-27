# Reminders

A full-stack web application for creating, scheduling, and triggering personal notifications via Apprise or webhooks. Built with a Rust (Axum) backend and a React + TypeScript + Bootstrap frontend.

## Features

- **Flexible Reminder Scheduling**:
  - **When I get home (`webhook`)**: Default quick-add reminders triggered via `PUT /api/trigger-reminders`.
  - **When I get home, not before (`webhook_not_before`)**: Triggered via `PUT /api/trigger-reminders` only once the configured date/time has passed.
  - **Specific date & time (`scheduled`)**: One-shot reminder delivered automatically by the background scheduler.
  - **Recurring (`recurring`)**: Repeating reminder on chosen weekdays and local time, evaluated in your configured IANA timezone with DST handling.
- **Native OIDC Authentication**: Authorization Code Flow with PKCE (`S256`), encrypted `HttpOnly` session cookies, automatic redirect to your identity provider (e.g. Authentik), and clean `APP_PROFILE=dev` local bypass.
- **Per-User Config Page (`/config`)**: Auto-provisioned personal API key (view, copy, rotate), per-user notification URL, and IANA timezone selector (with automatic browser detection).
- **Scoped Reminder Triggering**: Trigger pending webhook reminders per user with `PUT /api/trigger-reminders` using an API key (`Authorization: Bearer <key>` or `X-API-Key: <key>`) or an authenticated web session.
- **Versioned SQLite Migrations**: Self-contained local SQLite database (`reminders.db3`) with transactional, checksum-verified migrations.

## Project Structure

- `backend/`: Rust application built with `axum`, `tokio`, `rusqlite`, `chrono-tz`, `ring`, and `jsonwebtoken`.
- `backend/migrations/`: Ordered SQL migrations embedded at compile time.
- `frontend/`: React + TypeScript SPA packed with Webpack and styled with Bootstrap.

## Configuration

### Environment Variables

| Variable | Required | Default | Description |
| --- | --- | --- | --- |
| `APP_PROFILE` | No | `prod` | Set to `dev` to bypass OIDC and use `DEV_USERNAME`/`DEV_NAME`. |
| `OIDC_ISSUER_URL` | Yes (`prod`) | — | Base OIDC issuer URL (e.g. `https://auth.example.com/application/o/reminders/`). Trailing slash is normalized automatically. |
| `OIDC_CLIENT_ID` | Yes (`prod`) | — | OIDC client ID registered in your IdP. |
| `OIDC_CLIENT_SECRET` | No | — | OIDC client secret. Omit for PKCE-only public clients. |
| `SESSION_SECRET` | Yes (`prod`) | Dev fallback in `dev` | Secret (minimum 32 characters) used via HKDF-SHA256 to encrypt session/transaction cookies and stored user API keys. |
| `APP_BASE_URL` | No | Request headers | Public base URL of the app (e.g. `https://reminders.example.com`). |
| `OIDC_REDIRECT_URI` | No | `{base_url}/auth/callback` | Explicit OIDC callback URI. |
| `OIDC_SCOPES` | No | `openid profile email` | Space-separated OIDC scopes. |
| `OIDC_USERNAME_CLAIM` | No | `preferred_username` | Claim used as the user's unique username. |
| `OIDC_NAME_CLAIM` | No | `name` | Claim used as the user's display name (falls back to username). |
| `SESSION_TTL_SECONDS` | No | `86400` | Session cookie lifetime in seconds. |
| `COOKIE_SECURE` | No | Auto (`true` for `https://`) | Explicitly force `Secure` cookie attribute (`true`/`false`). |
| `DEV_USERNAME` | No | `dev_user` | Username used when `APP_PROFILE=dev`. |
| `DEV_NAME` | No | `Dev User` | Display name used when `APP_PROFILE=dev`. |
| `DB_FOLDER` | No | `.` | Directory where `reminders.db3` is stored. |
| `PORT` | No | `8080` | Port the backend listens on. |

### Authentik OIDC Setup

1. In Authentik, create a new **OAuth2/OpenID Provider**:
   - **Client type**: Confidential (with `OIDC_CLIENT_SECRET`) or Public (PKCE-only, omit `OIDC_CLIENT_SECRET`).
   - **Redirect URIs**: `https://reminders.example.com/auth/callback`
   - **Signing Key**: Select an RS256/ES256/EdDSA signing key.
   - **Scopes**: `openid`, `profile`, `email`.
2. Create an **Application** linked to that provider (for example slug `reminders`).
3. Set `OIDC_ISSUER_URL=https://auth.example.com/application/o/reminders/`, `OIDC_CLIENT_ID`, optional `OIDC_CLIENT_SECRET`, and a random 32+ character `SESSION_SECRET`.
4. Unauthenticated visits to `/` or `/config` redirect directly to Authentik; after sign-in, users are returned to the app with an encrypted `HttpOnly` session cookie.

## Per-User Config & Triggering Reminders

Open the **Config** tab (`/config`) in the web UI to:

1. **View or rotate your API key**: A personal key (`rem_...`) is automatically provisioned on first visit. Rotating it immediately invalidates the old key.
2. **Set your Notification URL**: Enter the full Apprise or webhook endpoint (for example `http://apprise:8000/notify/your-key`). Private/Docker hostnames over `http://` or `https://` are supported.
3. **Choose your Timezone**: Set your IANA timezone (auto-detected from your browser on first login) so scheduled and recurring reminders fire at the right local time.

### Triggering Pending Webhook Reminders (`PUT /api/trigger-reminders`)

Use your personal API key from cron or home-automation webhooks:

```bash
curl -X PUT \
  -H "Authorization: Bearer rem_your_api_key" \
  https://reminders.example.com/api/trigger-reminders
```

`X-API-Key: rem_your_api_key` is also accepted.

- Only the user's `webhook` reminders and due `webhook_not_before` reminders are posted as JSON `{"body": "...", "title": "Reminder"}` directly to that user's saved `notification_url`.
- `scheduled` and `recurring` reminders are handled automatically by the background scheduler (every 60 seconds) and are not triggered by this endpoint.
- Successfully sent reminders are deleted; failed deliveries remain pending.
- Returns `200 OK` with `{"triggered": <n>, "failed": <m>}`, or `400 Bad Request` if the user has not configured a `notification_url`.
- API keys are scoped strictly to `PUT /api/trigger-reminders` and are rejected on `/api/reminders*`, `/api/config*`, and `/api/user-info`.

### Health Check

`GET /healthz` returns `200 OK` (`ok`) without authentication.

## Local Development

### Backend

1. Navigate to `backend/`.
2. Run using Cargo with the `dev` profile (no OIDC env vars or `SESSION_SECRET` required):
   ```bash
   APP_PROFILE=dev cargo run
   ```

### Frontend

1. Navigate to `frontend/`.
2. Install dependencies:
   ```bash
   npm install
   ```
3. Start the dev server (proxies `/api` and `/auth` to port `8080`):
   ```bash
   npm start
   ```

## Building and Running Locally

### Prerequisites
- Node.js (18+)
- Rust (1.80+)

### Build Steps

1. **Build the Frontend:**
   ```bash
   cd frontend
   npm install
   npm run build
   cd ..
   ```

2. **Copy Frontend Assets to `public/`:**
   ```bash
   mkdir -p public
   cp -r frontend/dist/* public/
   ```
   *Note: When running the backend binary, it serves static files from `./public/` in its working directory.*

3. **Build the Backend Binary:**
   ```bash
   cargo build --release --manifest-path backend/Cargo.toml
   ```

### Running the Application

```bash
DB_FOLDER=./data \
OIDC_ISSUER_URL=https://auth.example.com/application/o/reminders/ \
OIDC_CLIENT_ID=reminders \
SESSION_SECRET="$(openssl rand -hex 32)" \
APP_BASE_URL=https://reminders.example.com \
./backend/target/release/reminders-backend
```

## Docker Deployment

The official Docker image is hosted at GitHub Container Registry: `ghcr.io/ecsousa/reminders`.

### Using Docker Compose

```yaml
services:
  reminders:
    image: ghcr.io/ecsousa/reminders:main
    ports:
      - "8080:8080"
    environment:
      - DB_FOLDER=/data
      - APP_BASE_URL=https://reminders.example.com
      - OIDC_ISSUER_URL=https://auth.example.com/application/o/reminders/
      - OIDC_CLIENT_ID=reminders
      - OIDC_CLIENT_SECRET=your-client-secret
      - SESSION_SECRET=replace-with-at-least-32-random-characters
    volumes:
      - ./data:/data
    restart: unless-stopped
```

Run with:
```bash
docker compose up -d
```
