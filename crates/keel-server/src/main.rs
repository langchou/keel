use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use keel_mesh::config::RelayEndpointSpec;
use keel_mesh::enroll::SshEnrollCompleteReport;
use keel_mesh::identity::{FileKeyVault, KeyVault};
use keel_mesh::scope::NodeRole;
use keel_server::{
    build_account_router, build_router, complete_ssh_enroll_over_stdio, deploy_templates,
    enroll_super_node_from_ticket, load_or_create_api_token, load_revocations,
    load_super_node_cert, parse_privacy_mode, persist_enroller_peer, persist_revocations,
    persist_super_node_cert, probe_super_node_capabilities, read_ssh_enroll_challenge,
    AccountApiState, AccountServerConfig, AccountStore, BlindPushNotifier, BotRunner, HttpApiState,
    KeelHubStore, MobileGatewayState, ServerConfig, ServerPaths, SuperNodeRuntime,
    WorkstationBridgeHub, DEFAULT_ACCOUNT_LISTEN, DEFAULT_HTTP_LISTEN, DEFAULT_PUBLIC_URL,
};
use serde_json::json;
use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "keel-server",
    version,
    about = "Keel Tier-2 Headless Super-Node (Zero-Knowledge Hub Mailbox, Lease Witness, Rendezvous & 7x24 Shared BOTs)"
)]
struct Cli {
    /// Override server data directory (default ~/.keel-server or KEEL_SERVER_DATA_DIR).
    #[arg(long, global = true, env = "KEEL_SERVER_DATA_DIR")]
    data_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Initialize data directory, CSPRNG device keys, SQLite hub database, and loopback API token.
    Init {
        /// Human-readable server display name (e.g. sg-oracle-hub).
        #[arg(long)]
        host_name: Option<String>,

        /// Internal loopback HTTP API bind address (default 127.0.0.1:8790).
        #[arg(long, default_value = DEFAULT_HTTP_LISTEN)]
        listen: String,

        /// Optional self-hosted iroh-relay HTTPS URL (e.g. https://relay.example.com/).
        #[arg(long)]
        relay_url: Option<String>,

        /// Network privacy mode (auto | prefer-private-relay | direct-or-private-relay | lan-only).
        #[arg(long, default_value = "auto")]
        privacy_mode: String,

        /// Encrypted blob storage quota in MiB (default 10240 = 10 GiB).
        #[arg(long, default_value_t = 10_240)]
        blob_quota_mb: u64,
    },

    /// Enroll this Super-Node into a Personal Mesh using a one-time EnrollTicketV2 URI.
    Enroll {
        /// One-time enrollment ticket URI (`keel://enroll?v=2&t=...`).
        /// Prefer KEEL_ENROLL_TICKET env var or --ticket-stdin to avoid shell history leakage.
        #[arg(long, env = "KEEL_ENROLL_TICKET")]
        ticket: Option<String>,

        /// Read the enrollment ticket URI from standard input.
        #[arg(long)]
        ticket_stdin: bool,

        /// Complete pure-SSH zero-UDP first-time enrollment over stdin/stdout JSON lines
        /// (invoked directly by Keel Desktop over `ssh -T` without UDP/P2P relay).
        #[arg(long)]
        stdio: bool,

        /// Override display name embedded in the issued SuperNode certificate.
        #[arg(long)]
        host_name: Option<String>,

        /// Override privacy mode used during enrollment handshake.
        #[arg(long)]
        privacy_mode: Option<String>,
    },

