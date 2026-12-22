# Keel Self-Hosted Account, Google OAuth 2.0/OIDC & Personal Mesh Binding Guide

Keel is **Local-First**: desktop users can run Keel completely offline with zero account required. Signing into a self-hosted `keel-server` Account Portal is optional and adds:

- **Google OAuth 2.0 / OIDC** (`Authorization Code + PKCE S256 + state + nonce`) for Web, Desktop (RFC 8252 loopback + `keel://auth/callback`), and iOS.
- **Email + Password** authentication backed by pure-Rust `PBKDF2-HMAC-SHA256` (`120,000` iterations, 16-byte CSPRNG salt, constant-time verify).
- **Personal Mesh Device Directory** linking your macOS / Windows / Linux / iOS / Super-Node devices under one account.
- **Zero-Knowledge `MeshRootKey` Recovery Vault** storing only client-side `PBKDF2-HMAC-SHA256` + `XChaCha20-Poly1305` ciphertexts (the server never receives your recovery passphrase or plaintext root keys).
- **Built-in Web Homepage & Account Portal** serving built `apps/web/dist` static assets with strict path-traversal rejection and SPA routing.

---

## 1. Security & Process Architecture

`keel-server` enforces strict isolation between the internal Super-Node Ops API and the public Account & Web Portal:

| Listener | Default Bind | Purpose | Exposure |
|---|---|---|---|
| **Super-Node Ops API** | `127.0.0.1:8790` | `/v1/hub/*`, `/status`, Shared BOTs, Hub Mailbox | **Loopback ONLY** (NEVER public!) |
| **Account & Web Portal** | `127.0.0.1:8791` | `/healthz`, `/api/auth/*`, `/api/account/*`, Web SPA | Behind HTTPS reverse proxy (`Caddy` / `Nginx`) |

- `build_account_router` **never** mounts `/v1/hub/*` or `/status`.
- Session tokens (`keel_acc_<64hex>`) and Desktop/iOS one-time exchange codes (`keel_code_<64hex>`) are **only** stored in `<data_dir>/account.db` (SQLite WAL, `PRAGMA foreign_keys = ON`, Unix `0600`) as **BLAKE3 hex hashes** — never plaintext.
- Web sessions use `HttpOnly; SameSite=Lax; Path=/; Max-Age=2592000` cookies (and automatically add `; Secure` whenever `KEEL_PUBLIC_URL` starts with `https://`).
- Local Dev Login (`POST /api/auth/dev-login`) is **auto-enabled ONLY** when `KEEL_PUBLIC_URL` is `localhost`/`127.0.0.1` **AND** Google OAuth is unconfigured, unless explicitly overridden via `KEEL_ALLOW_DEV_LOGIN`.

---

## 2. Google Cloud Console Setup (OAuth 2.0 / OIDC)

