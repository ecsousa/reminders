# Reminders

A full-stack web application for creating, managing, and triggering scheduled notifications via Apprise or webhooks. Built with a Rust (Axum) backend and a React + TypeScript + Bootstrap frontend.

## Features

- **Personal Reminders**: Create, list, and delete your reminders.
- **Native OIDC Authentication**: Authorization Code Flow with PKCE (`S256`), encrypted `HttpOnly` session cookies, automatic redirect to your identity provider (e.g. Authentik), and clean `APP_PROFILE=dev` local bypass.
- **Per-User Config Page (`/config`)**: Auto-provisioned personal API key (view, copy, rotate) and per-user notification URL stored in SQLite.
- **Scoped Reminder Triggering**: Trigger pending reminders per user with `PUT /api/trigger-reminders` using an API key (`Authorization: Bearer <key>` or `X-API-Key: <key>`) or an authenticated web session.
- **MCP Server (`/mcp`)**: Streamable HTTP MCP endpoint with OAuth 2.0 / 2.1 support.
- **SQLite Database**: Self-contained local database (`reminders.db3`), easy to deploy.

## Project Structure

- `backend/`: Rust application built with `axum`, `tokio`, `rusqlite`, `ring`, and `jsonwebtoken`.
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
| `APP_BASE_URL` | No | `config.yaml` `base_url` or request headers | Public base URL of the app (e.g. `https://reminders.example.com`). |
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
| `CONFIG_FILE` | No | `/data/config.yaml` | Path to YAML configuration for MCP keys and optional `base_url`/`redirect_url`. |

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

### Triggering Pending Reminders (`PUT /api/trigger-reminders`)

Use your personal API key from cron or any automation tool:

```bash
curl -X PUT \
  -H "Authorization: Bearer rem_your_api_key" \
  https://reminders.example.com/api/trigger-reminders
```

`X-API-Key: rem_your_api_key` is also accepted.

- Only the reminders belonging to the API key's owner are fetched and posted as JSON `{"body": "...", "title": "Reminder"}` directly to that user's saved `notification_url`.
- Successfully sent reminders are deleted; failed deliveries remain pending.
- Returns `200 OK` with `{"triggered": <n>, "failed": <m>}`, or `400 Bad Request` if the user has not configured a `notification_url`.
- API keys are scoped strictly to `PUT /api/trigger-reminders` and are rejected on `/api/reminders`, `/api/config`, and `/api/user-info`.

### Health Check

`GET /healthz` returns `200 OK` (`ok`) without authentication.

## MCP Server (`/mcp`)

The application exposes a Model Context Protocol (MCP) server at `/mcp` (Streamable HTTP transport) with OAuth 2.0 / 2.1 authentication.

### Exposed Tools
- `create_reminder`: Create a new reminder for the authenticated user (`reminder_message`).
- `list_reminders`: List existing pending reminders for the authenticated user.

### Authentication (`config.yaml`)
Configure the base URL, OAuth redirect URL, and user credentials in the YAML file pointed to by `CONFIG_FILE` (defaults to `/data/config.yaml`):

```yaml
base_url: https://reminders.example.com
redirect_url: https://oauth-redirect.googleusercontent.com/r/...
mcp-keys:
  - dudu=someSuperSecretKey
```

When connecting from Gemini (or another MCP client), provide:
- **MCP Server URL**: `https://your-app-link.com/mcp`
- **OAuth Client ID**: the username (e.g. `dudu`)
- **OAuth Client Secret**: the corresponding secret key (e.g. `someSuperSecretKey`)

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