    /// Run the 7x24 headless Super-Node MeshNode, Shared BOT scheduler, and 127.0.0.1 HTTP ops API.
    Run {
        /// Internal HTTP API bind address (default from config.json or 127.0.0.1:8790).
        #[arg(long, env = "KEEL_SERVER_LISTEN")]
        listen: Option<String>,

        /// Override local HTTP API bearer token (otherwise loaded from <data_dir>/api.token).
        #[arg(long, env = "KEEL_SERVER_API_TOKEN")]
        api_token: Option<String>,

        /// Optional Bark or generic blind push webhook URL (zero source/secrets/logs sent).
        #[arg(long, env = "KEEL_PUSH_WEBHOOK_URL")]
        push_webhook_url: Option<String>,

        /// Optional private iroh-relay HTTPS URL override.
        #[arg(long, env = "KEEL_RELAY_URL")]
        relay_url: Option<String>,

        /// Optional privacy mode override.
        #[arg(long, env = "KEEL_PRIVACY_MODE")]
        privacy_mode: Option<String>,

        /// Allowlisted local loopback ports permitted for inbound keel/tunnel/1 debugging.
        #[arg(long = "allow-tunnel-port")]
        allow_tunnel_ports: Vec<u16>,

        /// Disable background cron/interval Shared BOT scheduler loop.
        #[arg(long)]
        no_scheduler: bool,

        /// Optional dedicated public Account & Web Portal listen address (e.g. 127.0.0.1:8791).
        /// Strictly separated from the internal 127.0.0.1:8790 Super-Node ops API.
        #[arg(long, env = "KEEL_ACCOUNT_LISTEN")]
        account_listen: Option<String>,

        /// Public base URL for Account/Web Portal OAuth callbacks & Secure cookies (e.g. https://keel.example.com).
        #[arg(long, env = "KEEL_PUBLIC_URL")]
        public_url: Option<String>,

        /// Google OAuth 2.0 Client ID.
        #[arg(long, env = "KEEL_GOOGLE_CLIENT_ID")]
        google_client_id: Option<String>,

        /// Google OAuth 2.0 Client Secret.
        #[arg(long, env = "KEEL_GOOGLE_CLIENT_SECRET")]
        google_client_secret: Option<String>,

        /// Explicit Google OAuth redirect URI override (defaults to <public_url>/api/auth/google/callback).
        #[arg(long, env = "KEEL_GOOGLE_REDIRECT_URI")]
        google_redirect_uri: Option<String>,

        /// Optional path to built apps/web/dist static portal files.
        #[arg(long, env = "KEEL_WEB_DIST_DIR")]
        web_dist_dir: Option<PathBuf>,

        /// Explicitly enable or disable local dev login (auto-enabled only on localhost when Google OAuth is unconfigured).
        #[arg(long, env = "KEEL_ALLOW_DEV_LOGIN")]
        allow_dev_login: Option<bool>,

        /// Comma-separated additional allowed CORS origins.
        #[arg(long, env = "KEEL_CORS_ORIGINS", value_delimiter = ',')]
        cors_origins: Vec<String>,
    },

    /// Run ONLY the public Account, Google OAuth 2.0/OIDC, Personal Mesh Directory & Web Portal server (no Super-Node enrollment required).
    AccountServe {
        /// Account & Web Portal HTTP bind address (default 127.0.0.1:8791).
        #[arg(long, env = "KEEL_ACCOUNT_LISTEN", default_value = DEFAULT_ACCOUNT_LISTEN)]
        listen: String,

        /// Public base URL for OAuth callbacks & Secure cookies (default http://127.0.0.1:8791).
        #[arg(long, env = "KEEL_PUBLIC_URL")]
        public_url: Option<String>,

        /// Google OAuth 2.0 Client ID.
        #[arg(long, env = "KEEL_GOOGLE_CLIENT_ID")]
        google_client_id: Option<String>,

        /// Google OAuth 2.0 Client Secret.
        #[arg(long, env = "KEEL_GOOGLE_CLIENT_SECRET")]
        google_client_secret: Option<String>,

        /// Explicit Google OAuth redirect URI override (defaults to <public_url>/api/auth/google/callback).
        #[arg(long, env = "KEEL_GOOGLE_REDIRECT_URI")]
        google_redirect_uri: Option<String>,

        /// Optional path to built apps/web/dist static portal files.
        #[arg(long, env = "KEEL_WEB_DIST_DIR")]
        web_dist_dir: Option<PathBuf>,

        /// Explicitly enable or disable local dev login (auto-enabled only on localhost when Google OAuth is unconfigured).
        #[arg(long, env = "KEEL_ALLOW_DEV_LOGIN")]
        allow_dev_login: Option<bool>,

        /// Comma-separated additional allowed CORS origins.
        #[arg(long, env = "KEEL_CORS_ORIGINS", value_delimiter = ',')]
        cors_origins: Vec<String>,
    },

    /// Display local Super-Node identity, certificate state, and SQLite Hub storage statistics.
    Status {
        /// Emit machine-readable JSON status.
        #[arg(long)]
        json: bool,
    },

