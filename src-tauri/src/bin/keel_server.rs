use keel_lib::diagnostics::LogRingBuffer;
use keel_lib::remote::{KeelP2pServer, KernelServices, P2pRelayConfig, P2pServerConfig};
use keel_lib::types::DeviceScope;
use std::path::PathBuf;
use std::sync::Arc;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

fn print_usage() {
    eprintln!(
        "keel-server — Headless 7x24 Keel microkernel daemon (pure Rust iroh P2P)\n\n\
         USAGE:\n\
           keel-server [OPTIONS]\n\n\
         OPTIONS:\n\
           --data-dir <PATH>      Override Keel data directory (default ~/.keel)\n\
           --host-name <NAME>     Human-readable host display name\n\
           --relay-url <URL>      Use a self-hosted iroh-relay URL\n\
           --no-relay             Disable relays (LAN/direct UDP only)\n\
           --print-pair           Print a one-time pairing ticket URI on startup\n\
           --pair-ttl <SECS>      Pairing ticket TTL in seconds (default 600)\n\
           -h, --help             Show this help message"
    );
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut data_dir: Option<PathBuf> = None;
    let mut host_name: Option<String> = None;
    let mut relay = P2pRelayConfig::DefaultN0;
    let mut print_pair = false;
    let mut pair_ttl: u64 = 600;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data-dir" => {
                let val = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--data-dir requires a path"))?;
                data_dir = Some(PathBuf::from(val));
            }
            "--host-name" => {
                let val = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--host-name requires a value"))?;
                host_name = Some(val);
            }
            "--relay-url" => {
                let val = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--relay-url requires a URL"))?;
                relay = P2pRelayConfig::Custom(val);
            }
            "--no-relay" => {
                relay = P2pRelayConfig::Disabled;
            }
            "--print-pair" => {
                print_pair = true;
            }
            "--pair-ttl" => {
                let val = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--pair-ttl requires seconds"))?;
                pair_ttl = val.parse()?;
            }
            "-h" | "--help" => {
                print_usage();
                return Ok(());
            }
            other => {
                anyhow::bail!("unknown argument '{other}' (run with --help)");
            }
        }
    }

    let logs = Arc::new(LogRingBuffer::default_capacity());
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "keel_lib=info,keel_server=info".into());
    let _ = tracing_subscriber::registry()
        .with(env_filter)
        .with(tracing_subscriber::fmt::layer())
        .with(keel_lib::diagnostics::RingBufferLayer::new(logs.clone()))
        .try_init();

    let kernel = match data_dir {
        Some(dir) => KernelServices::open_in_dir(dir, logs, None)?,
        None => KernelServices::open_default(logs, None)?,
    };

    match kernel.start_mcp_hub().await {
        Ok(info) => {
            tracing::info!(
                "Keel Orchestrator MCP Hub listening at {} ({} tools)",
                info.url,
                info.tools.len()
            );
        }
        Err(err) => {
            tracing::warn!("Failed to start embedded Orchestrator MCP Hub: {err}");
        }
    }

    let mut cfg = P2pServerConfig::default();
    if let Some(name) = host_name {
        cfg.host_name = name;
    }
    cfg.relay = relay;

    kernel.start_blind_push_observer(Some(cfg.host_name.clone()));

    let server = KeelP2pServer::start(kernel.clone(), cfg).await?;
    let status = server.status();
    println!("Keel Server ready");
    println!("  Host Name   : {}", status.host_name);
    println!(
        "  Endpoint ID : {}",
        status.endpoint_id.as_deref().unwrap_or("-")
    );
    println!("  Data Dir    : {}", kernel.store.data_dir().display());
    if let Some(ref relay_url) = status.relay_url {
        println!("  Relay URL   : {relay_url}");
    }
    println!("  Paired Peers: {}", status.paired_device_count);

    if print_pair {
        let ticket = server.create_pairing_ticket(pair_ttl, Some(DeviceScope::full_owner_scopes()))?;
        println!("\nOne-time Pairing URI (expires {}):", ticket.expires_at);
        println!("  {}\n", ticket.uri);
    }

    tokio::signal::ctrl_c().await?;
    tracing::info!("Received Ctrl-C, shutting down keel-server...");
    server.stop().await;
    kernel.acp.shutdown_daemons().await;
    kernel.mcp_hub.stop().await;
    Ok(())
}
