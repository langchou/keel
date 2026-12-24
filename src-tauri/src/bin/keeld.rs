//! Standalone zero-GUI Keel microkernel daemon (`keeld`).
//!
//! Built with `--no-default-features --bin keeld` (zero Tauri/WebKit/AppKit/GTK linkage).

use keel_lib::daemon::{run_daemon_until_signal, DaemonRunConfig};
use keel_lib::diagnostics::{LogRingBuffer, RingBufferLayer};
use keel_lib::store::migration;
use std::path::PathBuf;
use std::sync::Arc;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

fn print_usage() {
    eprintln!(
        "keeld — Detached local Keel microkernel daemon\n\n\
         USAGE:\n\
           keeld [OPTIONS]\n\n\
         OPTIONS:\n\
           --data-dir <PATH>      Override Keel data directory (default KEEL_DATA_DIR or ~/.keel)\n\
           --port <PORT>          Bind explicit loopback TCP port (default 0 = ephemeral)\n\
           -V, --version          Print version and exit\n\
           -h, --help             Show this help message"
    );
}

fn main() -> anyhow::Result<()> {
    keel_lib::daemon::ensure_rustls_provider();
    let mut data_dir: Option<PathBuf> = None;
    let mut port: u16 = 0;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data-dir" => {
                let val = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--data-dir requires a path"))?;
                data_dir = Some(PathBuf::from(val));
            }
            "--port" => {
                let val = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--port requires a port number"))?;
                port = val.parse()?;
            }
            "-V" | "--version" => {
                println!("keeld {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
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

    // Mutate process environment strictly BEFORE spawning the multi-threaded Tokio runtime.
    let resolved_data_dir = match data_dir {
        Some(dir) => {
            std::env::set_var(migration::KEEL_DATA_DIR_ENV, &dir);
            dir
        }
        None => migration::resolve_default_data_dir()?,
    };

    let logs = Arc::new(LogRingBuffer::default_capacity());
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "keel_lib=info,keeld=info".into());
    let _ = tracing_subscriber::registry()
        .with(env_filter)
        .with(tracing_subscriber::fmt::layer())
        .with(RingBufferLayer::new(logs.clone()))
        .try_init();

    let mut config = DaemonRunConfig::for_data_dir(resolved_data_dir);
    config.port = port;
    if let Ok(ver) = std::env::var("KEEL_DAEMON_VERSION_OVERRIDE") {
        let trimmed = ver.trim().to_string();
        if !trimmed.is_empty() {
            config.version_override = Some(trimmed);
        }
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(run_daemon_until_signal(config, logs))
}