    /// Print clean SG-Oracle deployment templates (zero hardcoded secrets, 127.0.0.1 loopback API).
    PrintDeploy {
        /// Template format to render.
        #[arg(long, value_enum, default_value_t = DeployFormat::All)]
        format: DeployFormat,

        /// Public relay domain name to substitute into templates.
        #[arg(long, default_value = "relay.example.com")]
        domain: String,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum DeployFormat {
    All,
    DockerCompose,
    Systemd,
    IrohRelay,
}

#[tokio::main]
async fn main() -> Result<()> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("keel_server=info,keel_mesh=info"));
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(filter)
        .try_init();

    let cli = Cli::parse();
    let explicit_data_dir = cli.data_dir.is_some();
    let data_dir = cli.data_dir.unwrap_or_else(ServerPaths::default_data_dir);
    let paths = ServerPaths::new(data_dir);

    match cli.command {
        Commands::Init {
            host_name,
            listen,
            relay_url,
            privacy_mode,
            blob_quota_mb,
        } => cmd_init(&paths, host_name, listen, relay_url, privacy_mode, blob_quota_mb),

        Commands::Enroll {
            ticket,
            ticket_stdin,
            stdio,
            host_name,
            privacy_mode,
        } => {
            if stdio {
                cmd_enroll_stdio(&paths, explicit_data_dir, host_name).await
            } else {
                cmd_enroll(&paths, ticket, ticket_stdin, host_name, privacy_mode).await
            }
        }

        Commands::Run {
            listen,
            api_token,
            push_webhook_url,
            relay_url,
            privacy_mode,
            allow_tunnel_ports,
            no_scheduler,
            account_listen,
            public_url,
            google_client_id,
            google_client_secret,
            google_redirect_uri,
            web_dist_dir,
            allow_dev_login,
            cors_origins,
        } => {
            let account_cfg = if let Some(addr) =
                account_listen.filter(|s| !s.trim().is_empty())
            {
                Some(AccountServerConfig::from_overrides(
                    Some(addr),
                    public_url,
                    google_client_id,
                    google_client_secret,
                    google_redirect_uri,
                    web_dist_dir,
                    allow_dev_login,
                    cors_origins,
                )?)
            } else {
                None
            };
            cmd_run(
                &paths,
                listen,
                api_token,
                push_webhook_url,
                relay_url,
                privacy_mode,
                allow_tunnel_ports,
                no_scheduler,
                account_cfg,
            )
            .await
        }

        Commands::AccountServe {
            listen,
            public_url,
            google_client_id,
            google_client_secret,
            google_redirect_uri,
            web_dist_dir,
            allow_dev_login,
            cors_origins,
        } => {
            let account_cfg = AccountServerConfig::from_overrides(
                Some(listen),
                public_url,
                google_client_id,
                google_client_secret,
                google_redirect_uri,
                web_dist_dir,
                allow_dev_login,
                cors_origins,
            )?;
            cmd_account_serve(&paths, account_cfg).await
        }

        Commands::Status { json: as_json } => cmd_status(&paths, as_json),

        Commands::PrintDeploy { format, domain } => {
            cmd_print_deploy(format, &domain);
            Ok(())
        }
    }
}

