# SG-Oracle Tier-2 Super-Node Deployment Guide

This directory contains the zero-GUI, hardened deployment bundle for running Keel's optional **Tier-2 Super-Node** on a public Linux server (such as an Oracle Cloud Singapore 4C24G ARM64/x86_64 VM).

## Quick One-Line Install + Enroll (Recommended)

Run a single command on your Linux server to download `keel-server` (with SHA256 verification and automatic source-build fallback), initialize its identity, enroll via stdin (avoiding CLI argv exposure), start it as a `systemd` / background service, and verify `/healthz`:

```bash
curl -fsSL https://github.com/langchou/keel/releases/latest/download/install-keel-server.sh \
  | KEEL_ENROLL_TICKET='keel://enroll?v=2&t=...' bash
```

Or ask Keel's Agent right inside a chat conversation (for example: *"帮我通过 SSH 连接到 `ubuntu@<server-ip>` 安装并接入 Keel Connect"*). The Agent calls `keel_mesh_create_enroll_ticket`, deploys over SSH, and verifies online status with `keel_mesh_list_nodes`.

---

## Architecture & Security Boundaries

Two independent processes run side-by-side:

1. **`iroh-relay`** (`iroh-relay.toml`) — Private blind E2EE relay (`TCP 443`) + QUIC Address Discovery (`UDP 3478`). Isolated from `keel-server` so upgrading `keel-server` never drops active personal P2P sessions.
2. **`keel-server`** (`keel-server.service` / `docker-compose.yml`) — Pure-Rust headless Super-Node (zero Tauri, zero WebKit/GTK, zero OpenSSL) hosting:
   - **Zero-Knowledge `KeelHubStore`** (SQLite WAL): stores only opaque `XChaCha20-Poly1305` ciphertexts (`hub_event_batches`, `hub_blobs`) and runs atomic `BEGIN IMMEDIATE` CAS lease arbitration (`hub_leases`).
   - **Rendezvous Directory**: caches peer addresses for instant NAT discovery.
   - **7×24 Shared BOT Runtime**: executes bounded diagnostic/CLI tasks with timeout and dispatches strictly anonymized blind push notifications (event kind, short title, and `keel://` deep link only — zero source code, zero secrets, zero logs).
   - **Internal HTTP Ops API**: bound strictly to **`127.0.0.1:8790`** (loopback-only) with constant-time Bearer token verification.

### Blast-Radius Guarantees

- A `SuperNode` **never** holds `MeshRootKey`, `MeshAdmin`, `Approve`, `DesktopView`, or `DesktopControl`.
- Personal workstations reject inbound `Exec` and unallowlisted `Tunnel` requests from a `SuperNode` by default.
- If the VPS is ever compromised or offline, revoking the `SuperNode` from any personal Admin device immediately drops its connections (`0x4B10`) and rotates `DataEpochKey`; Tier-0 P2P and Tier-1 Git/Folder mailboxes continue operating with zero interruption.

---

## 1. Firewall & Network Ports

Open ONLY these ports in the Oracle Cloud VCN Security List and host firewall (`ufw` / `iptables`):

| Port | Protocol | Service | Exposure |
|---|---|---|---|
| `443` | TCP | `iroh-relay` HTTPS/WebSocket blind relay | Public (`0.0.0.0/0`) |
| `3478` | UDP | `iroh-relay` QUIC Address Discovery (QAD) | Public (`0.0.0.0/0`) |
| `80` | TCP | Optional Let's Encrypt HTTP-01 challenge | Public (optional) |
| `8790` | TCP | `keel-server` health & ops API | **Loopback ONLY (`127.0.0.1`)** |
| `9090` | TCP | `iroh-relay` Prometheus metrics | **Loopback ONLY (`127.0.0.1`)** |

> **Never** open TCP `8790` or `9090` on public interfaces. Inspect them over SSH port forwarding:
> ```bash
> ssh -L 8790:127.0.0.1:8790 ubuntu@<sg-oracle-ip>
> ```

---

## 2. Bare-Metal `systemd` Deployment (Recommended on Oracle Linux / Ubuntu)

### Build & Install Headless Binary

```bash
cargo build --release --manifest-path crates/keel-server/Cargo.toml
sudo install -m 0755 crates/keel-server/target/release/keel-server /usr/local/bin/keel-server
```

### Create Unprivileged User & Initialize Data Dir

```bash
sudo useradd --system --home-dir /var/lib/keel-server --shell /usr/sbin/nologin keel
sudo mkdir -p /var/lib/keel-server /etc/keel-server
sudo chown -R keel:keel /var/lib/keel-server
sudo chmod 0700 /var/lib/keel-server

sudo -u keel /usr/local/bin/keel-server \
  --data-dir /var/lib/keel-server \
  init \
  --host-name sg-oracle-hub \
  --listen 127.0.0.1:8790 \
  --relay-url https://relay.example.com/ \
  --privacy-mode direct-or-private-relay
```

`init` generates full 256-bit OS CSPRNG device keys (`vault/device_keys.v2.json`, mode `0600`), creates the SQLite zero-knowledge hub database (`hub.db`), and mints a random Bearer token (`api.token`, mode `0600`).

### Headless Enrollment (Avoid CLI History Leakage)