1. Open [Google Cloud Console → APIs & Services → Credentials](https://console.cloud.google.com/apis/credentials).
2. Configure **OAuth consent screen**:
   - Choose **External** (or **Internal** for Google Workspace).
   - App name: `Keel` (or your self-hosted instance name).
   - Scopes: add `openid`, `.../auth/userinfo.email`, and `.../auth/userinfo.profile`.
   - While in *Testing* publishing status, add your Google account(s) under **Test users**.
3. Create an **OAuth 2.0 Client ID**:
   - Application type: **Web application**.
   - **Authorized JavaScript origins**:
     - Production: `https://keel.example.com`
     - Local testing (optional): `http://127.0.0.1:8791`, `http://localhost:5173`
   - **Authorized redirect URIs**:
     - Production: `https://keel.example.com/api/auth/google/callback`
     - Local testing (optional): `http://127.0.0.1:8791/api/auth/google/callback`
4. Copy the generated **Client ID** and **Client Secret** into your server environment (`chmod 0600`, never commit to git):

```bash
KEEL_ACCOUNT_LISTEN=127.0.0.1:8791
KEEL_PUBLIC_URL=https://keel.example.com
KEEL_GOOGLE_CLIENT_ID=<your-client-id>.apps.googleusercontent.com
KEEL_GOOGLE_CLIENT_SECRET=<your-client-secret>
# Optional explicit override (defaults to ${KEEL_PUBLIC_URL}/api/auth/google/callback):
# KEEL_GOOGLE_REDIRECT_URI=https://keel.example.com/api/auth/google/callback
KEEL_WEB_DIST_DIR=/var/www/keel-web/dist
KEEL_ALLOW_DEV_LOGIN=false
```

---

## 3. Running `keel-server`

### Option A: Standalone Account & Web Portal (No Super-Node Enrollment Needed)

Ideal for local development or hosting the Web Portal independently:

```bash
# Build the Web Homepage & Account Portal bundle
pnpm --dir apps/web install
pnpm --dir apps/web run build

# Start standalone Account & Web Portal on 127.0.0.1:8791
keel-server account-serve \
  --listen 127.0.0.1:8791 \
  --public-url http://127.0.0.1:8791 \
  --web-dist-dir apps/web/dist
```

When running locally without Google credentials, `devLoginEnabled` is automatically `true`, allowing instant testing via `POST /api/auth/dev-login` (including `{ "simulateGoogle": true }` to preview linked Google badge UX).

### Option B: Combined with Tier-2 Super-Node (`keel-server run`)

On a production VPS (e.g., Oracle Cloud Singapore), you can run both the loopback Super-Node (`127.0.0.1:8790`) and the Account/Web Portal (`127.0.0.1:8791`) in one process while keeping their routers and TCP listeners completely isolated:

```bash
keel-server --data-dir /var/lib/keel-server run \
  --listen 127.0.0.1:8790 \
  --account-listen 127.0.0.1:8791 \
  --public-url https://keel.example.com \
  --web-dist-dir /var/www/keel-web/dist
```

Front `127.0.0.1:8791` with Caddy using [deploy/sg-oracle/Caddyfile.example](../deploy/sg-oracle/Caddyfile.example). Never proxy `127.0.0.1:8790`.

---

## 4. Desktop (RFC 8252) & iOS OAuth Flow

1. Desktop opens an ephemeral loopback listener (`http://127.0.0.1:<port>/oauth/callback`) and launches the system browser to:
   ```
   GET /api/auth/google/start?client=desktop&redirect_uri=http%3A%2F%2F127.0.0.1%3A<port>%2Foauth%2Fcallback&device_name=...&device_os=...&mesh_node_id=...
   ```
   - `redirect_uri` is strictly allowlisted: ONLY `http://127.0.0.1:<port>/oauth/callback`, `http://localhost:<port>/oauth/callback`, `keel://auth/callback`, or safe relative web paths starting with `/` (never `//`).
2. `keel-server` persists an ephemeral `oauth_flows` row (`state`, `code_verifier`, `nonce`, 10-min TTL) and redirects (`302`) to Google with `code_challenge_method=S256` and `scope=openid email profile`.
3. On callback (`GET /api/auth/google/callback`), `keel-server` atomically consumes `state` inside a SQLite `BEGIN IMMEDIATE` transaction (preventing replay), exchanges the authorization code + `code_verifier` at Google, verifies optional `id_token` `nonce`, fetches `userinfo`, and upserts/links the user (linking existing email accounts **only** when Google reports `email_verified == true`).
4. For Desktop/iOS, `keel-server` mints a **2-minute one-time exchange code** (`keel_code_<64hex>`) and redirects to `${redirect_uri}?code=<exchange_code>&state=<state>`.
5. Desktop redeems the code via `POST /api/auth/exchange` and persists the returned Bearer session token (`keel_acc_<64hex>`) locally with `0600` permissions.

---

## 5. HTTP API Summary (camelCase JSON)

| Method & Path | Auth | Purpose |
|---|---|---|
| `GET /healthz` | Public | Liveness & feature flags (`googleEnabled`, `devLoginEnabled`) |
| `GET /api/auth/providers` | Public | Client discovery (`publicUrl`, `googleEnabled`, `emailAuthEnabled`, `devLoginEnabled`, `version`) |
| `GET /api/auth/google/start` | Public | Start Google OAuth 2.0 PKCE S256 flow (`503` if Google unconfigured) |
| `GET /api/auth/google/callback` | Public | Handle Google redirect; sets Web cookie or redirects Desktop/iOS with one-time code |
| `POST /api/auth/exchange` | Public | Redeem one-time Desktop/iOS exchange code for a session token |
| `POST /api/auth/register` | Public | Create email+password account and session |
| `POST /api/auth/login` | Public | Authenticate with email+password |
| `POST /api/auth/dev-login` | Local dev only | Instant local test login (`403` when disabled; supports `simulateGoogle: true`) |
| `POST /api/auth/logout` | Cookie / Bearer | Revoke current session and clear cookie |
| `GET /api/account/me` | Cookie / Bearer | Fetch profile, linked providers, mesh device count, and recovery vault metadata |
| `PATCH /api/account/profile` | Cookie / Bearer | Update `displayName` and optional `avatarUrl` |
| `GET /api/account/sessions` | Cookie / Bearer | List active multi-device sessions |
| `DELETE /api/account/sessions/{session_id}` | Cookie / Bearer | Revoke a specific session |
| `DELETE /api/account/providers/{provider}` | Cookie / Bearer | Unlink OAuth provider (`400` lockout guard if user has no password and no other provider) |
| `GET /api/account/mesh/devices` | Cookie / Bearer | List Personal Mesh devices linked to this account |
| `POST /api/account/mesh/devices/register` | Cookie / Bearer | Upsert a Personal Mesh node (`UNIQUE(user_id, node_id)`) |
| `DELETE /api/account/mesh/devices/{node_id}` | Cookie / Bearer | Remove a linked Personal Mesh node |
| `GET /api/account/mesh/recovery-vault` | Cookie / Bearer | Fetch opaque encrypted `MeshRootKey` recovery vault (or `null`) |
| `PUT /api/account/mesh/recovery-vault` | Cookie / Bearer | Store/replace client-encrypted recovery vault ciphertext |
| `DELETE /api/account/mesh/recovery-vault` | Cookie / Bearer | Permanently delete encrypted recovery vault from server |

---

## 6. Environment Variables Reference

| Variable | Default | Description |
|---|---|---|
| `KEEL_SERVER_DATA_DIR` | `~/.keel-server` | Directory holding `account.db` (and `hub.db` if running Super-Node) |
| `KEEL_ACCOUNT_LISTEN` | `127.0.0.1:8791` | Socket address for Account & Web Portal listener |
| `KEEL_PUBLIC_URL` | `http://127.0.0.1:8791` | Public HTTPS/HTTP origin used for OAuth callbacks, CORS, and `Secure` cookies |
| `KEEL_GOOGLE_CLIENT_ID` | *(none)* | Google OAuth 2.0 Web Client ID |
| `KEEL_GOOGLE_CLIENT_SECRET` | *(none)* | Google OAuth 2.0 Web Client Secret |
| `KEEL_GOOGLE_REDIRECT_URI` | `${KEEL_PUBLIC_URL}/api/auth/google/callback` | Optional explicit OAuth callback override |
| `KEEL_WEB_DIST_DIR` | *(none)* | Directory containing built `apps/web/dist` static SPA files |
| `KEEL_ALLOW_DEV_LOGIN` | auto (`localhost` & no Google) | Explicitly force `true`/`false` for `/api/auth/dev-login` |
| `KEEL_CORS_ORIGINS` | local Vite + Tauri + `KEEL_PUBLIC_URL` | Comma-separated extra origins allowed with credentials |