fn cmd_init(
    paths: &ServerPaths,
    host_name: Option<String>,
    listen: String,
    relay_url: Option<String>,
    privacy_mode_str: String,
    blob_quota_mb: u64,
) -> Result<()> {
    paths.ensure_dirs()?;
    let _: SocketAddr = listen
        .parse()
        .with_context(|| format!("invalid --listen socket address '{listen}'"))?;

    let mut cfg = ServerConfig::load_or_default(&paths.config_path())?;
    if let Some(name) = host_name.filter(|n| !n.trim().is_empty()) {
        cfg.host_name = name.trim().to_string();
    }
    cfg.listen_addr = listen;
    cfg.privacy_mode = parse_privacy_mode(&privacy_mode_str)?;
    cfg.blob_quota_bytes = blob_quota_mb.max(1) * 1024 * 1024;
    if let Some(url) = relay_url.filter(|u| !u.trim().is_empty()) {
        cfg.relays = vec![RelayEndpointSpec {
            url,
            quic_port: Some(3478),
            pinned_bootstrap_ips: Vec::new(),
            is_private: true,
        }];
    }
    cfg.save(&paths.config_path())?;

    let vault = FileKeyVault::new(paths.vault_dir())?;
    let keys = vault.load_or_create_device_keys()?;
    let store = KeelHubStore::open_with_quota(paths.hub_db_path(), cfg.blob_quota_bytes)?;
    let _stats = store.stats()?;
    let (_token, newly_created_token) = load_or_create_api_token(&paths.api_token_path())?;

    println!("Keel Tier-2 Super-Node initialized");
    println!("  Data Dir     : {}", paths.root.display());
    println!("  Host Name    : {}", cfg.host_name);
    println!("  Role         : {} (hard privilege ceiling enforced)", NodeRole::SuperNode);
    println!("  Node ID      : {}", keys.node_id());
    println!("  Enc PubKey   : {}", hex::encode(keys.enc_pubkey()));
    println!("  HTTP Listen  : {} (loopback)", cfg.listen_addr);
    println!("  Hub SQLite   : {}", paths.hub_db_path().display());
    println!("  Blob Quota   : {} MiB", cfg.blob_quota_bytes / (1024 * 1024));
    println!(
        "  API Token    : {} ({})",
        paths.api_token_path().display(),
        if newly_created_token {
            "newly generated, mode 0600"
        } else {
            "existing"
        }
    );
    println!("\nNext step: enroll into your Personal Mesh using an Admin-issued SuperNode ticket:");
    println!(
        "  KEEL_ENROLL_TICKET=\"keel://enroll?v=2&t=...\" keel-server --data-dir {} enroll",
        paths.root.display()
    );
    Ok(())
}

async fn cmd_enroll(
    paths: &ServerPaths,
    ticket: Option<String>,
    ticket_stdin: bool,
    host_name: Option<String>,
    privacy_mode_override: Option<String>,
) -> Result<()> {
    paths.ensure_dirs()?;

    let ticket_uri = if ticket_stdin {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .context("failed to read enrollment ticket from stdin")?;
        buf.trim().to_string()
    } else if let Some(t) = ticket {
        t.trim().to_string()
    } else {
        bail!(
            "missing enrollment ticket: pass --ticket <uri>, --ticket-stdin, or set KEEL_ENROLL_TICKET"
        );
    };

    if ticket_uri.is_empty() {
        bail!("enrollment ticket URI is empty");
    }

    let mut cfg = ServerConfig::load_or_default(&paths.config_path())?;
    if let Some(name) = host_name.filter(|n| !n.trim().is_empty()) {
        cfg.host_name = name.trim().to_string();
        cfg.save(&paths.config_path())?;
    }
    let privacy = match privacy_mode_override {
        Some(raw) => parse_privacy_mode(&raw)?,
        None => cfg.privacy_mode,
    };

    let vault = FileKeyVault::new(paths.vault_dir())?;
    let keys = vault.load_or_create_device_keys()?;

    let (bundle, revocations, _key_rotations, parsed_ticket) =
        enroll_super_node_from_ticket(&keys, &ticket_uri, &cfg.host_name, privacy).await?;

    persist_super_node_cert(&paths.cert_bundle_path(), &bundle)?;
    let rev_bundles = revocations.missing_for_peer(&[]);
    if !rev_bundles.is_empty() {
        persist_revocations(&paths.revocations_path(), &rev_bundles)?;
    }
    match KeelHubStore::open_with_quota(paths.hub_db_path(), cfg.blob_quota_bytes) {
        Ok(store) => {
            if let Err(err) = persist_enroller_peer(&store, &bundle, &parsed_ticket) {
                tracing::warn!(%err, "failed to persist Admin enroller address for auto-reconnect");
            }
        }
        Err(err) => {
            tracing::warn!(%err, "failed to open hub.db to persist Admin enroller address");
        }
    }

    let sas = parsed_ticket.sas_code_for(&keys.node_id());
    println!("Super-Node enrolled successfully!");
    println!("  Mesh ID      : {} ({})", bundle.mesh_id(), bundle.mesh_id().short_fingerprint());
    println!("  Node ID      : {}", keys.node_id());
    println!("  Role         : {}", bundle.role());
    println!("  Scopes       : {}", bundle.scopes());
    println!("  SAS Code     : {sas}");
    println!("  Expires At   : {} (unix secs)", bundle.leaf.payload.expires_at);
    println!("  Cert Saved   : {}", paths.cert_bundle_path().display());
    Ok(())
}

