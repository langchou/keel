//! Ready-to-use SG-Oracle Tier-2 Super-Node deployment templates (`keel-server print-deploy`).
//!
//! Strictly ZERO hardcoded passwords/tokens and strictly `127.0.0.1` loopback binding for the
//! internal `keel-server` HTTP ops API.

pub fn render_iroh_relay_toml(domain: &str) -> String {
    format!(
        r#"# Standalone iroh-relay configuration for Keel Tier-2 Super-Node (SG-Oracle)
# Decoupled from `keel-server` so restarting keel-server NEVER drops active P2P relays.
#
# Required firewall openings:
#   - TCP 443  (HTTPS / WebSocket blind E2EE relay)
#   - UDP 3478 (QUIC Address Discovery / QAD)
# Optional ACME HTTP-01 challenge:
#   - TCP 80   (only when using lets_encrypt TLS mode)

enable_relay = true
http_bind_addr = "[::]:80"

enable_quic_addr_discovery = true
quic_bind_addr = "[::]:3478"

# Metrics strictly bound to loopback (NEVER public 0.0.0.0)
enable_metrics = true
metrics_bind_addr = "127.0.0.1:9090"

[tls]
https_bind_addr = "[::]:443"
cert_mode = "LetsEncrypt"
hostname = "{domain}"
# Provide your ACME contact email via your local edited copy (do not commit secrets)
contact = "ops@{domain}"
prod_tls = true
cert_dir = "/var/lib/iroh-relay/certs"
"#
    )
}

pub fn render_docker_compose_yml(domain: &str) -> String {
    format!(
        r#"# Keel Tier-2 Super-Node (SG-Oracle 4C24G Linux)
# Decouples `iroh-relay` (TCP 443 + UDP 3478 QAD) from `keel-server` (Hub Mailbox + Witness + BOTs).
#
# ZERO hardcoded passwords/tokens: supply secrets via host `.env` (chmod 600) or container secrets.
# Internal HTTP ops API is STRICTLY bound to 127.0.0.1:8790 (loopback-only).

services:
  iroh-relay:
    image: n0computer/iroh-relay:latest
    container_name: keel-iroh-relay
    restart: unless-stopped
    ports:
      - "443:443/tcp"
      - "80:80/tcp"
      - "3478:3478/udp"
    volumes:
      - ./iroh-relay.toml:/etc/iroh-relay/iroh-relay.toml:ro
      - iroh_relay_certs:/var/lib/iroh-relay/certs
    command: ["--config-path", "/etc/iroh-relay/iroh-relay.toml"]
    security_opt:
      - no-new-privileges:true
    cap_drop:
      - ALL
    cap_add:
      - NET_BIND_SERVICE

  keel-server:
    image: ghcr.io/langchou/keel-server:latest
    container_name: keel-server
    restart: unless-stopped
    ports:
      # STRICTLY loopback-only: access via SSH port-forward (`ssh -L 8790:127.0.0.1:8790 ...`)
      - "127.0.0.1:8790:8790/tcp"
    environment:
      RUST_LOG: "keel_server=info,keel_mesh=info"
      KEEL_SERVER_DATA_DIR: "/var/lib/keel-server"
      KEEL_SERVER_LISTEN: "127.0.0.1:8790"
      KEEL_RELAY_URL: "https://{domain}/"
      KEEL_PRIVACY_MODE: "direct-or-private-relay"
      # Optional: override generated 0o600 /var/lib/keel-server/api.token via host env
      KEEL_SERVER_API_TOKEN: "${{KEEL_SERVER_API_TOKEN:-}}"
      # Optional: anonymized Bark / generic blind push webhook URL (ZERO source/logs sent)
      KEEL_PUSH_WEBHOOK_URL: "${{KEEL_PUSH_WEBHOOK_URL:-}}"
    volumes:
      - keel_server_data:/var/lib/keel-server
    command: ["run", "--listen", "127.0.0.1:8790"]
    healthcheck:
      test: ["CMD-SHELL", "wget -qO- http://127.0.0.1:8790/healthz || exit 1"]
      interval: 30s
      timeout: 5s
      retries: 3
      start_period: 10s
    read_only: true
    tmpfs:
      - /tmp:noexec,nosuid,size=64m
    security_opt:
      - no-new-privileges:true
    cap_drop:
      - ALL

volumes:
  iroh_relay_certs:
  keel_server_data:
"#
    )
}

pub fn render_systemd_service(domain: &str) -> String {
    format!(
        r#"[Unit]
Description=Keel Tier-2 Headless Super-Node (Hub Mailbox, Lease Witness, Shared BOTs)
Documentation=https://github.com/langchou/keel
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=keel
Group=keel
StateDirectory=keel-server
StateDirectoryMode=0700
WorkingDirectory=/var/lib/keel-server

# Optional operator env file (chmod 0600 root:keel) for KEEL_SERVER_API_TOKEN / KEEL_PUSH_WEBHOOK_URL
# Never hardcode secrets inside this unit file.
EnvironmentFile=-/etc/keel-server/env
Environment=RUST_LOG=keel_server=info,keel_mesh=info
Environment=KEEL_SERVER_DATA_DIR=/var/lib/keel-server
Environment=KEEL_RELAY_URL=https://{domain}/
Environment=KEEL_PRIVACY_MODE=direct-or-private-relay

ExecStart=/usr/local/bin/keel-server --data-dir /var/lib/keel-server run --listen 127.0.0.1:8790

Restart=on-failure
RestartSec=5
LimitNOFILE=65536

# Defense-in-depth systemd sandboxing
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
ReadWritePaths=/var/lib/keel-server

[Install]
WantedBy=multi-user.target
"#
    )
}