On your personal Admin Mac/PC, generate a one-time `SuperNode` enrollment ticket (`keel://enroll?v=2&t=...`). Then pipe it to `keel-server enroll` via stdin (or `KEEL_ENROLL_TICKET` env var) so the one-time token never appears in `ps aux` or shell history:

```bash
printf '%s\n' '<PASTE_ENROLL_TICKET_URI>' | sudo -u keel /usr/local/bin/keel-server \
  --data-dir /var/lib/keel-server \
  enroll --ticket-stdin
```

### Optional Secrets File (`/etc/keel-server/env`)

Create `/etc/keel-server/env` with `chmod 0600 root:keel` (never commit this file):

```bash
# Optional: anonymized Bark or generic webhook URL for Shared BOT notifications
KEEL_PUSH_WEBHOOK_URL=https://api.day.app/<YOUR_BARK_DEVICE_KEY>
# Optional: custom relay URL
KEEL_RELAY_URL=https://relay.example.com/
```

### Enable & Start Service

```bash
sudo cp deploy/sg-oracle/keel-server.service /etc/systemd/system/keel-server.service
sudo systemctl daemon-reload
sudo systemctl enable --now keel-server.service
sudo systemctl status keel-server.service
```

Verify locally on the server:

```bash
curl -sS http://127.0.0.1:8790/healthz
TOKEN=$(sudo cat /var/lib/keel-server/api.token)
curl -sS -H "Authorization: Bearer ${TOKEN}" http://127.0.0.1:8790/status | jq .
```

---

## 3. Docker Compose Deployment

1. Edit `deploy/sg-oracle/iroh-relay.toml` with your relay domain and ACME contact email.
2. Create a local `deploy/sg-oracle/.env` (`chmod 0600`, never committed):
   ```bash
   KEEL_RELAY_URL=https://relay.example.com/
   KEEL_PRIVACY_MODE=direct-or-private-relay
   KEEL_PUSH_WEBHOOK_URL=https://api.day.app/<YOUR_BARK_DEVICE_KEY>
   ```
3. Initialize and enroll using a one-shot container run before starting the daemon:
   ```bash
   cd deploy/sg-oracle
   docker compose run --rm keel-server init --host-name sg-oracle-hub
   printf '%s\n' '<PASTE_ENROLL_TICKET_URI>' | docker compose run --rm -T keel-server enroll --ticket-stdin
   docker compose up -d
   ```

You can also regenerate all deployment templates at any time with:

```bash
keel-server print-deploy --domain relay.example.com
```

---

## 4. Optional Account Center, Google OAuth & Web Portal (HTTPS via Caddy)

You can optionally enable Keel's self-hosted **Account Center, Google OAuth 2.0/OIDC, Personal Mesh Device Directory, Zero-Knowledge Recovery Vault, and Web Homepage** on a dedicated loopback port (`127.0.0.1:8791`) fronted by HTTPS Caddy.

> **Security Boundary:** The internal Super-Node Ops API (`127.0.0.1:8790`, `/v1/hub/*`) and the public Account/Web Portal (`127.0.0.1:8791`, `/api/auth/*`, `/api/account/*`, Web SPA) run on completely separate listeners and routers. **Never** proxy `127.0.0.1:8790` in Caddy.

### Build the Web Portal Bundle

```bash
pnpm --dir apps/web install
pnpm --dir apps/web run build
sudo mkdir -p /var/www/keel-web
sudo cp -r apps/web/dist /var/www/keel-web/dist
```

### Configure Environment Secrets (`/etc/keel-server/env`, `chmod 0600`)

Append your Account & Google OAuth settings (see [docs/ACCOUNT_AND_GOOGLE_OAUTH.md](../../docs/ACCOUNT_AND_GOOGLE_OAUTH.md) for Google Cloud Console setup):

```bash
# Enable dedicated Account & Web Portal listener (separate from 127.0.0.1:8790 ops API)
KEEL_ACCOUNT_LISTEN=127.0.0.1:8791
KEEL_PUBLIC_URL=https://keel.example.com
KEEL_WEB_DIST_DIR=/var/www/keel-web/dist
KEEL_ALLOW_DEV_LOGIN=false

# Google OAuth 2.0 / OIDC (Authorized redirect URI: https://keel.example.com/api/auth/google/callback)
KEEL_GOOGLE_CLIENT_ID=<YOUR_CLIENT_ID>.apps.googleusercontent.com
KEEL_GOOGLE_CLIENT_SECRET=<YOUR_CLIENT_SECRET>
```

- When `KEEL_ACCOUNT_LISTEN` is set, `keel-server run` automatically runs the Account & Web Portal listener alongside the Tier-2 Super-Node (storing accounts in `/var/lib/keel-server/account.db`).
- To run **only** the Account & Web Portal without enrolling a Super-Node, use:
  ```bash
  sudo -u keel /usr/local/bin/keel-server --data-dir /var/lib/keel-server account-serve
  ```

### Front with Caddy HTTPS (`Caddyfile.example`)

```bash
sudo cp deploy/sg-oracle/Caddyfile.example /etc/caddy/Caddyfile
# Replace keel.example.com with your real domain
sudo systemctl reload caddy
```

Verify over HTTPS:

```bash
curl -sS https://keel.example.com/healthz
curl -sS https://keel.example.com/api/auth/providers | jq .
```