async fn cmd_enroll_stdio(
    default_paths: &ServerPaths,
    explicit_data_dir: bool,
    host_name_arg: Option<String>,
) -> Result<()> {
    use tokio::io::{AsyncWriteExt, BufReader};

    let mut stdin_reader = BufReader::new(tokio::io::stdin());
    let mut stdout_writer = tokio::io::stdout();

    let challenge = read_ssh_enroll_challenge(&mut stdin_reader).await?;
    let paths = if !explicit_data_dir {
        if let Some(ref override_dir) = challenge
            .data_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            ServerPaths::new(PathBuf::from(override_dir))
        } else {
            default_paths.clone()
        }
    } else {
        default_paths.clone()
    };

    paths.ensure_dirs()?;
    let mut cfg = ServerConfig::load_or_default(&paths.config_path())?;
    if let Some(name) = host_name_arg
        .or_else(|| challenge.host_name.clone())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        cfg.host_name = name;
        cfg.save(&paths.config_path())?;
    } else if !paths.config_path().exists() {
        cfg.save(&paths.config_path())?;
    }
    let _ = load_or_create_api_token(&paths.api_token_path())?;

    let vault = FileKeyVault::new(paths.vault_dir())?;
    let keys = vault.load_or_create_device_keys()?;

    let (bundle, revocations, _key_rotations, parsed_ticket) = complete_ssh_enroll_over_stdio(
        &keys,
        &challenge,
        &cfg.host_name,
        &mut stdin_reader,
        &mut stdout_writer,
    )
    .await?;

    persist_super_node_cert(&paths.cert_bundle_path(), &bundle)?;
    let rev_bundles = revocations.missing_for_peer(&[]);
    if !rev_bundles.is_empty() {
        persist_revocations(&paths.revocations_path(), &rev_bundles)?;
    }
    match KeelHubStore::open_with_quota(paths.hub_db_path(), cfg.blob_quota_bytes) {
        Ok(store) => {
            if let Err(err) = persist_enroller_peer(&store, &bundle, &parsed_ticket) {
                tracing::warn!(%err, "failed to persist Admin enroller address after pure-SSH enroll");
            }
        }
        Err(err) => {
            tracing::warn!(%err, "failed to open hub.db after pure-SSH enroll");
        }
    }

    let report = SshEnrollCompleteReport {
        ok: true,
        node_id: keys.node_id().to_hex(),
        mesh_id: bundle.mesh_id().to_hex(),
        role: bundle.role().as_str().to_string(),
        display_name: cfg.host_name,
        sas_code: parsed_ticket.sas_code_for(&keys.node_id()),
        cert_path: Some(paths.cert_bundle_path().display().to_string()),
        error: None,
    };
    let mut line = serde_json::to_string(&report)?;
    line.push('\n');
    stdout_writer.write_all(line.as_bytes()).await?;
    stdout_writer.flush().await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn cmd_run(
    paths: &ServerPaths,
    listen: Option<String>,
    api_token: Option<String>,
    push_webhook_url: Option<String>,
    relay_url: Option<String>,
    privacy_mode_override: Option<String>,
    allow_tunnel_ports: Vec<u16>,
    no_scheduler: bool,
    account_cfg: Option<AccountServerConfig>,
) -> Result<()> {
    paths.ensure_dirs()?;
    let mut cfg = ServerConfig::load_or_default(&paths.config_path())?;
    if let Some(addr) = listen.filter(|s| !s.trim().is_empty()) {
        cfg.listen_addr = addr;
    }
    if let Some(raw_pm) = privacy_mode_override.filter(|s| !s.trim().is_empty()) {
        cfg.privacy_mode = parse_privacy_mode(&raw_pm)?;
    }
    if let Some(url) = relay_url.filter(|s| !s.trim().is_empty()) {
        cfg.relays = vec![RelayEndpointSpec {
            url,
            quic_port: Some(3478),
            pinned_bootstrap_ips: Vec::new(),
            is_private: true,
        }];
    }
    if !allow_tunnel_ports.is_empty() {
        cfg.allow_tunnel_ports = allow_tunnel_ports;
    }

    let listen_addr = cfg.parsed_listen_addr()?;
    if let Some(ref acc) = account_cfg {
        let acc_addr = acc.parsed_listen_addr()?;
        if acc_addr == listen_addr {
            bail!(
                "refusing to bind Account/Web Portal on the same socket as internal Super-Node ops API ({listen_addr})"
            );
        }
    }

    let vault = FileKeyVault::new(paths.vault_dir())?;
    let keys = vault.load_or_create_device_keys()?;
    let mobile_device_keys = keys.clone();
    let cert_bundle = load_super_node_cert(&paths.cert_bundle_path())?;
    let revocations = load_revocations(&paths.revocations_path())?;

    let store = KeelHubStore::open_with_quota(paths.hub_db_path(), cfg.blob_quota_bytes)?;
    let notifier = BlindPushNotifier::new(&cfg.host_name, push_webhook_url)?;
    let bot_runner = Arc::new(BotRunner::new(store.clone(), notifier));

    let token = match api_token.filter(|t| !t.trim().is_empty()) {
        Some(t) => t.trim().to_string(),
        None => load_or_create_api_token(&paths.api_token_path())?.0,
    };

    let runtime = Arc::new(
        SuperNodeRuntime::start(
            keys,
            cert_bundle,
            cfg.clone(),
            store.clone(),
            bot_runner.clone(),
            revocations,
        )
        .await?,
    );

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let peer_connector_handle =
        runtime.spawn_peer_connector(shutdown_rx.clone(), Duration::from_secs(20));
    let scheduler_handle = if !no_scheduler {
        Some(bot_runner.clone().spawn_scheduler(
            Duration::from_secs(cfg.scheduler_tick_secs.max(5)),
            shutdown_rx.clone(),
        ))
    } else {
        None
    };

    let public_url = account_cfg
        .as_ref()
        .map(|c| c.public_url.clone())
        .unwrap_or_else(|| DEFAULT_PUBLIC_URL.to_string());
    let bridge_hub = Arc::new(WorkstationBridgeHub::new(public_url));

    let api_state = HttpApiState {
        api_token: token,
        host_name: cfg.host_name.clone(),
        store: store.clone(),
        bot_runner: bot_runner.clone(),
        runtime: Some(runtime.clone()),
        bridge_hub: bridge_hub.clone(),
        capabilities: runtime.capabilities().clone(),
        started_at: Instant::now(),
    };

    let router = build_router(api_state);
    let listener = tokio::net::TcpListener::bind(listen_addr)
        .await
        .with_context(|| format!("failed to bind HTTP ops API on {listen_addr}"))?;
    let bound_addr = listener.local_addr()?;

    let mut account_server_handle = None;
    let mut bound_account_info: Option<(SocketAddr, AccountServerConfig)> = None;
    if let Some(acc_cfg) = account_cfg {
        let acc_listen = acc_cfg.parsed_listen_addr()?;
        let acc_store = AccountStore::open(paths.account_db_path())?;
        let mobile_gateway = Arc::new(MobileGatewayState::new(
            runtime.clone(),
            mobile_device_keys,
            bridge_hub.clone(),
            acc_cfg.public_url.clone(),
        ));
        let acc_state = AccountApiState::new(acc_cfg.clone(), acc_store)?
            .with_mobile_gateway(mobile_gateway);
        let acc_router = build_account_router(acc_state);
        let acc_listener = tokio::net::TcpListener::bind(acc_listen)
            .await
            .with_context(|| format!("failed to bind Account/Web Portal on {acc_listen}"))?;
        let acc_bound = acc_listener.local_addr()?;
        let mut acc_shutdown_rx = shutdown_rx.clone();
        let handle = tokio::spawn(async move {
            let server = axum::serve(
                acc_listener,
                acc_router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                let _ = acc_shutdown_rx.wait_for(|v| *v).await;
            });
            if let Err(err) = server.await {
                tracing::error!(%err, "Account/Web Portal HTTP server exited with error");
            }
        });
        account_server_handle = Some(handle);
        bound_account_info = Some((acc_bound, acc_cfg));
    }

    let status = runtime.status_snapshot()?;
    println!("Keel Tier-2 Super-Node running");
    println!("  Host Name    : {}", status.host_name);
    println!("  Mesh ID      : {} ({})", status.mesh_id, status.mesh_fingerprint);
    println!("  Node ID      : {}", status.node_id);
    println!("  Role         : {} [{}]", status.role, status.granted_scopes.join(", "));
    println!("  HTTP Ops API : http://{bound_addr} (Bearer auth required for /status & /v1/hub/*)");
    println!("  Hub SQLite   : {}", paths.hub_db_path().display());
    if let Some((acc_bound, acc_cfg)) = bound_account_info {
        println!(
            "  Account API  : http://{acc_bound} (public URL: {}, Google OAuth: {}, Dev Login: {})",
            acc_cfg.public_url,
            if acc_cfg.google_enabled() { "enabled" } else { "unconfigured" },
            if acc_cfg.allow_dev_login { "enabled" } else { "disabled" }
        );
        println!("  Account DB   : {}", paths.account_db_path().display());
        println!(
            "  Mobile GW    : http://{acc_bound}/api/mobile/v1/* (CertBundle + Ed25519-SHA256 + E2EE)"
        );
        if let Some(ref dist) = acc_cfg.web_dist_dir {
            println!("  Web Dist Dir : {}", dist.display());
        }
    }

    let mut shutdown_rx_http = shutdown_rx.clone();
    let http_server = axum::serve(listener, router).with_graceful_shutdown(async move {
        let _ = shutdown_rx_http.wait_for(|v| *v).await;
    });

    tokio::select! {
        res = http_server => {
            if let Err(err) = res {
                tracing::error!(%err, "HTTP ops server exited with error");
            }
        }
        _ = wait_for_shutdown_signal() => {
            tracing::info!("Shutdown signal received; stopping keel-server cleanly...");
            let _ = shutdown_tx.send(true);
        }
    }

    let _ = shutdown_tx.send(true);
    let _ = peer_connector_handle.await;
    if let Some(handle) = scheduler_handle {
        let _ = handle.await;
    }
    if let Some(handle) = account_server_handle {
        let _ = handle.await;
    }
    runtime.mesh_node().endpoint().close().await;
    Ok(())
}

async fn cmd_account_serve(paths: &ServerPaths, account_cfg: AccountServerConfig) -> Result<()> {
    std::fs::create_dir_all(&paths.root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&paths.root, std::fs::Permissions::from_mode(0o700));
    }

    let listen_addr = account_cfg.parsed_listen_addr()?;
    let store = AccountStore::open(paths.account_db_path())?;
    let state = AccountApiState::new(account_cfg.clone(), store)?;
    let router = build_account_router(state);

    let listener = tokio::net::TcpListener::bind(listen_addr)
        .await
        .with_context(|| format!("failed to bind Account/Web Portal on {listen_addr}"))?;
    let bound_addr = listener.local_addr()?;

    println!("Keel Account & Web Portal Server running");
    println!("  HTTP Listen  : http://{bound_addr}");
    println!("  Public URL   : {}", account_cfg.public_url);
    println!("  Account DB   : {}", paths.account_db_path().display());
    println!(
        "  Google OAuth : {}",
        if account_cfg.google_enabled() {
            format!("enabled (callback: {})", account_cfg.effective_google_redirect_uri())
        } else {
            "unconfigured (set KEEL_GOOGLE_CLIENT_ID & KEEL_GOOGLE_CLIENT_SECRET)".to_string()
        }
    );
    println!(
        "  Dev Login    : {}",
        if account_cfg.allow_dev_login {
            "enabled (localhost dev only)"
        } else {
            "disabled"
        }
    );
    if let Some(ref dist) = account_cfg.web_dist_dir {
        println!("  Web Dist Dir : {}", dist.display());
    }

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let server = axum::serve(listener, router).with_graceful_shutdown(async move {
        let _ = shutdown_rx.wait_for(|v| *v).await;
    });

    tokio::select! {
        res = server => {
            if let Err(err) = res {
                tracing::error!(%err, "Account/Web Portal HTTP server exited with error");
            }
        }
        _ = wait_for_shutdown_signal() => {
            tracing::info!("Shutdown signal received; stopping keel-server account-serve cleanly...");
            let _ = shutdown_tx.send(true);
        }
    }
    Ok(())
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn cmd_status(paths: &ServerPaths, as_json: bool) -> Result<()> {
    let cfg = ServerConfig::load_or_default(&paths.config_path())?;
    let vault_initialized = paths.vault_dir().join("device_keys.v2.json").exists();
    let node_id = if vault_initialized {
        let vault = FileKeyVault::new(paths.vault_dir())?;
        Some(vault.load_or_create_device_keys()?.node_id())
    } else {
        None
    };

    let cert = if paths.cert_bundle_path().exists() {
        Some(load_super_node_cert(&paths.cert_bundle_path())?)
    } else {
        None
    };

    let stats = if paths.hub_db_path().exists() {
        let store = KeelHubStore::open_with_quota(paths.hub_db_path(), cfg.blob_quota_bytes)?;
        Some(store.stats()?)
    } else {
        None
    };

    let capabilities = node_id.map(|nid| probe_super_node_capabilities(nid, &cfg.host_name, &cfg));

    if as_json {
        let out = json!({
            "service": "keel-server",
            "version": env!("CARGO_PKG_VERSION"),
            "dataDir": paths.root.display().to_string(),
            "initialized": vault_initialized,
            "enrolled": cert.is_some(),
            "hostName": cfg.host_name,
            "listenAddr": cfg.listen_addr,
            "privacyMode": cfg.privacy_mode,
            "nodeId": node_id.map(|n| n.to_hex()),
            "meshId": cert.as_ref().map(|c| c.mesh_id().to_hex()),
            "role": cert.as_ref().map(|c| c.role().as_str()).unwrap_or(NodeRole::SuperNode.as_str()),
            "grantedScopes": cert.as_ref().map(|c| c.scopes().to_names()),
            "certExpiresAt": cert.as_ref().map(|c| c.leaf.payload.expires_at),
            "hubStats": stats,
            "capabilities": capabilities,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    println!("Keel Tier-2 Super-Node Status");
    println!("  Data Dir     : {}", paths.root.display());
    println!("  Initialized  : {vault_initialized}");
    println!("  Enrolled     : {}", cert.is_some());
    println!("  Host Name    : {}", cfg.host_name);
    println!("  HTTP Listen  : {}", cfg.listen_addr);
    if let Some(nid) = node_id {
        println!("  Node ID      : {nid}");
    }
    if let Some(c) = cert {
        println!("  Mesh ID      : {} ({})", c.mesh_id(), c.mesh_id().short_fingerprint());
        println!("  Role         : {}", c.role());
        println!("  Scopes       : {}", c.scopes());
        println!("  Cert Expires : {}", c.leaf.payload.expires_at);
    }
    if let Some(st) = stats {
        println!("  Event Batches: {}", st.event_batch_count);
        println!(
            "  Blobs        : {} ({} / {} bytes)",
            st.blob_count, st.blob_bytes_used, st.blob_quota_bytes
        );
        println!("  Active Leases: {}", st.active_lease_count);
        println!("  Peers Cached : {}", st.peer_count);
        println!(
            "  Shared BOTs  : {} ({} total runs)",
            st.shared_bot_count, st.bot_run_count
        );
    }
    Ok(())
}

fn cmd_print_deploy(format: DeployFormat, domain: &str) {
    match format {
        DeployFormat::DockerCompose => {
            print!("{}", deploy_templates::render_docker_compose_yml(domain));
        }
        DeployFormat::Systemd => {
            print!("{}", deploy_templates::render_systemd_service(domain));
        }
        DeployFormat::IrohRelay => {
            print!("{}", deploy_templates::render_iroh_relay_toml(domain));
        }
        DeployFormat::All => {
            println!("=== deploy/sg-oracle/iroh-relay.toml ===");
            println!("{}", deploy_templates::render_iroh_relay_toml(domain));
            println!("=== deploy/sg-oracle/docker-compose.yml ===");
            println!("{}", deploy_templates::render_docker_compose_yml(domain));
            println!("=== deploy/sg-oracle/keel-server.service ===");
            print!("{}", deploy_templates::render_systemd_service(domain));
        }
    }
}
