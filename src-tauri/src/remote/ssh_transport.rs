//! OpenSSH local port-forward tunnel transport (`ssh -N -T -L`) & pure-SSH zero-UDP enrollment
//! for Keel Connect.
//!
//! Security & reliability invariants (Keel Connect SSH Spec v1.0):
//! - Zero password collection or plaintext credentials (`BatchMode=yes`, `PasswordAuthentication=no`).
//! - Zero shell interpolation (`Command::new("ssh")` + strict `ssh_target` validation + `--` boundary).
//! - NEVER passes `ClearAllForwardings=yes` (which clears `-L` forwards in OpenSSH) and ALWAYS
//!   passes `ControlMaster=no` + `ControlPath=none` so tunnels stay isolated from interactive shells.
//! - NEVER disables host key verification (`accept-new` default, `strict` optional).
//! - Three-layer anti-zombie guarantee: `kill_on_drop(true)` + explicit exit shutdown +
//!   `<data_dir>/ssh-tunnels.json` PID+cmdline fingerprint orphan cleanup on startup.
//! - Loopback `reqwest::Client` explicitly disables system proxies (`.no_proxy()`).

use crate::types::{
    MeshNodeTransportConfig, MeshTransportMode, SshHostKeyPolicy, DEFAULT_REMOTE_API_PORT,
};
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use keel_mesh::cert::CertBundle;
use keel_mesh::enroll::{
    EnrollResponse, SshEnrollChallenge, SshEnrollClientEnvelope, SshEnrollCompleteReport,
};
use keel_mesh::http_sig::{
    sign_http_request, tunnel_signing_body, verify_http_response, HEADER_MESH_CERT,
    HEADER_MESH_NONCE, HEADER_MESH_SIG, HEADER_MESH_TARGET, HEADER_MESH_TS, HEADER_SERVER_CERT,
    HEADER_SERVER_SIG, HEADER_TUNNEL_HOST, HEADER_TUNNEL_PORT, TUNNEL_UPGRADE_PROTOCOL,
};
use keel_mesh::identity::{DeviceKeypair, MeshId, NodeId as MeshNodeId};
use keel_mesh::node::MeshNode;
use keel_mesh::revocation::RevocationSet;
use keel_mesh::rpc::ExecOutputChannel;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, Mutex as AsyncMutex, Notify, RwLock};
use tokio::task::JoinHandle;

/// Bounded per-tunnel stderr ring buffer size (`4 KiB`, Spec §3.3.4).
pub const MAX_STDERR_RING_BYTES: usize = 4096;
/// Maximum single NDJSON line length accepted from `/v1/mesh/rpc` stream (`16 MiB`).
const MAX_NDJSON_LINE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum HTTP/1.1 upgrade response header block size (`16 KiB`).
const MAX_UPGRADE_HEADER_BYTES: usize = 16 * 1024;
/// Idle timeout per streaming chunk (server emits keepalive every 15s, so 45s = 3 missed ticks).
const STREAM_CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(45);
/// Periodic health probe interval once SSH tunnel is Ready.
const HEALTH_PROBE_INTERVAL: Duration = Duration::from_secs(15);
/// Single signed `ping` RPC probe timeout.
const HEALTH_PING_TIMEOUT: Duration = Duration::from_secs(5);
/// Total initial handshake timeout waiting for local forward port + `/healthz` + signed `ping`.
const INITIAL_HANDSHAKE_BUDGET: Duration = Duration::from_secs(12);

/// Static, zero-interpolation POSIX command locating `keel-server` on the remote Linux host and
/// execing `keel-server enroll --stdio`. All dynamic parameters (`ticketUri`, `hostName`, `dataDir`)
/// are streamed strictly inside JSON on stdin so argv/shell injection is mathematically impossible.
pub const STATIC_REMOTE_SSH_ENROLL_CMD: &str =
    r#"for b in keel-server /usr/local/bin/keel-server "$HOME/.local/bin/keel-server"; do if command -v "$b" >/dev/null 2>&1 || [ -x "$b" ]; then exec "$b" enroll --stdio; fi; done; echo 'KEEL_SERVER_NOT_FOUND' >&2; exit 127"#;

/* ── Standardized Diagnostic Codes (Spec §5.1.3) ── */

pub const DIAG_HOST_KEY_VERIFICATION_FAILED: &str = "HOST_KEY_VERIFICATION_FAILED";
pub const DIAG_SSH_AUTH_FAILED: &str = "SSH_AUTH_FAILED";
pub const DIAG_REMOTE_FORWARD_REJECTED: &str = "REMOTE_FORWARD_REJECTED";
pub const DIAG_SERVER_UPGRADE_REQUIRED: &str = "SERVER_UPGRADE_REQUIRED";
pub const DIAG_SSH_NETWORK_UNREACHABLE: &str = "SSH_NETWORK_UNREACHABLE";
pub const DIAG_SSH_CONFIG_INVALID: &str = "SSH_CONFIG_INVALID";
pub const DIAG_SSH_BINARY_NOT_FOUND: &str = "SSH_BINARY_NOT_FOUND";
pub const DIAG_KEEL_SERVER_NOT_FOUND: &str = "KEEL_SERVER_NOT_FOUND";
pub const DIAG_SSH_CONNECTING: &str = "SSH_CONNECTING";

/* ── Strict Anti-Injection Validation (Spec §5.1.1 & AC-2) ── */

fn is_ssh_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
}

/// Validates an SSH target string against `^(?:[A-Za-z0-9._-]+@)?(?:\[[0-9a-fA-F:]+\]|[A-Za-z0-9._-]+)$`
/// with strict leading-`-`, length (`1..=253`), whitespace, control-char, and metacharacter blocks.
pub fn validate_ssh_target(raw: &str) -> Result<String> {
    if raw.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n' || b == b'\t') {
        bail!("{DIAG_SSH_CONFIG_INVALID}: SSH 目标不能包含换行、制表符或控制字符");
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 253 {
        bail!("{DIAG_SSH_CONFIG_INVALID}: SSH 目标长度须在 1–253 字符之间");
    }
    if trimmed.starts_with('-') {
        bail!("{DIAG_SSH_CONFIG_INVALID}: SSH 目标严禁以 '-' 开头");
    }
    if trimmed.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
        bail!("{DIAG_SSH_CONFIG_INVALID}: SSH 目标不能包含空白或控制字符");
    }

    let (user_opt, host) = match trimmed.split_once('@') {
        Some((user, host)) => {
            if host.contains('@') {
                bail!("{DIAG_SSH_CONFIG_INVALID}: SSH 目标不能包含多个 '@'");
            }
            (Some(user), host)
        }
        None => (None, trimmed),
    };

    if let Some(user) = user_opt {
        if user.is_empty()
            || user.starts_with('-')
            || !user.bytes().all(is_ssh_ident_char)
        {
            bail!("{DIAG_SSH_CONFIG_INVALID}: SSH 用户名 '{user}' 含有非法字符");
        }
    }

    if host.is_empty() {
        bail!("{DIAG_SSH_CONFIG_INVALID}: SSH 主机地址不能为空");
    }
    if host.starts_with('[') && host.ends_with(']') {
        let inner = &host[1..host.len() - 1];
        if inner.is_empty()
            || !inner.bytes().all(|b| b.is_ascii_hexdigit() || b == b':')
            || inner.parse::<Ipv6Addr>().is_err()
        {
            bail!("{DIAG_SSH_CONFIG_INVALID}: SSH IPv6 地址 '{host}' 格式无效");
        }
    } else {
        if host.starts_with('-') || !host.bytes().all(is_ssh_ident_char) {
            bail!("{DIAG_SSH_CONFIG_INVALID}: SSH 主机名 '{host}' 含有非法字符或 Shell 元字符");
        }
    }

    Ok(trimmed.to_string())
}

/// Validates and expands an optional SSH private key path (`ssh_identity_file`).
pub fn expand_and_validate_identity_file(raw: &str) -> Result<PathBuf> {
    if raw.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n') {
        bail!("{DIAG_SSH_CONFIG_INVALID}: 私钥路径不能包含控制字符或换行");
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("{DIAG_SSH_CONFIG_INVALID}: 私钥路径为空");
    }
    if trimmed.starts_with('-') {
        bail!("{DIAG_SSH_CONFIG_INVALID}: 私钥路径严禁以 '-' 开头");
    }
    let expanded = if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        let home = dirs::home_dir().ok_or_else(|| {
            anyhow!("{DIAG_SSH_CONFIG_INVALID}: 无法解析当前用户主目录 '~'")
        })?;
        home.join(rest)
    } else if trimmed == "~" {
        bail!("{DIAG_SSH_CONFIG_INVALID}: 私钥路径必须指向具体密钥文件而非目录");
    } else {
        PathBuf::from(trimmed)
    };

    if !expanded.is_file() {
        bail!(
            "{DIAG_SSH_CONFIG_INVALID}: 未找到私钥文件 '{}'",
            expanded.display()
        );
    }
    Ok(expanded)
}

/// Validates a full `MeshNodeTransportConfig` prior to persistence or spawning `ssh`.
pub fn validate_ssh_transport_config(
    cfg: &MeshNodeTransportConfig,
) -> Result<MeshNodeTransportConfig> {
    let node_id = cfg.node_id.trim();
    if node_id.is_empty() {
        bail!("{DIAG_SSH_CONFIG_INVALID}: nodeId 不能为空");
    }

    if let Some(p) = cfg.ssh_port {
        if p == 0 {
            bail!("{DIAG_SSH_CONFIG_INVALID}: sshPort 必须在 1–65535 之间");
        }
    }
    let remote_api_port = if cfg.remote_api_port == 0 {
        DEFAULT_REMOTE_API_PORT
    } else {
        cfg.remote_api_port
    };

    let clean_target = match cfg.ssh_target.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) => Some(validate_ssh_target(t)?),
        None => None,
    };

    if cfg.transport_mode != MeshTransportMode::P2p && clean_target.is_none() {
        bail!("{DIAG_SSH_CONFIG_INVALID}: 启用 SSH 或自动模式必须填写 SSH 目标（如 hk 或 ubuntu@1.2.3.4）");
    }

    let clean_identity = match cfg
        .ssh_identity_file
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            let expanded = expand_and_validate_identity_file(raw)?;
            Some(expanded.to_string_lossy().into_owned())
        }
        None => None,
    };

    Ok(MeshNodeTransportConfig {
        node_id: node_id.to_string(),
        transport_mode: cfg.transport_mode,
        ssh_target: clean_target,
        ssh_port: cfg.ssh_port,
        ssh_identity_file: clean_identity,
        remote_api_port,
        host_key_policy: cfg.host_key_policy,
    })
}

/// Builds the exact OpenSSH argument vector for a hardened `-N -T -L` local port-forward tunnel.
///
/// Strictly follows Spec §5.1.2:
/// - NO `-o ClearAllForwardings=yes`
/// - Mandatory `-o ControlMaster=no -o ControlPath=none`
/// - Mandatory `--` immediately before `<ssh_target>`
pub fn build_ssh_tunnel_args(
    cfg: &MeshNodeTransportConfig,
    local_port: u16,
) -> Result<Vec<String>> {
    if local_port == 0 {
        bail!("{DIAG_SSH_CONFIG_INVALID}: local_port must be non-zero");
    }
    let validated = validate_ssh_transport_config(cfg)?;
    let target = validated.ssh_target.ok_or_else(|| {
        anyhow!("{DIAG_SSH_CONFIG_INVALID}: ssh_target is required for SSH tunnel")
    })?;

    let mut args = vec![
        "-N".to_string(),
        "-T".to_string(),
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        "PasswordAuthentication=no".to_string(),
        "-o".to_string(),
        "KbdInteractiveAuthentication=no".to_string(),
        "-o".to_string(),
        "ExitOnForwardFailure=yes".to_string(),
        "-o".to_string(),
        "ControlMaster=no".to_string(),
        "-o".to_string(),
        "ControlPath=none".to_string(),
        "-o".to_string(),
        "ConnectTimeout=10".to_string(),
        "-o".to_string(),
        "ServerAliveInterval=15".to_string(),
        "-o".to_string(),
        "ServerAliveCountMax=2".to_string(),
        "-o".to_string(),
        "TCPKeepAlive=yes".to_string(),
        "-o".to_string(),
        format!(
            "StrictHostKeyChecking={}",
            validated.host_key_policy.ssh_cli_value()
        ),
    ];

    if let Some(port) = validated.ssh_port {
        args.push("-p".to_string());
        args.push(port.to_string());
    }
    if let Some(ref id_file) = validated.ssh_identity_file {
        args.push("-i".to_string());
        args.push(id_file.clone());
    }

    args.push("-L".to_string());
    args.push(format!(
        "127.0.0.1:{local_port}:127.0.0.1:{}",
        validated.remote_api_port
    ));
    args.push("--".to_string());
    args.push(target);

    Ok(args)
}

/// Builds the hardened `tokio::process::Command` for spawning an OpenSSH `-N -T -L` tunnel.
pub fn build_ssh_tunnel_command(
    cfg: &MeshNodeTransportConfig,
    local_port: u16,
) -> Result<Command> {
    let args = build_ssh_tunnel_args(cfg, local_port)?;
    let mut cmd = Command::new("ssh");
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok(cmd)
}

/// Builds the exact hardened OpenSSH argument vector for pure-SSH zero-UDP first-time enrollment
/// (`ssh -T ... -- <ssh_target> <STATIC_REMOTE_SSH_ENROLL_CMD>`).
pub fn build_ssh_enroll_args(
    ssh_target: &str,
    ssh_port: Option<u16>,
    ssh_identity_file: Option<&str>,
    host_key_policy: SshHostKeyPolicy,
) -> Result<Vec<String>> {
    let target = validate_ssh_target(ssh_target)?;
    if let Some(p) = ssh_port {
        if p == 0 {
            bail!("{DIAG_SSH_CONFIG_INVALID}: sshPort 必须在 1–65535 之间");
        }
    }
    let expanded_id = match ssh_identity_file
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(
            expand_and_validate_identity_file(raw)?
                .to_string_lossy()
                .into_owned(),
        ),
        None => None,
    };

    let mut args = vec![
        "-T".to_string(),
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        "PasswordAuthentication=no".to_string(),
        "-o".to_string(),
        "KbdInteractiveAuthentication=no".to_string(),
        "-o".to_string(),
        "ControlMaster=no".to_string(),
        "-o".to_string(),
        "ControlPath=none".to_string(),
        "-o".to_string(),
        "ConnectTimeout=10".to_string(),
        "-o".to_string(),
        "ServerAliveInterval=15".to_string(),
        "-o".to_string(),
        "ServerAliveCountMax=2".to_string(),
        "-o".to_string(),
        "TCPKeepAlive=yes".to_string(),
        "-o".to_string(),
        format!("StrictHostKeyChecking={}", host_key_policy.ssh_cli_value()),
    ];
    if let Some(port) = ssh_port {
        args.push("-p".to_string());
        args.push(port.to_string());
    }
    if let Some(id_file) = expanded_id {
        args.push("-i".to_string());
        args.push(id_file);
    }
    args.push("--".to_string());
    args.push(target);
    args.push(STATIC_REMOTE_SSH_ENROLL_CMD.to_string());
    Ok(args)
}

/// Classifies captured OpenSSH stderr output into `(diag_code, concise_message, is_deterministic)`.
/// Deterministic faults stop background blind retries until the user changes config or clicks Probe.
pub fn classify_ssh_stderr(stderr_tail: &str) -> (&'static str, String, bool) {
    let lower = stderr_tail.to_ascii_lowercase();
    if lower.contains("keel_server_not_found") {
        return (
            DIAG_KEEL_SERVER_NOT_FOUND,
            "远端服务器尚未安装 keel-server（请先执行一行安装命令或由 Agent 自动安装）".to_string(),
            true,
        );
    }
    if lower.contains("remote host identification has changed")
        || lower.contains("host key verification failed")
    {
        return (
            DIAG_HOST_KEY_VERIFICATION_FAILED,
            "SSH 主机公钥校验失败或远端指纹已变更，请核查本地 ~/.ssh/known_hosts".to_string(),
            true,
        );
    }
    if lower.contains("permission denied")
        || lower.contains("no more authentication methods")
        || lower.contains("too many authentication failures")
    {
        return (
            DIAG_SSH_AUTH_FAILED,
            "SSH 密钥认证被拒绝，请检查 ~/.ssh/config、私钥路径或执行 ssh-add".to_string(),
            true,
        );
    }
    if lower.contains("channel_setup_fwd_listener")
        || lower.contains("administratively prohibited")
        || lower.contains("open failed: connect failed")
        || lower.contains("cannot listen to port")
    {
        return (
            DIAG_REMOTE_FORWARD_REJECTED,
            "SSH 端口转发被拒或远端 127.0.0.1:8790 未运行 keel-server（检查 sshd AllowTcpForwarding）"
                .to_string(),
            false,
        );
    }
    let snippet = stderr_tail
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(str::trim)
        .unwrap_or("SSH 连接中断或超时");
    let short: String = snippet.chars().take(160).collect();
    (
        DIAG_SSH_NETWORK_UNREACHABLE,
        format!("SSH 隧道暂不可达：{short}"),
        false,
    )
}

/* ── Layer-3 Orphan Process Persistence & Safe Fingerprint Cleanup (Spec §3.3.4 & AC-4) ── */

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PersistedSshTunnelRecord {
    pub pid: u32,
    pub node_id: String,
    pub local_port: u16,
    pub remote_api_port: u16,
    pub started_at: String,
}

fn ssh_tunnels_manifest_path(data_dir: &Path) -> PathBuf {
    data_dir.join("ssh-tunnels.json")
}

fn load_persisted_tunnel_records(data_dir: &Path) -> Vec<PersistedSshTunnelRecord> {
    let path = ssh_tunnels_manifest_path(data_dir);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_persisted_tunnel_records(
    data_dir: &Path,
    records: &[PersistedSshTunnelRecord],
) -> Result<()> {
    let path = ssh_tunnels_manifest_path(data_dir);
    if records.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    std::fs::create_dir_all(data_dir)?;
    let bytes = serde_json::to_vec_pretty(records)?;
    let tmp = data_dir.join(format!(".ssh-tunnels.json.tmp.{}", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &path).with_context(|| {
        let _ = std::fs::remove_file(&tmp);
        format!("failed to replace '{}'", path.display())
    })?;
    Ok(())
}

/// Checks whether a running process's command line strictly matches the expected `-L` forward fingerprint.
pub fn cmdline_matches_tunnel_fingerprint(
    cmdline: &str,
    local_port: u16,
    remote_api_port: u16,
) -> bool {
    let matches_with_boundary = |needle: &str| {
        let mut rest = cmdline;
        while let Some(idx) = rest.find(needle) {
            let after = &rest[idx + needle.len()..];
            let next_ok = after
                .bytes()
                .next()
                .map(|b| !b.is_ascii_digit())
                .unwrap_or(true);
            if next_ok {
                return true;
            }
            rest = &rest[idx + needle.len()..];
        }
        false
    };
    let spaced = format!("-L 127.0.0.1:{local_port}:127.0.0.1:{remote_api_port}");
    let compact = format!("-L127.0.0.1:{local_port}:127.0.0.1:{remote_api_port}");
    matches_with_boundary(&spaced) || matches_with_boundary(&compact)
}

#[cfg(unix)]
fn read_process_cmdline(pid: u32) -> Option<String> {
    let out = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "command="])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

#[cfg(windows)]
fn read_process_cmdline(pid: u32) -> Option<String> {
    let script = format!(
        "(Get-CimInstance Win32_Process -Filter \"ProcessId={pid}\").CommandLine"
    );
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

#[cfg(unix)]
pub fn is_pid_alive(pid: u32) -> bool {
    let exists = std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !exists {
        return false;
    }
    // Treat unreaped zombies (`Z` state) as already dead so Drop/Exit never stalls waiting on reap.
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => {
            let stat = String::from_utf8_lossy(&o.stdout);
            let trimmed = stat.trim();
            !trimmed.is_empty() && !trimmed.starts_with('Z')
        }
        _ => false,
    }
}

#[cfg(windows)]
pub fn is_pid_alive(pid: u32) -> bool {
    read_process_cmdline(pid).is_some()
}

#[cfg(unix)]
fn terminate_pids_batch_gracefully(pids: &[u32]) {
    let mut alive: Vec<u32> = pids.iter().copied().filter(|&p| is_pid_alive(p)).collect();
    if alive.is_empty() {
        return;
    }
    for &pid in &alive {
        let _ = std::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    for _ in 0..14 {
        std::thread::sleep(Duration::from_millis(15));
        alive.retain(|&p| is_pid_alive(p));
        if alive.is_empty() {
            return;
        }
    }
    for pid in alive {
        let _ = std::process::Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(unix)]
fn terminate_pid_gracefully(pid: u32) {
    terminate_pids_batch_gracefully(&[pid]);
}

#[cfg(windows)]
fn terminate_pids_batch_gracefully(pids: &[u32]) {
    for &pid in pids {
        terminate_pid_gracefully(pid);
    }
}

#[cfg(windows)]
fn terminate_pid_gracefully(pid: u32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Startup orphan recovery (Spec §3.3.4 Layer 3):
/// Reads `<data_dir>/ssh-tunnels.json`, checks each PID's live OS command line for an exact
/// `-L 127.0.0.1:<local_port>:127.0.0.1:<remote_api_port>` fingerprint (preventing PID-reuse
/// false kills), terminates matching orphan processes, and clears the stale manifest.
pub fn cleanup_orphaned_tunnels(data_dir: &Path) -> usize {
    let records = load_persisted_tunnel_records(data_dir);
    if records.is_empty() {
        return 0;
    }
    let mut terminated = 0usize;
    for rec in &records {
        if rec.pid == 0 || rec.pid == std::process::id() {
            continue;
        }
        if let Some(cmdline) = read_process_cmdline(rec.pid) {
            if cmdline_matches_tunnel_fingerprint(&cmdline, rec.local_port, rec.remote_api_port) {
                tracing::info!(
                    pid = rec.pid,
                    node_id = %rec.node_id,
                    local_port = rec.local_port,
                    "terminating orphaned Keel SSH tunnel process from previous run"
                );
                terminate_pid_gracefully(rec.pid);
                terminated += 1;
            } else {
                tracing::debug!(
                    pid = rec.pid,
                    "skipping stale ssh-tunnels.json PID whose cmdline no longer matches tunnel fingerprint"
                );
            }
        }
    }
    let _ = save_persisted_tunnel_records(data_dir, &[]);
    terminated
}

/* ── PrefixedTcpStream for zero-byte-loss HTTP/1.1 Upgrade splice ── */

pub struct PrefixedTcpStream {
    prefix: Vec<u8>,
    prefix_offset: usize,
    inner: TcpStream,
}

impl PrefixedTcpStream {
    pub fn new(prefix: Vec<u8>, inner: TcpStream) -> Self {
        Self {
            prefix,
            prefix_offset: 0,
            inner,
        }
    }
}

impl AsyncRead for PrefixedTcpStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.prefix_offset < self.prefix.len() {
            let remaining = &self.prefix[self.prefix_offset..];
            let to_copy = remaining.len().min(buf.remaining());
            buf.put_slice(&remaining[..to_copy]);
            self.prefix_offset += to_copy;
            if self.prefix_offset >= self.prefix.len() {
                self.prefix.clear();
                self.prefix_offset = 0;
            }
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for PrefixedTcpStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/* ── SshTransportClient State & Errors ── */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshTunnelState {
    Idle,
    Connecting,
    Ready,
    Reconnecting,
    StoppedError,
}

impl SshTunnelState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Connecting => "connecting",
            Self::Ready => "ready",
            Self::Reconnecting => "reconnecting",
            Self::StoppedError => "stopped_error",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SshTunnelRuntimeSnapshot {
    pub node_id: String,
    pub state: SshTunnelState,
    pub local_port: Option<u16>,
    pub rtt_ms: Option<u32>,
    pub server_version: Option<String>,
    pub diag_code: Option<String>,
    pub warning: Option<String>,
    pub last_checked_at_ms: i64,
}

#[derive(Debug, Clone)]
pub struct SshAuthContext {
    pub mesh_id: MeshId,
    pub self_bundle: CertBundle,
    pub revocations: RevocationSet,
}

pub type AuthContextLookup = Arc<dyn Fn() -> Option<SshAuthContext> + Send + Sync>;
pub type TransportStatusCallback = Arc<dyn Fn(&SshTunnelRuntimeSnapshot) + Send + Sync>;

#[derive(Debug)]
pub enum SshRpcCallError {
    /// SSH tunnel is unavailable, down, timed out, or server returned 404 (missing `/v1/mesh/rpc`).
    /// Eligible for transparent `auto` fallback to `iroh` P2P.
    TransportUnavailable {
        diag_code: String,
        message: String,
    },
    /// Remote server authenticated and rejected the RPC at application/policy level (e.g.
    /// `SCOPE_FORBIDDEN`, `PORT_NOT_ALLOWED`, `NODE_REVOKED`). Must NOT fall back silently.
    RemoteRejected {
        code: String,
        message: String,
    },
}

impl std::fmt::Display for SshRpcCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TransportUnavailable { diag_code, message } => {
                write!(f, "[{diag_code}] {message}")
            }
            Self::RemoteRejected { code, message } => write!(f, "{code}: {message}"),
        }
    }
}

impl std::error::Error for SshRpcCallError {}

struct ManagedNodeTunnel {
    config: MeshNodeTransportConfig,
    status: Arc<StdMutex<SshTunnelRuntimeSnapshot>>,
    wake: Arc<Notify>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl ManagedNodeTunnel {
    fn stop(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }
}

/// Manages persistent OpenSSH `-N -T -L` tunnels, health probing, exponential backoff,
/// mutual-PKI HTTP RPC/NDJSON streaming, HTTP Upgrade loopback tunneling, and anti-zombie cleanup.
pub struct SshTransportClient {
    data_dir: PathBuf,
    device_keys: DeviceKeypair,
    http: reqwest::Client,
    auth_lookup: Arc<StdMutex<Option<AuthContextLookup>>>,
    on_status_change: Arc<StdMutex<Option<TransportStatusCallback>>>,
    /// Serializes config apply / reconcile / stop / shutdown transitions so concurrent startup
    /// reconcilers cannot double-spawn `ssh` children or emit out-of-order lifecycle events.
    /// Never acquired by steady-state RPC, tunnel, or status-read hot paths.
    config_op_lock: AsyncMutex<()>,
    tunnels: RwLock<HashMap<String, ManagedNodeTunnel>>,
    /// Direct pre-bound loopback endpoints (used in tests or externally forwarded tunnels).
    direct_overrides: StdMutex<HashMap<String, SshTunnelRuntimeSnapshot>>,
    /// Live child PIDs indexed by `node_id` for synchronous termination in `RunEvent::Exit` / `Drop`.
    live_pids: Arc<StdMutex<HashMap<String, PersistedSshTunnelRecord>>>,
}

impl SshTransportClient {
    #[allow(deprecated)]
    pub fn new(data_dir: PathBuf, device_keys: DeviceKeypair) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let _ = cleanup_orphaned_tunnels(&data_dir);
        let http = reqwest::Client::builder()
            .no_proxy()
            .tcp_nodelay(true)
            .pool_max_idle_per_host(4)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            data_dir,
            device_keys,
            http,
            auth_lookup: Arc::new(StdMutex::new(None)),
            on_status_change: Arc::new(StdMutex::new(None)),
            config_op_lock: AsyncMutex::new(()),
            tunnels: RwLock::new(HashMap::new()),
            direct_overrides: StdMutex::new(HashMap::new()),
            live_pids: Arc::new(StdMutex::new(HashMap::new())),
        }
    }

    pub fn set_auth_lookup(&self, lookup: AuthContextLookup) {
        if let Ok(mut guard) = self.auth_lookup.lock() {
            *guard = Some(lookup);
        }
    }

    pub fn set_on_status_change(&self, callback: TransportStatusCallback) {
        if let Ok(mut guard) = self.on_status_change.lock() {
            *guard = Some(callback);
        }
    }

    pub fn current_auth_context(&self) -> Option<SshAuthContext> {
        self.auth_lookup
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|f| f()))
    }

    /// Registers a direct loopback port endpoint for `node_id` (primarily for automated tests
    /// simulating an active SSH `-L` port forward against a local `keel-server` router).
    pub fn register_direct_loopback_endpoint(
        &self,
        node_id: &str,
        local_port: u16,
        rtt_ms: u32,
        server_version: Option<String>,
    ) {
        let key = node_id.trim().to_string();
        let snap = SshTunnelRuntimeSnapshot {
            node_id: key.clone(),
            state: SshTunnelState::Ready,
            local_port: Some(local_port),
            rtt_ms: Some(rtt_ms),
            server_version,
            diag_code: None,
            warning: None,
            last_checked_at_ms: chrono::Utc::now().timestamp_millis(),
        };
        if let Ok(mut guard) = self.direct_overrides.lock() {
            guard.insert(key, snap.clone());
        }
        emit_status_change(&self.on_status_change, &snap);
    }

    /// Updates or removes a direct loopback override (used in tests to simulate tunnel drop/404).
    pub fn remove_direct_loopback_endpoint(&self, node_id: &str) {
        let key = node_id.trim();
        let removed = self
            .direct_overrides
            .lock()
            .ok()
            .and_then(|mut guard| guard.remove(key));
        if removed.is_some() {
            emit_status_change(
                &self.on_status_change,
                &SshTunnelRuntimeSnapshot {
                    node_id: key.to_string(),
                    state: SshTunnelState::Idle,
                    local_port: None,
                    rtt_ms: None,
                    server_version: None,
                    diag_code: None,
                    warning: None,
                    last_checked_at_ms: chrono::Utc::now().timestamp_millis(),
                },
            );
        }
    }

    /// Returns the live runtime snapshot for `node_id`, if tracked.
    pub async fn node_status(&self, node_id: &str) -> Option<SshTunnelRuntimeSnapshot> {
        let key = node_id.trim();
        if let Ok(guard) = self.direct_overrides.lock() {
            if let Some(snap) = guard.get(key) {
                return Some(snap.clone());
            }
        }
        let guard = self.tunnels.read().await;
        guard
            .get(key)
            .and_then(|m| m.status.lock().ok().map(|s| s.clone()))
    }

    /// Returns live snapshots for all currently managed SSH nodes.
    pub async fn all_statuses(&self) -> HashMap<String, SshTunnelRuntimeSnapshot> {
        let mut out = HashMap::new();
        {
            let guard = self.tunnels.read().await;
            for (k, m) in guard.iter() {
                if let Ok(s) = m.status.lock() {
                    out.insert(k.clone(), s.clone());
                }
            }
        }
        if let Ok(guard) = self.direct_overrides.lock() {
            for (k, v) in guard.iter() {
                out.insert(k.clone(), v.clone());
            }
        }
        out
    }

    /// Applies updated transport configuration for `node_id`:
    /// Applies a per-node transport config explicitly (e.g. user saved/updated config):
    /// - `P2p` or missing `ssh_target`: immediately stops & kills any running `ssh` child.
    /// - `Auto` or `Ssh` with `ssh_target`: starts or restarts the dedicated supervisor task
    ///   (and wakes an identical supervisor so deterministic errors can be retried after save).
    pub async fn apply_node_config(&self, cfg: MeshNodeTransportConfig) -> Result<()> {
        self.apply_node_config_inner(cfg, true).await
    }

    /// Passively reconciles a persisted transport config without disturbing direct overrides,
    /// active backoff timers, or deterministic-error paused supervisors (`StoppedError`).
    pub async fn reconcile_node_config(&self, cfg: MeshNodeTransportConfig) -> Result<()> {
        self.apply_node_config_inner(cfg, false).await
    }

    async fn apply_node_config_inner(
        &self,
        cfg: MeshNodeTransportConfig,
        explicit_user_update: bool,
    ) -> Result<()> {
        let _op_guard = self.config_op_lock.lock().await;
        let key = cfg.node_id.trim().to_string();
        if cfg.transport_mode == MeshTransportMode::P2p
            || cfg
                .ssh_target
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
        {
            let has_active = {
                let g = self.tunnels.read().await;
                g.contains_key(&key)
            } || self
                .direct_overrides
                .lock()
                .ok()
                .map(|g| g.contains_key(&key))
                .unwrap_or(false);
            if has_active {
                self.stop_node_unlocked(&key).await;
            }
            return Ok(());
        }

        let validated = validate_ssh_transport_config(&cfg)?;

        // Passive reconcile must never tear down an externally bound direct loopback override.
        if !explicit_user_update {
            let has_direct = self
                .direct_overrides
                .lock()
                .ok()
                .map(|g| g.contains_key(&key))
                .unwrap_or(false);
            if has_direct {
                return Ok(());
            }
        }

        // If identical config is already running, wake only on explicit user update/save.
        let mut resumed_snap: Option<SshTunnelRuntimeSnapshot> = None;
        let mut already_running = false;
        {
            let guard = self.tunnels.read().await;
            if let Some(existing) = guard.get(&key) {
                if existing.config == validated {
                    already_running = true;
                    if explicit_user_update {
                        let mut should_wake = true;
                        if let Ok(mut st) = existing.status.lock() {
                            if st.state == SshTunnelState::Ready {
                                should_wake = false;
                            } else if st.state == SshTunnelState::StoppedError {
                                st.state = SshTunnelState::Connecting;
                                st.diag_code = None;
                                st.warning = None;
                                st.rtt_ms = None;
                                st.last_checked_at_ms = chrono::Utc::now().timestamp_millis();
                                resumed_snap = Some(st.clone());
                            }
                        }
                        if should_wake {
                            existing.wake.notify_one();
                        }
                    }
                }
            }
        }
        if already_running {
            if let Some(snap) = resumed_snap {
                emit_status_change(&self.on_status_change, &snap);
            }
            return Ok(());
        }

        // Stop any previous tunnel for this node first so old PID is cleanly terminated.
        self.stop_node_unlocked(&key).await;

        let initial_snap = SshTunnelRuntimeSnapshot {
            node_id: key.clone(),
            state: SshTunnelState::Connecting,
            local_port: None,
            rtt_ms: None,
            server_version: None,
            diag_code: None,
            warning: None,
            last_checked_at_ms: chrono::Utc::now().timestamp_millis(),
        };
        let status = Arc::new(StdMutex::new(initial_snap.clone()));
        let wake = Arc::new(Notify::new());
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let (start_tx, start_rx) = oneshot::channel::<()>();

        let task = self.spawn_node_supervisor(
            validated.clone(),
            status.clone(),
            wake.clone(),
            start_rx,
            shutdown_rx,
        );

        let prev_tunnel = {
            let mut guard = self.tunnels.write().await;
            guard.insert(
                key.clone(),
                ManagedNodeTunnel {
                    config: validated,
                    status,
                    wake,
                    shutdown_tx: Some(shutdown_tx),
                    task,
                },
            )
        };
        if let Some(prev) = prev_tunnel {
            prev.stop();
        }
        // Publish `Connecting` AFTER inserting into `self.tunnels` (so `all_statuses()` sees it
        // immediately) and strictly BEFORE unblocking the supervisor task via `start_tx`.
        emit_status_change(&self.on_status_change, &initial_snap);
        let _ = start_tx.send(());
        Ok(())
    }

    /// Immediately stops the SSH tunnel for `node_id` and terminates its `ssh` child process.
    pub async fn stop_node(&self, node_id: &str) {
        let _op_guard = self.config_op_lock.lock().await;
        self.stop_node_unlocked(node_id).await;
    }

    /// Lock-light stop used by passive reconciliation (`reconcile_ssh_tunnels_from_store`) so
    /// already-stopped `p2p`/revoked rows skip `config_op_lock` and exclusive write locks.
    pub async fn stop_node_if_tracked(&self, node_id: &str) {
        let key = node_id.trim();
        let tracked = {
            let guard = self.tunnels.read().await;
            guard.contains_key(key)
        } || self
            .direct_overrides
            .lock()
            .ok()
            .is_some_and(|g| g.contains_key(key))
            || self
                .live_pids
                .lock()
                .ok()
                .is_some_and(|g| g.contains_key(key));
        if !tracked {
            return;
        }
        self.stop_node(key).await;
    }

    async fn stop_node_unlocked(&self, node_id: &str) {
        let key = node_id.trim();
        let removed = {
            let mut guard = self.tunnels.write().await;
            guard.remove(key)
        };
        if let Some(managed) = removed {
            managed.stop();
            emit_status_change(
                &self.on_status_change,
                &SshTunnelRuntimeSnapshot {
                    node_id: key.to_string(),
                    state: SshTunnelState::Idle,
                    local_port: None,
                    rtt_ms: None,
                    server_version: None,
                    diag_code: None,
                    warning: None,
                    last_checked_at_ms: chrono::Utc::now().timestamp_millis(),
                },
            );
        }
        self.remove_direct_loopback_endpoint(key);
        let pid_rec = {
            if let Ok(mut map) = self.live_pids.lock() {
                let rec = map.remove(key);
                if rec.is_some() {
                    let remaining: Vec<PersistedSshTunnelRecord> =
                        map.values().cloned().collect();
                    let _ = save_persisted_tunnel_records(&self.data_dir, &remaining);
                }
                rec
            } else {
                None
            }
        };
        if let Some(rec) = pid_rec {
            let _ = tokio::task::spawn_blocking(move || {
                if is_pid_alive(rec.pid) {
                    terminate_pid_gracefully(rec.pid);
                }
            })
            .await;
        }
    }

    /// Triggers immediate backoff reset + wake on `node_id` (used by Refresh & Probe).
    pub async fn wake_node(&self, node_id: &str) {
        let guard = self.tunnels.read().await;
        if let Some(m) = guard.get(node_id.trim()) {
            m.wake.notify_one();
        }
    }

    /// Wakes supervised SSH tunnels that are actively connecting or reconnecting (e.g. once local
    /// `MeshNode` auth context finishes booting), without disturbing `Ready` tunnels or
    /// deterministic `StoppedError` pauses.
    pub async fn wake_all_nodes(&self) {
        let guard = self.tunnels.read().await;
        for managed in guard.values() {
            let should_wake = managed.status.lock().ok().is_some_and(|s| {
                matches!(
                    s.state,
                    SshTunnelState::Connecting | SshTunnelState::Reconnecting
                )
            });
            if should_wake {
                managed.wake.notify_one();
            }
        }
    }

    /// Synchronously terminates every active `ssh` child process (safe in `tauri::RunEvent::Exit` & `Drop`).
    pub fn shutdown_all_sync(&self) {
        if let Ok(mut tunnels) = self.tunnels.try_write() {
            for (_, m) in tunnels.drain() {
                m.stop();
            }
        }
        let records: Vec<PersistedSshTunnelRecord> = self
            .live_pids
            .lock()
            .ok()
            .map(|mut map| map.drain().map(|(_, v)| v).collect())
            .unwrap_or_default();
        let pids: Vec<u32> = records.iter().map(|r| r.pid).collect();
        terminate_pids_batch_gracefully(&pids);
        let _ = save_persisted_tunnel_records(&self.data_dir, &[]);
    }

    /// Async shutdown terminating all managed SSH tunnel tasks and child processes cleanly.
    pub async fn shutdown_all(&self) {
        let _op_guard = self.config_op_lock.lock().await;
        let drained: Vec<ManagedNodeTunnel> = {
            let mut guard = self.tunnels.write().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for m in drained {
            m.stop();
        }
        let records: Vec<PersistedSshTunnelRecord> = self
            .live_pids
            .lock()
            .ok()
            .map(|mut map| map.drain().map(|(_, v)| v).collect())
            .unwrap_or_default();
        let data_dir = self.data_dir.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let pids: Vec<u32> = records.iter().map(|r| r.pid).collect();
            terminate_pids_batch_gracefully(&pids);
            let _ = save_persisted_tunnel_records(&data_dir, &[]);
        })
        .await;
    }

    /// Performs an immediate end-to-end probe against `node_id`'s SSH tunnel (`/healthz` + signed `ping`).
    pub async fn probe_node(
        &self,
        node_id: &str,
        peer_id: &MeshNodeId,
        auth: &SshAuthContext,
    ) -> SshTunnelRuntimeSnapshot {
        let key = node_id.trim();

        // Direct override path (tests / external forward)
        if let Some(direct_port) = self
            .direct_overrides
            .lock()
            .ok()
            .and_then(|g| g.get(key).and_then(|s| s.local_port))
        {
            let snap = probe_forwarded_port(
                &self.http,
                &self.device_keys,
                auth,
                key,
                peer_id,
                direct_port,
            )
            .await;
            let mut should_emit = true;
            if let Ok(mut g) = self.direct_overrides.lock() {
                if let Some(prev) = g.get(key) {
                    should_emit = should_notify_status_change(prev, &snap);
                }
                g.insert(key.to_string(), snap.clone());
            }
            if should_emit {
                emit_status_change(&self.on_status_change, &snap);
            }
            return snap;
        }

        // Reset any stale StoppedError before waking non-Ready supervisors so we wait for a fresh
        // reconnect attempt. Do NOT wake an already-Ready supervisor (we probe its port directly
        // below without racing the supervisor's health-probe loop).
        let mut reset_snap: Option<SshTunnelRuntimeSnapshot> = None;
        {
            let guard = self.tunnels.read().await;
            if let Some(m) = guard.get(key) {
                let mut should_wake = true;
                if let Ok(mut st) = m.status.lock() {
                    if st.state == SshTunnelState::Ready {
                        should_wake = false;
                    } else if st.state == SshTunnelState::StoppedError {
                        st.state = SshTunnelState::Connecting;
                        st.diag_code = None;
                        st.warning = None;
                        st.rtt_ms = None;
                        st.last_checked_at_ms = chrono::Utc::now().timestamp_millis();
                        reset_snap = Some(st.clone());
                    }
                }
                if should_wake {
                    m.wake.notify_one();
                }
            }
        }
        if let Some(snap) = reset_snap {
            emit_status_change(&self.on_status_change, &snap);
        }

        // Wait up to 12s for supervisor to transition out of Connecting/Reconnecting
        let deadline = Instant::now() + INITIAL_HANDSHAKE_BUDGET;
        loop {
            if let Some(snap) = self.node_status(key).await {
                if snap.state == SshTunnelState::Ready {
                    if let Some(port) = snap.local_port {
                        let fresh = probe_forwarded_port(
                            &self.http,
                            &self.device_keys,
                            auth,
                            key,
                            peer_id,
                            port,
                        )
                        .await;
                        let mut should_emit = false;
                        let mut result_snap = fresh.clone();
                        {
                            let guard = self.tunnels.read().await;
                            if let Some(m) = guard.get(key) {
                                let mut same_generation = false;
                                if let Ok(mut st) = m.status.lock() {
                                    // Guard against clobbering a concurrent supervisor transition
                                    // (e.g. deterministic StoppedError / HOST_KEY_VERIFICATION_FAILED
                                    // or a newer forwarded port) that happened while our probe ran.
                                    if st.state == SshTunnelState::Ready
                                        && st.local_port == Some(port)
                                    {
                                        same_generation = true;
                                        should_emit = should_notify_status_change(&st, &fresh);
                                        *st = fresh.clone();
                                    } else {
                                        result_snap = st.clone();
                                    }
                                }
                                if same_generation && fresh.state != SshTunnelState::Ready {
                                    m.wake.notify_one();
                                }
                            }
                        }
                        if should_emit {
                            emit_status_change(&self.on_status_change, &result_snap);
                        }
                        return result_snap;
                    }
                }
                if snap.state == SshTunnelState::StoppedError && snap.diag_code.is_some() {
                    return snap;
                }
                if Instant::now() >= deadline {
                    return snap;
                }
            } else {
                return SshTunnelRuntimeSnapshot {
                    node_id: key.to_string(),
                    state: SshTunnelState::Idle,
                    local_port: None,
                    rtt_ms: None,
                    server_version: None,
                    diag_code: Some(DIAG_SSH_CONFIG_INVALID.to_string()),
                    warning: Some("该节点尚未配置 SSH 通道".to_string()),
                    last_checked_at_ms: chrono::Utc::now().timestamp_millis(),
                };
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
    }

    /// Resolves the currently ready local forwarded port for `node_id`, optionally waiting briefly
    /// if the tunnel is still finishing initial connection.
    async fn resolve_ready_local_port(
        &self,
        node_id: &str,
        wait_if_connecting: Duration,
    ) -> std::result::Result<u16, SshRpcCallError> {
        let key = node_id.trim();
        let deadline = Instant::now() + wait_if_connecting;
        loop {
            if let Some(snap) = self.node_status(key).await {
                if snap.state == SshTunnelState::Ready {
                    if let Some(port) = snap.local_port {
                        return Ok(port);
                    }
                }
                if snap.state == SshTunnelState::StoppedError {
                    return Err(SshRpcCallError::TransportUnavailable {
                        diag_code: snap
                            .diag_code
                            .unwrap_or_else(|| DIAG_SSH_NETWORK_UNREACHABLE.to_string()),
                        message: snap
                            .warning
                            .unwrap_or_else(|| "SSH 隧道处于错误停机状态".to_string()),
                    });
                }
                if Instant::now() >= deadline {
                    return Err(SshRpcCallError::TransportUnavailable {
                        diag_code: snap
                            .diag_code
                            .unwrap_or_else(|| DIAG_SSH_NETWORK_UNREACHABLE.to_string()),
                        message: snap
                            .warning
                            .unwrap_or_else(|| "SSH 隧道尚未就绪或正在重连中".to_string()),
                    });
                }
            } else {
                return Err(SshRpcCallError::TransportUnavailable {
                    diag_code: DIAG_SSH_CONFIG_INVALID.to_string(),
                    message: "节点未启用 SSH 隧道".to_string(),
                });
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    }

    async fn mark_node_degraded(
        &self,
        node_id: &str,
        expected_local_port: u16,
        diag_code: &str,
        warning: String,
        stop_retry: bool,
    ) {
        let key = node_id.trim();
        let next_state = if stop_retry {
            SshTunnelState::StoppedError
        } else {
            SshTunnelState::Reconnecting
        };
        let mut notify_snap: Option<SshTunnelRuntimeSnapshot> = None;
        let mut handled_direct = false;
        if let Ok(mut g) = self.direct_overrides.lock() {
            if let Some(s) = g.get_mut(key) {
                handled_direct = true;
                // Only degrade the exact tunnel generation (`expected_local_port`) and never
                // let a transient failure erase a deterministic `StoppedError` (e.g. HostKey mismatch).
                if s.local_port == Some(expected_local_port)
                    && (stop_retry || s.state != SshTunnelState::StoppedError)
                {
                    let prev = s.clone();
                    s.state = next_state;
                    s.diag_code = Some(diag_code.to_string());
                    s.warning = Some(warning.clone());
                    s.rtt_ms = None;
                    s.last_checked_at_ms = chrono::Utc::now().timestamp_millis();
                    if should_notify_status_change(&prev, s) {
                        notify_snap = Some(s.clone());
                    }
                }
            }
        }
        if handled_direct {
            if let Some(snap) = notify_snap {
                emit_status_change(&self.on_status_change, &snap);
            }
            return;
        }
        {
            let guard = self.tunnels.read().await;
            if let Some(m) = guard.get(key) {
                let mut wake_ready_supervisor = false;
                if let Ok(mut s) = m.status.lock() {
                    if s.local_port == Some(expected_local_port)
                        && (stop_retry || s.state != SshTunnelState::StoppedError)
                    {
                        let prev = s.clone();
                        s.state = next_state;
                        s.diag_code = Some(diag_code.to_string());
                        s.warning = Some(warning);
                        s.rtt_ms = None;
                        s.last_checked_at_ms = chrono::Utc::now().timestamp_millis();
                        if should_notify_status_change(&prev, &s) {
                            notify_snap = Some(s.clone());
                        }
                        if prev.state == SshTunnelState::Ready {
                            wake_ready_supervisor = true;
                        }
                    }
                }
                if wake_ready_supervisor {
                    m.wake.notify_one();
                }
            }
        }
        if let Some(snap) = notify_snap {
            emit_status_change(&self.on_status_change, &snap);
        }
    }

    /// Executes a unary mutual-PKI signed `POST /v1/mesh/rpc` call over `node_id`'s SSH tunnel.
    #[allow(clippy::too_many_arguments)]
    pub async fn call_rpc(
        &self,
        node_id: &str,
        peer_id: &MeshNodeId,
        auth: &SshAuthContext,
        method: &str,
        params: Value,
        deadline_ms: u32,
        wait_connect: Duration,
    ) -> std::result::Result<Value, SshRpcCallError> {
        let local_port = self.resolve_ready_local_port(node_id, wait_connect).await?;
        let url = format!("http://127.0.0.1:{local_port}/v1/mesh/rpc");
        let body = serde_json::to_vec(&json!({
            "method": method,
            "params": params,
            "expectStream": false,
            "deadlineMs": deadline_ms,
        }))
        .map_err(|e| SshRpcCallError::RemoteRejected {
            code: "SERIALIZATION_ERROR".to_string(),
            message: e.to_string(),
        })?;

        let ts_ms = chrono::Utc::now().timestamp_millis();
        let hdrs = sign_http_request(
            &self.device_keys,
            &auth.self_bundle,
            peer_id,
            "POST",
            "/v1/mesh/rpc",
            &body,
            ts_ms,
        )
        .map_err(|e| SshRpcCallError::RemoteRejected {
            code: "SIGN_ERROR".to_string(),
            message: e.to_string(),
        })?;

        let req_timeout =
            Duration::from_millis(u64::from(deadline_ms.clamp(2_000, 600_000)).saturating_add(3_000));
        let resp = self
            .http
            .post(&url)
            .timeout(req_timeout)
            .header(HEADER_MESH_CERT, &hdrs.cert_b64)
            .header(HEADER_MESH_TARGET, &hdrs.target_hex)
            .header(HEADER_MESH_TS, hdrs.ts_ms.to_string())
            .header(HEADER_MESH_NONCE, &hdrs.nonce_hex)
            .header(HEADER_MESH_SIG, &hdrs.sig_b64)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| {
                let msg = format!("SSH 隧道请求失败：{e}");
                SshRpcCallError::TransportUnavailable {
                    diag_code: DIAG_SSH_NETWORK_UNREACHABLE.to_string(),
                    message: msg,
                }
            });

        let resp = match resp {
            Ok(r) => r,
            Err(err) => {
                self.mark_node_degraded(
                    node_id,
                    local_port,
                    DIAG_SSH_NETWORK_UNREACHABLE,
                    err.to_string(),
                    false,
                )
                .await;
                return Err(err);
            }
        };

        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            let msg = "远端 keel-server 尚未支持 /v1/mesh/rpc（请升级远端服务端）".to_string();
            self.mark_node_degraded(
                node_id,
                local_port,
                DIAG_SERVER_UPGRADE_REQUIRED,
                msg.clone(),
                true,
            )
            .await;
            return Err(SshRpcCallError::TransportUnavailable {
                diag_code: DIAG_SERVER_UPGRADE_REQUIRED.to_string(),
                message: msg,
            });
        }

        // Verify server mutual Ed25519 signature on 200 OK (and when headers present on 4xx)
        let srv_cert = resp
            .headers()
            .get(HEADER_SERVER_CERT)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let srv_sig = resp
            .headers()
            .get(HEADER_SERVER_SIG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);

        if status.is_success() {
            let (Some(cert_b64), Some(sig_b64)) = (srv_cert.as_deref(), srv_sig.as_deref()) else {
                return Err(SshRpcCallError::TransportUnavailable {
                    diag_code: DIAG_SERVER_UPGRADE_REQUIRED.to_string(),
                    message: "远端响应缺少 X-Keel-Server-* 反向签名头".to_string(),
                });
            };
            verify_http_response(
                cert_b64,
                sig_b64,
                &auth.mesh_id,
                peer_id,
                &auth.revocations,
                &hdrs.nonce,
                status.as_u16(),
                chrono::Utc::now().timestamp(),
            )
            .map_err(|e| SshRpcCallError::RemoteRejected {
                code: "SERVER_IDENTITY_MISMATCH".to_string(),
                message: format!("SSH 隧道对端节点身份验签失败（可能连错主机）：{e}"),
            })?;
        } else if let (Some(cert_b64), Some(sig_b64)) = (srv_cert.as_deref(), srv_sig.as_deref()) {
            verify_http_response(
                cert_b64,
                sig_b64,
                &auth.mesh_id,
                peer_id,
                &auth.revocations,
                &hdrs.nonce,
                status.as_u16(),
                chrono::Utc::now().timestamp(),
            )
            .map_err(|e| SshRpcCallError::RemoteRejected {
                code: "SERVER_IDENTITY_MISMATCH".to_string(),
                message: format!("SSH 隧道对端节点身份验签失败（可能连错主机）：{e}"),
            })?;
        }

        let payload: Value = resp.json().await.map_err(|e| {
            SshRpcCallError::TransportUnavailable {
                diag_code: DIAG_SSH_NETWORK_UNREACHABLE.to_string(),
                message: format!("解析 SSH RPC 响应失败：{e}"),
            }
        })?;

        if payload.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(payload.get("result").cloned().unwrap_or(Value::Null));
        }

        let code = payload
            .pointer("/error/code")
            .and_then(Value::as_str)
            .unwrap_or(if status == reqwest::StatusCode::FORBIDDEN {
                "SCOPE_FORBIDDEN"
            } else {
                "RPC_ERROR"
            })
            .to_string();
        let message = payload
            .pointer("/error/message")
            .and_then(Value::as_str)
            .or_else(|| payload.get("error").and_then(Value::as_str))
            .unwrap_or("remote SSH RPC failed")
            .to_string();
        Err(SshRpcCallError::RemoteRejected { code, message })
    }

    /// Executes a streaming NDJSON `POST /v1/mesh/rpc` (`expectStream: true`) call over `node_id`'s
    /// SSH tunnel, invoking `on_chunk` in real time for every `stream_chunk` frame while silently
    /// ignoring `keepalive` heartbeats.
    #[allow(clippy::too_many_arguments)]
    pub async fn call_rpc_stream<F>(
        &self,
        node_id: &str,
        peer_id: &MeshNodeId,
        auth: &SshAuthContext,
        method: &str,
        params: Value,
        deadline_ms: u32,
        wait_connect: Duration,
        mut on_chunk: F,
    ) -> std::result::Result<Value, SshRpcCallError>
    where
        F: FnMut(ExecOutputChannel, Vec<u8>) + Send,
    {
        let local_port = self.resolve_ready_local_port(node_id, wait_connect).await?;
        let url = format!("http://127.0.0.1:{local_port}/v1/mesh/rpc");
        let body = serde_json::to_vec(&json!({
            "method": method,
            "params": params,
            "expectStream": true,
            "deadlineMs": deadline_ms,
        }))
        .map_err(|e| SshRpcCallError::RemoteRejected {
            code: "SERIALIZATION_ERROR".to_string(),
            message: e.to_string(),
        })?;

        let ts_ms = chrono::Utc::now().timestamp_millis();
        let hdrs = sign_http_request(
            &self.device_keys,
            &auth.self_bundle,
            peer_id,
            "POST",
            "/v1/mesh/rpc",
            &body,
            ts_ms,
        )
        .map_err(|e| SshRpcCallError::RemoteRejected {
            code: "SIGN_ERROR".to_string(),
            message: e.to_string(),
        })?;

        let send_res = tokio::time::timeout(
            Duration::from_secs(15),
            self.http
                .post(&url)
                .header(HEADER_MESH_CERT, &hdrs.cert_b64)
                .header(HEADER_MESH_TARGET, &hdrs.target_hex)
                .header(HEADER_MESH_TS, hdrs.ts_ms.to_string())
                .header(HEADER_MESH_NONCE, &hdrs.nonce_hex)
                .header(HEADER_MESH_SIG, &hdrs.sig_b64)
                .header("content-type", "application/json")
                .body(body)
                .send(),
        )
        .await;

        let mut resp = match send_res {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                let msg = format!("SSH 流式请求建连失败：{e}");
                self.mark_node_degraded(
                    node_id,
                    local_port,
                    DIAG_SSH_NETWORK_UNREACHABLE,
                    msg.clone(),
                    false,
                )
                .await;
                return Err(SshRpcCallError::TransportUnavailable {
                    diag_code: DIAG_SSH_NETWORK_UNREACHABLE.to_string(),
                    message: msg,
                });
            }
            Err(_) => {
                let msg = "SSH 流式请求响应头超时".to_string();
                self.mark_node_degraded(
                    node_id,
                    local_port,
                    DIAG_SSH_NETWORK_UNREACHABLE,
                    msg.clone(),
                    false,
                )
                .await;
                return Err(SshRpcCallError::TransportUnavailable {
                    diag_code: DIAG_SSH_NETWORK_UNREACHABLE.to_string(),
                    message: msg,
                });
            }
        };

        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            let msg = "远端 keel-server 尚未支持 /v1/mesh/rpc（请升级远端服务端）".to_string();
            self.mark_node_degraded(
                node_id,
                local_port,
                DIAG_SERVER_UPGRADE_REQUIRED,
                msg.clone(),
                true,
            )
            .await;
            return Err(SshRpcCallError::TransportUnavailable {
                diag_code: DIAG_SERVER_UPGRADE_REQUIRED.to_string(),
                message: msg,
            });
        }

        if !status.is_success() {
            let payload: Value = resp.json().await.unwrap_or(Value::Null);
            let code = payload
                .pointer("/error/code")
                .and_then(Value::as_str)
                .unwrap_or("RPC_ERROR")
                .to_string();
            let message = payload
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("remote streaming RPC rejected")
                .to_string();
            return Err(SshRpcCallError::RemoteRejected { code, message });
        }

        let srv_cert = resp
            .headers()
            .get(HEADER_SERVER_CERT)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| SshRpcCallError::TransportUnavailable {
                diag_code: DIAG_SERVER_UPGRADE_REQUIRED.to_string(),
                message: "远端流式响应缺少 X-Keel-Server-Cert".to_string(),
            })?;
        let srv_sig = resp
            .headers()
            .get(HEADER_SERVER_SIG)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| SshRpcCallError::TransportUnavailable {
                diag_code: DIAG_SERVER_UPGRADE_REQUIRED.to_string(),
                message: "远端流式响应缺少 X-Keel-Server-Sig".to_string(),
            })?;
        verify_http_response(
            srv_cert,
            srv_sig,
            &auth.mesh_id,
            peer_id,
            &auth.revocations,
            &hdrs.nonce,
            status.as_u16(),
            chrono::Utc::now().timestamp(),
        )
        .map_err(|e| SshRpcCallError::RemoteRejected {
            code: "SERVER_IDENTITY_MISMATCH".to_string(),
            message: format!("SSH 隧道对端节点身份验签失败：{e}"),
        })?;

        let overall_deadline =
            Instant::now() + Duration::from_millis(u64::from(deadline_ms.clamp(5_000, 600_000)));
        let mut line_buf: Vec<u8> = Vec::with_capacity(4096);

        loop {
            let remaining = overall_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(SshRpcCallError::RemoteRejected {
                    code: "TIMEOUT".to_string(),
                    message: format!("streaming RPC '{method}' exceeded deadline {deadline_ms}ms"),
                });
            }
            let read_cap = remaining.min(STREAM_CHUNK_IDLE_TIMEOUT);
            let next = tokio::time::timeout(read_cap, resp.chunk()).await;
            let chunk_opt = match next {
                Ok(Ok(c)) => c,
                Ok(Err(e)) => {
                    self.wake_node(node_id).await;
                    return Err(SshRpcCallError::RemoteRejected {
                        code: "STREAM_INTERRUPTED".to_string(),
                        message: format!("SSH 流式连接中断：{e}"),
                    });
                }
                Err(_) => {
                    self.wake_node(node_id).await;
                    return Err(SshRpcCallError::RemoteRejected {
                        code: "STREAM_IDLE_TIMEOUT".to_string(),
                        message: "SSH 流式连接空闲超时（未收到服务端心跳）".to_string(),
                    });
                }
            };

            let Some(chunk) = chunk_opt else {
                break;
            };
            if line_buf.len().saturating_add(chunk.len()) > MAX_NDJSON_LINE_BYTES {
                return Err(SshRpcCallError::RemoteRejected {
                    code: "FRAME_TOO_LARGE".to_string(),
                    message: "NDJSON stream line exceeded 16 MiB limit".to_string(),
                });
            }
            line_buf.extend_from_slice(&chunk);

            while let Some(nl_pos) = line_buf.iter().position(|&b| b == b'\n') {
                let raw_line: Vec<u8> = line_buf.drain(..=nl_pos).collect();
                let trimmed = String::from_utf8_lossy(&raw_line);
                let trimmed = trimmed.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(frame) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                match frame.get("type").and_then(Value::as_str) {
                    Some("keepalive") => {}
                    Some("stream_chunk") => {
                        let ch = match frame.get("channel").and_then(Value::as_str) {
                            Some("stdout") => ExecOutputChannel::Stdout,
                            Some("stderr") => ExecOutputChannel::Stderr,
                            Some("pty_raw") => ExecOutputChannel::PtyRaw,
                            _ => ExecOutputChannel::AcpDelta,
                        };
                        if let Some(b64) = frame.get("dataB64").and_then(Value::as_str) {
                            if let Ok(bytes) =
                                base64::engine::general_purpose::STANDARD.decode(b64)
                            {
                                on_chunk(ch, bytes);
                            }
                        }
                    }
                    Some("response") => {
                        if frame.get("ok").and_then(Value::as_bool) == Some(true) {
                            return Ok(frame.get("result").cloned().unwrap_or(Value::Null));
                        }
                        let code = frame
                            .pointer("/error/code")
                            .and_then(Value::as_str)
                            .unwrap_or("RPC_ERROR")
                            .to_string();
                        let message = frame
                            .pointer("/error/message")
                            .and_then(Value::as_str)
                            .unwrap_or("streaming RPC failed")
                            .to_string();
                        return Err(SshRpcCallError::RemoteRejected { code, message });
                    }
                    _ => {}
                }
            }
        }

        Err(SshRpcCallError::RemoteRejected {
            code: "STREAM_TRUNCATED".to_string(),
            message: "SSH 流式响应提前结束（未收到终态 response 帧）".to_string(),
        })
    }

    /// Opens an authenticated HTTP/1.1 `POST /v1/mesh/tunnel` (`Upgrade: keel-tunnel/1`) duplex
    /// loopback TCP stream through `node_id`'s SSH tunnel, verifying `X-Keel-Server-Sig` on `101`.
    pub async fn open_tcp_tunnel(
        &self,
        node_id: &str,
        peer_id: &MeshNodeId,
        auth: &SshAuthContext,
        remote_host: &str,
        remote_port: u16,
        wait_connect: Duration,
    ) -> std::result::Result<PrefixedTcpStream, SshRpcCallError> {
        let clean_remote_host = remote_host.trim();
        if clean_remote_host.is_empty()
            || remote_port == 0
            || clean_remote_host.len() > 253
            || clean_remote_host
                .bytes()
                .any(|b| b == 0 || b.is_ascii_control() || b.is_ascii_whitespace())
        {
            return Err(SshRpcCallError::RemoteRejected {
                code: "INVALID_TUNNEL_TARGET".to_string(),
                message: "非法的隧道目标主机或端口".to_string(),
            });
        }
        let local_port = self.resolve_ready_local_port(node_id, wait_connect).await?;
        let target_addr: SocketAddr = format!("127.0.0.1:{local_port}").parse().unwrap();
        let mut stream = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(target_addr))
            .await
            .map_err(|_| SshRpcCallError::TransportUnavailable {
                diag_code: DIAG_SSH_NETWORK_UNREACHABLE.to_string(),
                message: "连接本地 SSH 转发端口超时".to_string(),
            })?
            .map_err(|e| SshRpcCallError::TransportUnavailable {
                diag_code: DIAG_SSH_NETWORK_UNREACHABLE.to_string(),
                message: format!("连接本地 SSH 转发端口失败：{e}"),
            })?;
        let _ = stream.set_nodelay(true);

        let signing_body = tunnel_signing_body(clean_remote_host, remote_port);
        let ts_ms = chrono::Utc::now().timestamp_millis();
        let hdrs = sign_http_request(
            &self.device_keys,
            &auth.self_bundle,
            peer_id,
            "POST",
            "/v1/mesh/tunnel",
            &signing_body,
            ts_ms,
        )
        .map_err(|e| SshRpcCallError::RemoteRejected {
            code: "SIGN_ERROR".to_string(),
            message: e.to_string(),
        })?;

        let raw_req = format!(
            "POST /v1/mesh/tunnel HTTP/1.1\r\n\
             Host: 127.0.0.1:{local_port}\r\n\
             Connection: Upgrade\r\n\
             Upgrade: {TUNNEL_UPGRADE_PROTOCOL}\r\n\
             {HEADER_MESH_CERT}: {}\r\n\
             {HEADER_MESH_TARGET}: {}\r\n\
             {HEADER_MESH_TS}: {}\r\n\
             {HEADER_MESH_NONCE}: {}\r\n\
             {HEADER_MESH_SIG}: {}\r\n\
             {HEADER_TUNNEL_HOST}: {}\r\n\
             {HEADER_TUNNEL_PORT}: {remote_port}\r\n\
             Content-Length: 0\r\n\r\n",
            hdrs.cert_b64,
            hdrs.target_hex,
            hdrs.ts_ms,
            hdrs.nonce_hex,
            hdrs.sig_b64,
            clean_remote_host
        );

        stream
            .write_all(raw_req.as_bytes())
            .await
            .map_err(|e| SshRpcCallError::TransportUnavailable {
                diag_code: DIAG_SSH_NETWORK_UNREACHABLE.to_string(),
                message: format!("发送 SSH 隧道 Upgrade 请求失败：{e}"),
            })?;
        stream.flush().await.map_err(|e| {
            SshRpcCallError::TransportUnavailable {
                diag_code: DIAG_SSH_NETWORK_UNREACHABLE.to_string(),
                message: format!("刷新 SSH 隧道 Upgrade 请求失败：{e}"),
            }
        })?;

        let mut resp_buf = Vec::with_capacity(1024);
        let mut tmp = [0u8; 2048];
        let header_end = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let n = stream.read(&mut tmp).await.map_err(|e| {
                    SshRpcCallError::TransportUnavailable {
                        diag_code: DIAG_SSH_NETWORK_UNREACHABLE.to_string(),
                        message: format!("读取 SSH 隧道 Upgrade 响应失败：{e}"),
                    }
                })?;
                if n == 0 {
                    return Err(SshRpcCallError::TransportUnavailable {
                        diag_code: DIAG_SSH_NETWORK_UNREACHABLE.to_string(),
                        message: "SSH 隧道 Upgrade 响应提前断开".to_string(),
                    });
                }
                if resp_buf.len().saturating_add(n) > MAX_UPGRADE_HEADER_BYTES {
                    return Err(SshRpcCallError::RemoteRejected {
                        code: "HEADER_TOO_LARGE".to_string(),
                        message: "HTTP upgrade response headers exceeded 16 KiB".to_string(),
                    });
                }
                resp_buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = resp_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    return Ok(pos + 4);
                }
            }
        })
        .await
        .map_err(|_| SshRpcCallError::TransportUnavailable {
            diag_code: DIAG_SSH_NETWORK_UNREACHABLE.to_string(),
            message: "等待 SSH 隧道 Upgrade 握手超时".to_string(),
        })??;

        let header_text = String::from_utf8_lossy(&resp_buf[..header_end]);
        let leftover = resp_buf[header_end..].to_vec();
        let mut lines = header_text.lines();
        let status_line = lines.next().unwrap_or_default();
        let status_code: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);

        if status_code == 404 {
            return Err(SshRpcCallError::TransportUnavailable {
                diag_code: DIAG_SERVER_UPGRADE_REQUIRED.to_string(),
                message: "远端 keel-server 尚未支持 /v1/mesh/tunnel（请升级远端服务端）".to_string(),
            });
        }

        if status_code != 101 {
            let body_str = String::from_utf8_lossy(&leftover);
            let parsed: Value = serde_json::from_str(body_str.trim()).unwrap_or(Value::Null);
            let code = parsed
                .pointer("/error/code")
                .and_then(Value::as_str)
                .unwrap_or(if status_code == 403 {
                    "PORT_NOT_ALLOWED"
                } else {
                    "TUNNEL_REJECTED"
                })
                .to_string();
            let message = parsed
                .pointer("/error/message")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("tunnel upgrade failed with HTTP {status_code}"));
            return Err(SshRpcCallError::RemoteRejected { code, message });
        }

        let mut srv_cert = None;
        let mut srv_sig = None;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case(HEADER_SERVER_CERT) {
                    srv_cert = Some(v.trim());
                } else if k.trim().eq_ignore_ascii_case(HEADER_SERVER_SIG) {
                    srv_sig = Some(v.trim());
                }
            }
        }
        let (Some(cert_b64), Some(sig_b64)) = (srv_cert, srv_sig) else {
            return Err(SshRpcCallError::RemoteRejected {
                code: "SERVER_IDENTITY_MISMATCH".to_string(),
                message: "101 Upgrade 响应缺少 X-Keel-Server-* 签名头".to_string(),
            });
        };
        verify_http_response(
            cert_b64,
            sig_b64,
            &auth.mesh_id,
            peer_id,
            &auth.revocations,
            &hdrs.nonce,
            101,
            chrono::Utc::now().timestamp(),
        )
        .map_err(|e| SshRpcCallError::RemoteRejected {
            code: "SERVER_IDENTITY_MISMATCH".to_string(),
            message: format!("101 Upgrade 对端身份验签失败：{e}"),
        })?;

        Ok(PrefixedTcpStream::new(leftover, stream))
    }

    fn spawn_node_supervisor(
        &self,
        cfg: MeshNodeTransportConfig,
        status: Arc<StdMutex<SshTunnelRuntimeSnapshot>>,
        wake: Arc<Notify>,
        start_rx: oneshot::Receiver<()>,
        mut shutdown_rx: oneshot::Receiver<()>,
    ) -> JoinHandle<()> {
        let http = self.http.clone();
        let device_keys = self.device_keys.clone();
        let data_dir = self.data_dir.clone();
        let live_pids = self.live_pids.clone();
        let auth_lookup = self.auth_lookup.clone();
        let on_status_change = self.on_status_change.clone();

        tokio::spawn(async move {
            // Wait until the caller finishes inserting `ManagedNodeTunnel` into `self.tunnels`
            // and emitting the initial `Connecting` status event.
            tokio::select! {
                _ = &mut shutdown_rx => return,
                res = start_rx => {
                    if res.is_err() {
                        return;
                    }
                }
            }
            let node_id = cfg.node_id.clone();
            let Ok(peer_id) = MeshNodeId::from_hex(&node_id) else {
                update_status(&status, &on_status_change, |s| {
                    s.state = SshTunnelState::StoppedError;
                    s.diag_code = Some(DIAG_SSH_CONFIG_INVALID.to_string());
                    s.warning = Some("无效的节点 ID，无法建立 SSH 隧道".to_string());
                });
                return;
            };

            let backoff_secs: [u64; 5] = [1, 2, 5, 15, 30];
            let mut backoff_idx: usize = 0;

            'outer: loop {
                if shutdown_rx.try_recv().is_ok() {
                    break;
                }
                update_status(&status, &on_status_change, |s| {
                    if s.state == SshTunnelState::StoppedError {
                        s.state = SshTunnelState::Connecting;
                        s.diag_code = None;
                        s.warning = None;
                        s.rtt_ms = None;
                    }
                });

                // Allocate ephemeral local port (retry up to 2 times if port collision occurs).
                let mut spawned_child: Option<(Child, u16, Arc<StdMutex<VecDeque<u8>>>)> = None;
                let mut spawn_err_diag: Option<(&'static str, String, bool)> = None;

                for _attempt in 0..3 {
                    let local_port = match allocate_ephemeral_loopback_port().await {
                        Ok(p) => p,
                        Err(e) => {
                            spawn_err_diag = Some((
                                DIAG_SSH_NETWORK_UNREACHABLE,
                                format!("分配本地回环临时端口失败：{e}"),
                                false,
                            ));
                            break;
                        }
                    };
                    let mut cmd = match build_ssh_tunnel_command(&cfg, local_port) {
                        Ok(c) => c,
                        Err(e) => {
                            spawn_err_diag =
                                Some((DIAG_SSH_CONFIG_INVALID, e.to_string(), true));
                            break;
                        }
                    };
                    match cmd.spawn() {
                        Ok(mut child) => {
                            let ring = Arc::new(StdMutex::new(VecDeque::<u8>::with_capacity(
                                MAX_STDERR_RING_BYTES,
                            )));
                            if let Some(stderr) = child.stderr.take() {
                                spawn_stderr_ring_reader(stderr, ring.clone());
                            }
                            if let Some(pid) = child.id() {
                                record_live_pid(
                                    &live_pids,
                                    &data_dir,
                                    PersistedSshTunnelRecord {
                                        pid,
                                        node_id: node_id.clone(),
                                        local_port,
                                        remote_api_port: cfg.remote_api_port,
                                        started_at: chrono::Utc::now().to_rfc3339(),
                                    },
                                );
                            }
                            spawned_child = Some((child, local_port, ring));
                            break;
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {
                            spawn_err_diag = Some((
                                DIAG_SSH_BINARY_NOT_FOUND,
                                "未找到系统 OpenSSH 客户端 (ssh)，请安装 OpenSSH 后重试"
                                    .to_string(),
                                true,
                            ));
                            break;
                        }
                        Err(e) => {
                            spawn_err_diag = Some((
                                DIAG_SSH_NETWORK_UNREACHABLE,
                                format!("启动 ssh 子进程失败：{e}"),
                                false,
                            ));
                            break;
                        }
                    }
                }

                let Some((mut child, local_port, stderr_ring)) = spawned_child else {
                    let (code, msg, det) = spawn_err_diag.unwrap_or((
                        DIAG_SSH_NETWORK_UNREACHABLE,
                        "SSH 隧道启动失败".to_string(),
                        false,
                    ));
                    update_status(&status, &on_status_change, |s| {
                        s.state = if det {
                            SshTunnelState::StoppedError
                        } else {
                            SshTunnelState::Reconnecting
                        };
                        s.local_port = None;
                        s.rtt_ms = None;
                        s.diag_code = Some(code.to_string());
                        s.warning = Some(msg);
                    });
                    if wait_backoff_or_wake(
                        det,
                        &status,
                        &mut backoff_idx,
                        &backoff_secs,
                        &wake,
                        &mut shutdown_rx,
                    )
                    .await
                    {
                        break 'outer;
                    }
                    continue;
                };

                // Handshake phase: poll `/healthz` + signed `ping` (`100ms -> 250ms -> 500ms`, <= 12s).
                // Start the 12s handshake budget only once `auth_lookup` becomes available so slow
                // startup MeshNode initialization cannot kill a healthy SSH tunnel prematurely.
                let mut handshake_deadline: Option<Instant> = None;
                let poll_steps = [100u64, 250, 500];
                let mut poll_step_idx = 0usize;
                let mut became_ready = false;
                let mut stop_retrying = false;
                let mut last_probe_snap: Option<SshTunnelRuntimeSnapshot> = None;

                loop {
                    if shutdown_rx.try_recv().is_ok() {
                        terminate_child_and_untrack(&mut child, &node_id, &live_pids, &data_dir)
                            .await;
                        break 'outer;
                    }

                    if let Ok(Some(_exit_status)) = child.try_wait() {
                        // Allow brief flush for stderr reader
                        tokio::time::sleep(Duration::from_millis(40)).await;
                        let tail = read_stderr_ring(&stderr_ring);
                        let (code, msg, det) = classify_ssh_stderr(&tail);
                        untrack_live_pid(&node_id, &live_pids, &data_dir);
                        update_status(&status, &on_status_change, |s| {
                            s.state = if det {
                                SshTunnelState::StoppedError
                            } else {
                                SshTunnelState::Reconnecting
                            };
                            s.local_port = None;
                            s.rtt_ms = None;
                            s.diag_code = Some(code.to_string());
                            s.warning = Some(msg);
                        });
                        stop_retrying = det;
                        break;
                    }

                    let auth_opt = auth_lookup
                        .lock()
                        .ok()
                        .and_then(|g| g.as_ref().and_then(|f| f()));
                    if let Some(auth) = auth_opt {
                        let _ = handshake_deadline
                            .get_or_insert_with(|| Instant::now() + INITIAL_HANDSHAKE_BUDGET);
                        let snap = probe_forwarded_port(
                            &http,
                            &device_keys,
                            &auth,
                            &node_id,
                            &peer_id,
                            local_port,
                        )
                        .await;
                        if snap.state == SshTunnelState::Ready {
                            update_status(&status, &on_status_change, |s| *s = snap);
                            became_ready = true;
                            backoff_idx = 0;
                            break;
                        }
                        if snap.state == SshTunnelState::StoppedError
                            || snap.diag_code.as_deref() == Some(DIAG_SERVER_UPGRADE_REQUIRED)
                        {
                            update_status(&status, &on_status_change, |s| *s = snap);
                            stop_retrying = true;
                            break;
                        }
                        last_probe_snap = Some(snap);
                    }

                    if handshake_deadline.is_some_and(|dl| Instant::now() >= dl) {
                        let tail = read_stderr_ring(&stderr_ring);
                        let (code, msg, det) = if !tail.trim().is_empty() {
                            let (c, m, d) = classify_ssh_stderr(&tail);
                            (c.to_string(), m, d)
                        } else if let Some(prev) = last_probe_snap.take() {
                            (
                                prev.diag_code
                                    .unwrap_or_else(|| DIAG_SSH_NETWORK_UNREACHABLE.to_string()),
                                prev.warning.unwrap_or_else(|| {
                                    "SSH 隧道握手超时（12s），请检查网络、端口或远端 keel-server 状态"
                                        .to_string()
                                }),
                                prev.state == SshTunnelState::StoppedError,
                            )
                        } else {
                            (
                                DIAG_SSH_NETWORK_UNREACHABLE.to_string(),
                                "SSH 隧道握手超时（12s），请检查网络、端口或远端 keel-server 状态"
                                    .to_string(),
                                false,
                            )
                        };
                        update_status(&status, &on_status_change, |s| {
                            s.state = if det {
                                SshTunnelState::StoppedError
                            } else {
                                SshTunnelState::Reconnecting
                            };
                            s.local_port = None;
                            s.rtt_ms = None;
                            s.diag_code = Some(code);
                            s.warning = Some(msg);
                        });
                        stop_retrying = det;
                        break;
                    }

                    let delay = Duration::from_millis(poll_steps[poll_step_idx]);
                    poll_step_idx = (poll_step_idx + 1).min(poll_steps.len() - 1);
                    tokio::select! {
                        _ = &mut shutdown_rx => {
                            terminate_child_and_untrack(&mut child, &node_id, &live_pids, &data_dir).await;
                            break 'outer;
                        }
                        _ = wake.notified() => {
                            poll_step_idx = 0;
                        }
                        _ = tokio::time::sleep(delay) => {}
                    }
                }

                if !became_ready {
                    terminate_child_and_untrack(&mut child, &node_id, &live_pids, &data_dir).await;
                    if wait_backoff_or_wake(
                        stop_retrying,
                        &status,
                        &mut backoff_idx,
                        &backoff_secs,
                        &wake,
                        &mut shutdown_rx,
                    )
                    .await
                    {
                        break 'outer;
                    }
                    continue;
                }

                // Drain any pending wake permit left over from startup auth readiness so we do
                // not immediately fire a redundant probe right after entering Ready.
                tokio::select! {
                    biased;
                    _ = wake.notified() => {}
                    _ = std::future::ready(()) => {}
                }

                // Ready phase: periodic 15s signed `ping` probes (2 consecutive failures -> reconnect).
                let mut consecutive_failures: u8 = 0;
                loop {
                    tokio::select! {
                        _ = &mut shutdown_rx => {
                            terminate_child_and_untrack(&mut child, &node_id, &live_pids, &data_dir).await;
                            break 'outer;
                        }
                        _ = wake.notified() => {}
                        _ = tokio::time::sleep(HEALTH_PROBE_INTERVAL) => {}
                    }

                    // If `probe_node` or `mark_node_degraded` already recorded a deterministic
                    // `StoppedError` while we were in Ready, immediately tear down and pause
                    // without issuing another probe or retrying blindly.
                    if status
                        .lock()
                        .ok()
                        .is_some_and(|s| s.state == SshTunnelState::StoppedError)
                    {
                        stop_retrying = true;
                        break;
                    }

                    if let Ok(Some(_)) = child.try_wait() {
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        let tail = read_stderr_ring(&stderr_ring);
                        let (code, msg, det) = classify_ssh_stderr(&tail);
                        untrack_live_pid(&node_id, &live_pids, &data_dir);
                        update_status(&status, &on_status_change, |s| {
                            s.state = if det {
                                SshTunnelState::StoppedError
                            } else {
                                SshTunnelState::Reconnecting
                            };
                            s.local_port = None;
                            s.rtt_ms = None;
                            s.diag_code = Some(code.to_string());
                            s.warning = Some(msg);
                        });
                        stop_retrying = det;
                        break;
                    }

                    let auth_opt = auth_lookup
                        .lock()
                        .ok()
                        .and_then(|g| g.as_ref().and_then(|f| f()));
                    if let Some(auth) = auth_opt {
                        let snap = probe_forwarded_port(
                            &http,
                            &device_keys,
                            &auth,
                            &node_id,
                            &peer_id,
                            local_port,
                        )
                        .await;
                        if snap.state == SshTunnelState::Ready {
                            let mut stopped_externally = false;
                            let mut notify_snap: Option<SshTunnelRuntimeSnapshot> = None;
                            if let Ok(mut guard) = status.lock() {
                                if guard.state == SshTunnelState::StoppedError {
                                    stopped_externally = true;
                                } else {
                                    let prev = guard.clone();
                                    *guard = snap;
                                    guard.last_checked_at_ms =
                                        chrono::Utc::now().timestamp_millis();
                                    if should_notify_status_change(&prev, &guard) {
                                        notify_snap = Some(guard.clone());
                                    }
                                }
                            }
                            if let Some(s) = notify_snap {
                                emit_status_change(&on_status_change, &s);
                            }
                            if stopped_externally {
                                stop_retrying = true;
                                break;
                            }
                            consecutive_failures = 0;
                        } else if snap.state == SshTunnelState::StoppedError
                            || snap.diag_code.as_deref() == Some(DIAG_SERVER_UPGRADE_REQUIRED)
                        {
                            update_status(&status, &on_status_change, |s| *s = snap);
                            stop_retrying = true;
                            break;
                        } else {
                            let mut stopped_externally = false;
                            let mut should_reconnect = false;
                            let mut notify_snap: Option<SshTunnelRuntimeSnapshot> = None;
                            if let Ok(mut guard) = status.lock() {
                                if guard.state == SshTunnelState::StoppedError {
                                    stopped_externally = true;
                                } else {
                                    let already_degraded = guard.state != SshTunnelState::Ready;
                                    consecutive_failures = consecutive_failures.saturating_add(1);
                                    if consecutive_failures >= 2 || already_degraded {
                                        let prev = guard.clone();
                                        guard.state = SshTunnelState::Reconnecting;
                                        guard.local_port = None;
                                        guard.rtt_ms = None;
                                        guard.diag_code = snap.diag_code;
                                        guard.warning = snap.warning;
                                        guard.last_checked_at_ms =
                                            chrono::Utc::now().timestamp_millis();
                                        if should_notify_status_change(&prev, &guard) {
                                            notify_snap = Some(guard.clone());
                                        }
                                        should_reconnect = true;
                                    }
                                }
                            }
                            if let Some(s) = notify_snap {
                                emit_status_change(&on_status_change, &s);
                            }
                            if stopped_externally {
                                stop_retrying = true;
                                break;
                            }
                            if should_reconnect {
                                stop_retrying = false;
                                break;
                            }
                        }
                    }
                }

                terminate_child_and_untrack(&mut child, &node_id, &live_pids, &data_dir).await;
                if wait_backoff_or_wake(
                    stop_retrying,
                    &status,
                    &mut backoff_idx,
                    &backoff_secs,
                    &wake,
                    &mut shutdown_rx,
                )
                .await
                {
                    break 'outer;
                }
            }
        })
    }
}

impl Drop for SshTransportClient {
    fn drop(&mut self) {
        self.shutdown_all_sync();
    }
}

/* ── Pure-SSH Zero-UDP First-Time Enrollment Exchange (Owner Decision #3) ── */

#[derive(Debug, Clone)]
pub struct PureSshEnrollOutcome {
    pub cert_bundle: CertBundle,
    pub report: SshEnrollCompleteReport,
}

/// Transport-agnostic desktop side of pure-SSH zero-UDP first-time enrollment:
/// 1. Sends `SshEnrollChallenge` JSON line over encrypted SSH stdin (ticket never in argv)
/// 2. Reads `SshEnrollClientEnvelope` (NodeId + Ed25519 CSR) from server stdout
/// 3. Validates CSR & consumes one-time token on Admin `MeshNode::accept_enroll_request`
/// 4. Writes `EnrollResponse` (signed SuperNode `CertBundle` + revocations + key rotations) to stdin
/// 5. Reads final `SshEnrollCompleteReport` confirming atomic disk write on remote server.
pub async fn run_ssh_enroll_exchange<R, W>(
    mesh_node: &MeshNode,
    ticket_uri: &str,
    host_name: Option<String>,
    data_dir: Option<String>,
    reader: &mut R,
    writer: &mut W,
) -> Result<PureSshEnrollOutcome>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let challenge = SshEnrollChallenge {
        ticket_uri: ticket_uri.trim().to_string(),
        host_name: host_name.and_then(|s| {
            let t = s.trim().to_string();
            (!t.is_empty()).then_some(t)
        }),
        data_dir: data_dir.and_then(|s| {
            let t = s.trim().to_string();
            (!t.is_empty()).then_some(t)
        }),
    };
    let mut challenge_line = serde_json::to_string(&challenge)?;
    challenge_line.push('\n');
    writer.write_all(challenge_line.as_bytes()).await?;
    writer.flush().await?;

    let csr_line = tokio::time::timeout(
        Duration::from_secs(20),
        read_bounded_enroll_line(reader, MAX_ENROLL_LINE_BYTES),
    )
    .await
    .map_err(|_| anyhow!("等待远端 keel-server 返回 CSR 握手超时（20s）"))??;
    if csr_line.is_empty() {
        bail!("远端 keel-server 未返回入网 CSR（请确认远端已安装新版 keel-server）");
    }

    let envelope: SshEnrollClientEnvelope = serde_json::from_str(&csr_line)
        .with_context(|| "解析远端 keel-server 返回的 CSR 信封失败")?;
    let enrollee_id = MeshNodeId::from_hex(&envelope.node_id)
        .map_err(|e| anyhow!("远端节点 ID 格式无效：{e}"))?;

    let (enroll_resp, issued_bundle) = match mesh_node
        .accept_enroll_request(enrollee_id, envelope.request)
    {
        Ok(pair) => pair,
        Err(err) => {
            let reject = EnrollResponse {
                ok: false,
                cert_bundle: None,
                revocations: Vec::new(),
                key_rotations: Vec::new(),
                peer_hints: Vec::new(),
                error: Some(err.to_string()),
            };
            if let Ok(mut reject_line) = serde_json::to_string(&reject) {
                reject_line.push('\n');
                let _ = writer.write_all(reject_line.as_bytes()).await;
                let _ = writer.flush().await;
            }
            bail!("管理员节点拒绝了远端入网请求：{err}");
        }
    };

    let mut resp_line = serde_json::to_string(&enroll_resp)?;
    resp_line.push('\n');
    writer.write_all(resp_line.as_bytes()).await?;
    writer.flush().await?;

    let report_line = tokio::time::timeout(
        Duration::from_secs(20),
        read_bounded_enroll_line(reader, MAX_ENROLL_LINE_BYTES),
    )
    .await
    .map_err(|_| anyhow!("等待远端 keel-server 落盘证书确认超时（20s）"))??;
    if report_line.is_empty() {
        bail!("远端 keel-server 未返回证书落盘确认");
    }
    let report: SshEnrollCompleteReport = serde_json::from_str(&report_line)
        .with_context(|| "解析远端入网完成回执失败")?;
    if !report.ok {
        bail!(
            "远端 keel-server 落盘证书失败：{}",
            report
                .error
                .unwrap_or_else(|| "unknown server enroll error".to_string())
        );
    }

    Ok(PureSshEnrollOutcome {
        cert_bundle: issued_bundle,
        report,
    })
}

/// Spawns hardened `ssh -T ... -- <ssh_target> <STATIC_REMOTE_SSH_ENROLL_CMD>` and executes
/// [`run_ssh_enroll_exchange`] over encrypted stdin/stdout pipes with ZERO UDP / ZERO Relay!
#[allow(clippy::too_many_arguments)]
pub async fn enroll_server_over_ssh(
    mesh_node: &MeshNode,
    ssh_target: &str,
    ssh_port: Option<u16>,
    ssh_identity_file: Option<&str>,
    host_key_policy: SshHostKeyPolicy,
    ticket_uri: &str,
    host_name: Option<String>,
    data_dir: Option<String>,
) -> Result<PureSshEnrollOutcome> {
    let args = build_ssh_enroll_args(ssh_target, ssh_port, ssh_identity_file, host_key_policy)?;
    let mut cmd = Command::new("ssh");
    cmd.args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            anyhow!("{DIAG_SSH_BINARY_NOT_FOUND}: 未找到系统 OpenSSH 客户端 (ssh)")
        } else {
            anyhow!("{DIAG_SSH_NETWORK_UNREACHABLE}: 启动 ssh 入网进程失败：{e}")
        }
    })?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("无法打开 ssh stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("无法打开 ssh stdout"))?;
    let stderr_ring = Arc::new(StdMutex::new(VecDeque::<u8>::with_capacity(
        MAX_STDERR_RING_BYTES,
    )));
    if let Some(stderr) = child.stderr.take() {
        spawn_stderr_ring_reader(stderr, stderr_ring.clone());
    }

    let mut reader = BufReader::new(stdout);
    let outcome_res = run_ssh_enroll_exchange(
        mesh_node,
        ticket_uri,
        host_name,
        data_dir,
        &mut reader,
        &mut stdin,
    )
    .await;
    drop(stdin);

    let exit = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    match outcome_res {
        Ok(outcome) => {
            if let Ok(Ok(st)) = exit {
                if !st.success() {
                    tracing::debug!(code = ?st.code(), "ssh enroll child exited non-zero after report");
                }
            }
            Ok(outcome)
        }
        Err(err) => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_millis(300), child.wait()).await;
            let tail = read_stderr_ring(&stderr_ring);
            if !tail.trim().is_empty() {
                let (diag_code, diag_msg, _) = classify_ssh_stderr(&tail);
                bail!("[{diag_code}] {diag_msg}（原始错误：{err}）");
            }
            Err(err)
        }
    }
}

/* ── Internal Helpers ── */

const MAX_ENROLL_LINE_BYTES: usize = 512 * 1024;

async fn read_bounded_enroll_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<String> {
    let mut buf = Vec::with_capacity(256);
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if buf.len().saturating_add(pos) > max_bytes {
                bail!("远端 SSH 入网响应单行超过 {max_bytes} 字节上限");
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            break;
        }
        if buf.len().saturating_add(available.len()) > max_bytes {
            bail!("远端 SSH 入网响应单行超过 {max_bytes} 字节上限");
        }
        buf.extend_from_slice(available);
        let len = available.len();
        reader.consume(len);
    }
    String::from_utf8(buf)
        .map(|s| s.trim().to_string())
        .map_err(|e| anyhow!("远端 SSH 入网输出含非法 UTF-8：{e}"))
}

async fn allocate_ephemeral_loopback_port() -> io::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    Ok(listener.local_addr()?.port())
}

fn spawn_stderr_ring_reader(
    mut stderr: tokio::process::ChildStderr,
    ring: Arc<StdMutex<VecDeque<u8>>>,
) {
    tokio::spawn(async move {
        let mut buf = [0u8; 512];
        loop {
            match stderr.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Ok(mut guard) = ring.lock() {
                        for &b in &buf[..n] {
                            if guard.len() >= MAX_STDERR_RING_BYTES {
                                guard.pop_front();
                            }
                            guard.push_back(b);
                        }
                    }
                }
            }
        }
    });
}

fn read_stderr_ring(ring: &Arc<StdMutex<VecDeque<u8>>>) -> String {
    let Ok(guard) = ring.lock() else {
        return String::new();
    };
    let bytes: Vec<u8> = guard.iter().copied().collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn record_live_pid(
    live_pids: &Arc<StdMutex<HashMap<String, PersistedSshTunnelRecord>>>,
    data_dir: &Path,
    rec: PersistedSshTunnelRecord,
) {
    if let Ok(mut map) = live_pids.lock() {
        map.insert(rec.node_id.clone(), rec);
        let all: Vec<PersistedSshTunnelRecord> = map.values().cloned().collect();
        let _ = save_persisted_tunnel_records(data_dir, &all);
    }
}

fn untrack_live_pid(
    node_id: &str,
    live_pids: &Arc<StdMutex<HashMap<String, PersistedSshTunnelRecord>>>,
    data_dir: &Path,
) {
    if let Ok(mut map) = live_pids.lock() {
        map.remove(node_id);
        let all: Vec<PersistedSshTunnelRecord> = map.values().cloned().collect();
        let _ = save_persisted_tunnel_records(data_dir, &all);
    }
}

async fn terminate_child_and_untrack(
    child: &mut Child,
    node_id: &str,
    live_pids: &Arc<StdMutex<HashMap<String, PersistedSshTunnelRecord>>>,
    data_dir: &Path,
) {
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_millis(300), child.wait()).await;
    untrack_live_pid(node_id, live_pids, data_dir);
}

fn should_notify_status_change(
    prev: &SshTunnelRuntimeSnapshot,
    next: &SshTunnelRuntimeSnapshot,
) -> bool {
    if prev.state != next.state || prev.diag_code != next.diag_code {
        return true;
    }
    if next.state == SshTunnelState::Ready {
        match (prev.rtt_ms, next.rtt_ms) {
            (None, Some(_)) | (Some(_), None) => return true,
            (Some(a), Some(b)) if a.abs_diff(b) >= 50 => return true,
            _ => {}
        }
    }
    false
}

fn emit_status_change(
    cb_slot: &Arc<StdMutex<Option<TransportStatusCallback>>>,
    snap: &SshTunnelRuntimeSnapshot,
) {
    let cb = cb_slot.lock().ok().and_then(|g| g.clone());
    if let Some(cb) = cb {
        cb(snap);
    }
}

fn update_status<F>(
    status: &Arc<StdMutex<SshTunnelRuntimeSnapshot>>,
    on_status_change: &Arc<StdMutex<Option<TransportStatusCallback>>>,
    f: F,
) where
    F: FnOnce(&mut SshTunnelRuntimeSnapshot),
{
    let notify_snap = if let Ok(mut guard) = status.lock() {
        let prev = guard.clone();
        f(&mut guard);
        guard.last_checked_at_ms = chrono::Utc::now().timestamp_millis();
        if should_notify_status_change(&prev, &guard) {
            Some(guard.clone())
        } else {
            None
        }
    } else {
        None
    };
    if let Some(snap) = notify_snap {
        emit_status_change(on_status_change, &snap);
    }
}

/// Returns `true` if shutdown was signalled while waiting.
async fn wait_backoff_or_wake(
    deterministic_stop: bool,
    status: &Arc<StdMutex<SshTunnelRuntimeSnapshot>>,
    backoff_idx: &mut usize,
    backoff_secs: &[u64; 5],
    wake: &Arc<Notify>,
    shutdown_rx: &mut oneshot::Receiver<()>,
) -> bool {
    if deterministic_stop {
        // Pause blind retries until an explicit user retry (`apply_node_config` or `probe_node`)
        // transitions `status.state` out of `StoppedError` before waking. Stale `wake` permits
        // from startup `wake_all_nodes()` or concurrent degradation events are safely ignored.
        loop {
            let still_stopped = status
                .lock()
                .ok()
                .is_some_and(|s| s.state == SshTunnelState::StoppedError);
            if !still_stopped {
                *backoff_idx = 0;
                return false;
            }
            tokio::select! {
                _ = &mut *shutdown_rx => return true,
                _ = wake.notified() => {}
            }
        }
    } else {
        let base_ms = backoff_secs[*backoff_idx] * 1000;
        *backoff_idx = (*backoff_idx + 1).min(backoff_secs.len() - 1);
        // Apply deterministic-free ±20% jitter using nanosecond clock bits.
        let jitter_range = (base_ms / 5).max(1);
        let nanos = chrono::Utc::now().timestamp_subsec_nanos() as u64;
        let offset = nanos % (jitter_range * 2);
        let delay_ms = base_ms.saturating_sub(jitter_range).saturating_add(offset);
        tokio::select! {
            _ = &mut *shutdown_rx => true,
            _ = wake.notified() => {
                *backoff_idx = 0;
                false
            }
            _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => false,
        }
    }
}

/// Executes `/healthz` followed by signed `POST /v1/mesh/rpc` (`method: "ping"`) against a local
/// forwarded port, measuring real end-to-end RTT and verifying server Ed25519 identity.
async fn probe_forwarded_port(
    http: &reqwest::Client,
    device_keys: &DeviceKeypair,
    auth: &SshAuthContext,
    node_id: &str,
    peer_id: &MeshNodeId,
    local_port: u16,
) -> SshTunnelRuntimeSnapshot {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let health_url = format!("http://127.0.0.1:{local_port}/healthz");
    let health_resp = match http.get(&health_url).timeout(HEALTH_PING_TIMEOUT).send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            return SshTunnelRuntimeSnapshot {
                node_id: node_id.to_string(),
                state: SshTunnelState::Reconnecting,
                local_port: Some(local_port),
                rtt_ms: None,
                server_version: None,
                diag_code: Some(DIAG_REMOTE_FORWARD_REJECTED.to_string()),
                warning: Some(format!("远端 /healthz 返回异常状态码 {}", r.status())),
                last_checked_at_ms: now_ms,
            };
        }
        Err(e) => {
            return SshTunnelRuntimeSnapshot {
                node_id: node_id.to_string(),
                state: SshTunnelState::Reconnecting,
                local_port: Some(local_port),
                rtt_ms: None,
                server_version: None,
                diag_code: Some(DIAG_SSH_NETWORK_UNREACHABLE.to_string()),
                warning: Some(format!("SSH 转发端口探测未就绪：{e}")),
                last_checked_at_ms: now_ms,
            };
        }
    };

    let health_json: Value = health_resp.json().await.unwrap_or(Value::Null);
    let server_version = health_json
        .get("version")
        .and_then(Value::as_str)
        .map(str::to_string);

    let rpc_url = format!("http://127.0.0.1:{local_port}/v1/mesh/rpc");
    let body = br#"{"method":"ping","params":{},"expectStream":false,"deadlineMs":5000}"#;
    let Ok(hdrs) = sign_http_request(
        device_keys,
        &auth.self_bundle,
        peer_id,
        "POST",
        "/v1/mesh/rpc",
        body,
        chrono::Utc::now().timestamp_millis(),
    ) else {
        return SshTunnelRuntimeSnapshot {
            node_id: node_id.to_string(),
            state: SshTunnelState::StoppedError,
            local_port: Some(local_port),
            rtt_ms: None,
            server_version,
            diag_code: Some(DIAG_SSH_CONFIG_INVALID.to_string()),
            warning: Some("本机节点签名证书构建失败".to_string()),
            last_checked_at_ms: now_ms,
        };
    };

    let started = Instant::now();
    let ping_resp = match http
        .post(&rpc_url)
        .timeout(HEALTH_PING_TIMEOUT)
        .header(HEADER_MESH_CERT, &hdrs.cert_b64)
        .header(HEADER_MESH_TARGET, &hdrs.target_hex)
        .header(HEADER_MESH_TS, hdrs.ts_ms.to_string())
        .header(HEADER_MESH_NONCE, &hdrs.nonce_hex)
        .header(HEADER_MESH_SIG, &hdrs.sig_b64)
        .header("content-type", "application/json")
        .body(body.to_vec())
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return SshTunnelRuntimeSnapshot {
                node_id: node_id.to_string(),
                state: SshTunnelState::Reconnecting,
                local_port: Some(local_port),
                rtt_ms: None,
                server_version,
                diag_code: Some(DIAG_SSH_NETWORK_UNREACHABLE.to_string()),
                warning: Some(format!("SSH 隧道 ping 超时或中断：{e}")),
                last_checked_at_ms: now_ms,
            };
        }
    };
    let rtt_ms = started.elapsed().as_millis().min(u32::MAX as u128).max(1) as u32;

    if ping_resp.status() == reqwest::StatusCode::NOT_FOUND {
        return SshTunnelRuntimeSnapshot {
            node_id: node_id.to_string(),
            state: SshTunnelState::StoppedError,
            local_port: Some(local_port),
            rtt_ms: None,
            server_version,
            diag_code: Some(DIAG_SERVER_UPGRADE_REQUIRED.to_string()),
            warning: Some(
                "远端 keel-server 版本过旧（缺少 /v1/mesh/rpc），已自动保持 P2P 通道，请升级服务端"
                    .to_string(),
            ),
            last_checked_at_ms: now_ms,
        };
    }

    if !ping_resp.status().is_success() {
        let code = if ping_resp.status() == reqwest::StatusCode::FORBIDDEN
            || ping_resp.status() == reqwest::StatusCode::UNAUTHORIZED
        {
            DIAG_SSH_AUTH_FAILED
        } else {
            DIAG_SSH_NETWORK_UNREACHABLE
        };
        return SshTunnelRuntimeSnapshot {
            node_id: node_id.to_string(),
            state: SshTunnelState::Reconnecting,
            local_port: Some(local_port),
            rtt_ms: None,
            server_version,
            diag_code: Some(code.to_string()),
            warning: Some(format!(
                "远端 /v1/mesh/rpc 鉴权或响应失败 (HTTP {})",
                ping_resp.status()
            )),
            last_checked_at_ms: now_ms,
        };
    }

    let srv_cert = ping_resp
        .headers()
        .get(HEADER_SERVER_CERT)
        .and_then(|v| v.to_str().ok());
    let srv_sig = ping_resp
        .headers()
        .get(HEADER_SERVER_SIG)
        .and_then(|v| v.to_str().ok());
    let (Some(cert_b64), Some(sig_b64)) = (srv_cert, srv_sig) else {
        return SshTunnelRuntimeSnapshot {
            node_id: node_id.to_string(),
            state: SshTunnelState::StoppedError,
            local_port: Some(local_port),
            rtt_ms: None,
            server_version,
            diag_code: Some(DIAG_SERVER_UPGRADE_REQUIRED.to_string()),
            warning: Some("远端响应缺少反向 PKI 签名头".to_string()),
            last_checked_at_ms: now_ms,
        };
    };

    if let Err(e) = verify_http_response(
        cert_b64,
        sig_b64,
        &auth.mesh_id,
        peer_id,
        &auth.revocations,
        &hdrs.nonce,
        ping_resp.status().as_u16(),
        chrono::Utc::now().timestamp(),
    ) {
        return SshTunnelRuntimeSnapshot {
            node_id: node_id.to_string(),
            state: SshTunnelState::StoppedError,
            local_port: Some(local_port),
            rtt_ms: None,
            server_version,
            diag_code: Some(DIAG_HOST_KEY_VERIFICATION_FAILED.to_string()),
            warning: Some(format!("SSH 隧道连接的节点身份与目标不符：{e}")),
            last_checked_at_ms: now_ms,
        };
    }

    SshTunnelRuntimeSnapshot {
        node_id: node_id.to_string(),
        state: SshTunnelState::Ready,
        local_port: Some(local_port),
        rtt_ms: Some(rtt_ms),
        server_version,
        diag_code: None,
        warning: None,
        last_checked_at_ms: chrono::Utc::now().timestamp_millis(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn ac2_ssh_target_and_identity_injection_guard() {
        // Valid forms
        assert_eq!(validate_ssh_target("hk").unwrap(), "hk");
        assert_eq!(validate_ssh_target("hk-ecs_01").unwrap(), "hk-ecs_01");
        assert_eq!(
            validate_ssh_target("root@203.0.113.10").unwrap(),
            "root@203.0.113.10"
        );
        assert_eq!(
            validate_ssh_target("ubuntu@[2001:db8::1]").unwrap(),
            "ubuntu@[2001:db8::1]"
        );

        // Injection payloads MUST be rejected 100%
        for bad in [
            "-oProxyCommand=touch /tmp/pwn",
            "-F/etc/passwd",
            "ubuntu@1.2.3.4;id",
            "ubuntu@`whoami`",
            "ubuntu@1.2.3.4 $(id)",
            "ubuntu@1.2.3.4\nProxyCommand=id",
            "ubuntu@-host",
            "-user@1.2.3.4",
            "ubuntu@1.2.3.4 | cat /etc/passwd",
            "",
        ] {
            assert!(
                validate_ssh_target(bad).is_err(),
                "must reject malicious ssh_target: {bad:?}"
            );
        }

        // Identity file starting with `-` MUST be rejected
        assert!(expand_and_validate_identity_file("-oProxyCommand=id").is_err());
        assert!(expand_and_validate_identity_file("/nonexistent/keel_key_xyz").is_err());
    }

    #[test]
    fn ac2_ssh_tunnel_args_hardening_and_option_invariants() {
        let dir = TempDir::new().unwrap();
        let fake_key = dir.path().join("id_ed25519");
        std::fs::write(&fake_key, "mock-key").unwrap();

        let cfg = MeshNodeTransportConfig {
            node_id: "a".repeat(64),
            transport_mode: MeshTransportMode::Auto,
            ssh_target: Some("ubuntu@203.0.113.10".to_string()),
            ssh_port: Some(2222),
            ssh_identity_file: Some(fake_key.to_string_lossy().into_owned()),
            remote_api_port: 8790,
            host_key_policy: SshHostKeyPolicy::AcceptNew,
        };

        let args = build_ssh_tunnel_args(&cfg, 45678).unwrap();
        // `--` MUST sit immediately before `<ssh_target>`
        let sep_idx = args.iter().position(|a| a == "--").expect("must contain --");
        assert_eq!(args.get(sep_idx + 1).map(String::as_str), Some("ubuntu@203.0.113.10"));
        assert_eq!(sep_idx + 2, args.len());

        // Required hardened flags
        assert!(args.contains(&"BatchMode=yes".to_string()));
        assert!(args.contains(&"PasswordAuthentication=no".to_string()));
        assert!(args.contains(&"ControlMaster=no".to_string()));
        assert!(args.contains(&"ControlPath=none".to_string()));
        assert!(args.contains(&"ExitOnForwardFailure=yes".to_string()));
        assert!(args.contains(&"StrictHostKeyChecking=accept-new".to_string()));
        assert!(args.contains(&"127.0.0.1:45678:127.0.0.1:8790".to_string()));

        // Forbidden OpenSSH footguns MUST NEVER appear
        assert!(
            !args.iter().any(|a| a.contains("ClearAllForwardings")),
            "ClearAllForwardings=yes breaks -L forwards and must never be passed"
        );
        assert!(
            !args.iter().any(|a| a.contains("StrictHostKeyChecking=no")),
            "StrictHostKeyChecking=no must never be passed"
        );

        // Strict policy maps to `yes`
        let strict_cfg = MeshNodeTransportConfig {
            host_key_policy: SshHostKeyPolicy::Strict,
            ..cfg
        };
        let strict_args = build_ssh_tunnel_args(&strict_cfg, 45678).unwrap();
        assert!(strict_args.contains(&"StrictHostKeyChecking=yes".to_string()));
    }

    #[test]
    fn stderr_classifier_identifies_deterministic_and_transient_errors() {
        let (c1, _, det1) =
            classify_ssh_stderr("@@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @@@@");
        assert_eq!(c1, DIAG_HOST_KEY_VERIFICATION_FAILED);
        assert!(det1);

        let (c2, _, det2) = classify_ssh_stderr("ubuntu@1.2.3.4: Permission denied (publickey).");
        assert_eq!(c2, DIAG_SSH_AUTH_FAILED);
        assert!(det2);

        let (c3, _, det3) =
            classify_ssh_stderr("channel 2: open failed: administratively prohibited: open failed");
        assert_eq!(c3, DIAG_REMOTE_FORWARD_REJECTED);
        assert!(!det3);
    }

    #[cfg(unix)]
    #[test]
    fn ac4_orphan_cleanup_terminates_matching_fingerprint_and_spares_unrelated_process() {
        let dir = TempDir::new().unwrap();

        // Spawn 1 matching "orphan" process carrying exact `-L 127.0.0.1:49111:127.0.0.1:8790` argv
        // (`sleep 30; true` prevents POSIX sh from exec-replacing its own argv)
        let mut orphan = std::process::Command::new("sh")
            .args([
                "-c",
                "sleep 30; true",
                "keel-mock-ssh",
                "-L",
                "127.0.0.1:49111:127.0.0.1:8790",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn matching orphan");

        // Spawn 1 unrelated process whose cmdline does NOT match `-L 127.0.0.1:49222:127.0.0.1:8790`
        let mut innocent = std::process::Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn innocent process");

        // Give OS a tiny moment to populate proc argv
        std::thread::sleep(Duration::from_millis(80));

        save_persisted_tunnel_records(
            dir.path(),
            &[
                PersistedSshTunnelRecord {
                    pid: orphan.id(),
                    node_id: "node-orphan".to_string(),
                    local_port: 49111,
                    remote_api_port: 8790,
                    started_at: chrono::Utc::now().to_rfc3339(),
                },
                PersistedSshTunnelRecord {
                    pid: innocent.id(),
                    node_id: "node-reused-pid".to_string(),
                    local_port: 49222,
                    remote_api_port: 8790,
                    started_at: chrono::Utc::now().to_rfc3339(),
                },
            ],
        )
        .unwrap();

        let killed = cleanup_orphaned_tunnels(dir.path());
        // Reap orphan so it doesn't stay zombie in our own process table
        let orphan_status = orphan.wait().expect("reap orphan");
        assert!(!orphan_status.success(), "orphan should be killed by signal");
        assert_eq!(killed, 1, "must terminate ONLY the matching fingerprint orphan");
        assert!(
            innocent.try_wait().unwrap().is_none(),
            "unrelated process with non-matching cmdline must be spared!"
        );

        // Clean up our test's innocent sleep process
        let _ = innocent.kill();
        let _ = innocent.wait();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn ac4_drop_terminates_tracked_child_under_300ms() {
        let dir = TempDir::new().unwrap();
        let kp = DeviceKeypair::generate();
        let client = SshTransportClient::new(dir.path().to_path_buf(), kp);

        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn mock child");
        let pid = child.id();
        record_live_pid(
            &client.live_pids,
            dir.path(),
            PersistedSshTunnelRecord {
                pid,
                node_id: "node-drop-test".to_string(),
                local_port: 49333,
                remote_api_port: 8790,
                started_at: chrono::Utc::now().to_rfc3339(),
            },
        );

        let started = Instant::now();
        drop(client);
        let _ = child.wait();
        assert!(
            started.elapsed() < Duration::from_millis(400),
            "Drop must terminate tracked child promptly"
        );
        assert!(!is_pid_alive(pid), "child PID must not remain alive after Drop");
    }

    #[test]
    fn cmdline_fingerprint_rejects_port_prefix_collision() {
        assert!(cmdline_matches_tunnel_fingerprint(
            "ssh -N -T -L 127.0.0.1:49111:127.0.0.1:8790 -- hk",
            49111,
            8790
        ));
        assert!(cmdline_matches_tunnel_fingerprint(
            "ssh -L127.0.0.1:49111:127.0.0.1:8790",
            49111,
            8790
        ));
        assert!(
            !cmdline_matches_tunnel_fingerprint(
                "ssh -N -T -L 127.0.0.1:49111:127.0.0.1:87901 -- hk",
                49111,
                8790
            ),
            "port 8790 must not prefix-match 87901"
        );
    }

    #[tokio::test]
    async fn open_tcp_tunnel_rejects_crlf_header_injection() {
        use keel_mesh::cert::{CertConstraints, NodePlatform};
        use keel_mesh::identity::MeshRootKey;
        use keel_mesh::scope::NodeRole;

        let dir = TempDir::new().unwrap();
        let (root, _) = MeshRootKey::generate("").unwrap();
        let kp = DeviceKeypair::generate();
        let cert = CertBundle::issue_by_root(
            &root,
            kp.node_id(),
            kp.enc_pubkey(),
            NodeRole::Admin,
            NodePlatform::MacOs,
            "Admin",
            NodeRole::Admin.default_scopes(),
            chrono::Utc::now().timestamp(),
            86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();
        let peer_kp = DeviceKeypair::generate();
        let client = SshTransportClient::new(dir.path().to_path_buf(), kp);
        let auth = SshAuthContext {
            mesh_id: root.mesh_id(),
            self_bundle: cert,
            revocations: RevocationSet::new(),
        };

        let err = client
            .open_tcp_tunnel(
                &peer_kp.node_id().to_hex(),
                &peer_kp.node_id(),
                &auth,
                "127.0.0.1\r\nX-Injected: evil",
                8080,
                Duration::from_millis(50),
            )
            .await;
        assert!(matches!(
            err,
            Err(SshRpcCallError::RemoteRejected { ref code, .. }) if code == "INVALID_TUNNEL_TARGET"
        ));

        let err_port0 = client
            .open_tcp_tunnel(
                &peer_kp.node_id().to_hex(),
                &peer_kp.node_id(),
                &auth,
                "127.0.0.1",
                0,
                Duration::from_millis(50),
            )
            .await;
        assert!(matches!(
            err_port0,
            Err(SshRpcCallError::RemoteRejected { ref code, .. }) if code == "INVALID_TUNNEL_TARGET"
        ));
    }

    #[test]
    fn status_change_notification_filters_steady_state_jitter_and_fires_on_transitions() {
        let base = SshTunnelRuntimeSnapshot {
            node_id: "hk-node".to_string(),
            state: SshTunnelState::Connecting,
            local_port: None,
            rtt_ms: None,
            server_version: None,
            diag_code: None,
            warning: None,
            last_checked_at_ms: 1000,
        };
        let ready = SshTunnelRuntimeSnapshot {
            state: SshTunnelState::Ready,
            local_port: Some(18790),
            rtt_ms: Some(294),
            ..base.clone()
        };
        assert!(
            should_notify_status_change(&base, &ready),
            "Connecting -> Ready must notify UI"
        );

        let jitter = SshTunnelRuntimeSnapshot {
            rtt_ms: Some(305),
            ..ready.clone()
        };
        assert!(
            !should_notify_status_change(&ready, &jitter),
            "Small steady-state RTT jitter (<50ms) should not spam UI events"
        );

        let big_rtt_jump = SshTunnelRuntimeSnapshot {
            rtt_ms: Some(360),
            ..ready.clone()
        };
        assert!(
            should_notify_status_change(&ready, &big_rtt_jump),
            "Material RTT shift (>=50ms) should notify UI"
        );

        let degraded = SshTunnelRuntimeSnapshot {
            state: SshTunnelState::Reconnecting,
            local_port: None,
            rtt_ms: None,
            diag_code: Some(DIAG_SSH_NETWORK_UNREACHABLE.to_string()),
            ..ready.clone()
        };
        assert!(
            should_notify_status_change(&ready, &degraded),
            "Ready -> Reconnecting must notify UI"
        );

        // Verify register/remove direct override invokes on_status_change outside locks
        let dir = TempDir::new().unwrap();
        let kp = DeviceKeypair::generate();
        let client = SshTransportClient::new(dir.path().to_path_buf(), kp);
        let events = Arc::new(StdMutex::new(Vec::<(String, SshTunnelState, Option<u32>)>::new()));
        let events_cb = events.clone();
        client.set_on_status_change(Arc::new(move |snap| {
            events_cb
                .lock()
                .unwrap()
                .push((snap.node_id.clone(), snap.state, snap.rtt_ms));
        }));

        client.register_direct_loopback_endpoint("hk-1", 18790, 294, Some("0.4.20".into()));
        client.remove_direct_loopback_endpoint("hk-1");

        let recorded = events.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0], ("hk-1".to_string(), SshTunnelState::Ready, Some(294)));
        assert_eq!(recorded[1], ("hk-1".to_string(), SshTunnelState::Idle, None));
    }

    #[tokio::test]
    async fn wake_all_nodes_skips_stopped_error_and_ready_tunnels() {
        let dir = TempDir::new().unwrap();
        let kp = DeviceKeypair::generate();
        let client = SshTransportClient::new(dir.path().to_path_buf(), kp);

        let make_tunnel = |id: &str, state: SshTunnelState| {
            let wake = Arc::new(Notify::new());
            let status = Arc::new(StdMutex::new(SshTunnelRuntimeSnapshot {
                node_id: id.to_string(),
                state,
                local_port: None,
                rtt_ms: None,
                server_version: None,
                diag_code: None,
                warning: None,
                last_checked_at_ms: 0,
            }));
            let (tx, _rx) = oneshot::channel();
            let task = tokio::spawn(async {});
            (
                ManagedNodeTunnel {
                    config: MeshNodeTransportConfig {
                        node_id: id.to_string(),
                        transport_mode: MeshTransportMode::Auto,
                        ssh_target: Some("hk".to_string()),
                        ssh_port: None,
                        ssh_identity_file: None,
                        remote_api_port: 8790,
                        host_key_policy: SshHostKeyPolicy::AcceptNew,
                    },
                    status,
                    wake: wake.clone(),
                    shutdown_tx: Some(tx),
                    task,
                },
                wake,
            )
        };

        let (m_conn, wake_conn) = make_tunnel("n-conn", SshTunnelState::Connecting);
        let (m_ready, wake_ready) = make_tunnel("n-ready", SshTunnelState::Ready);
        let (m_err, wake_err) = make_tunnel("n-err", SshTunnelState::StoppedError);
        {
            let mut g = client.tunnels.write().await;
            g.insert("n-conn".into(), m_conn);
            g.insert("n-ready".into(), m_ready);
            g.insert("n-err".into(), m_err);
        }

        client.wake_all_nodes().await;

        let conn_notified = tokio::time::timeout(Duration::from_millis(50), wake_conn.notified())
            .await
            .is_ok();
        let ready_notified = tokio::time::timeout(Duration::from_millis(20), wake_ready.notified())
            .await
            .is_ok();
        let err_notified = tokio::time::timeout(Duration::from_millis(20), wake_err.notified())
            .await
            .is_ok();

        assert!(conn_notified, "Connecting tunnel must be woken");
        assert!(!ready_notified, "Ready tunnel must not be woken redundantly");
        assert!(!err_notified, "StoppedError tunnel must stay paused");
    }

    #[tokio::test]
    async fn concurrent_reconcile_node_config_serializes_without_spurious_idle_or_double_spawn() {
        let dir = TempDir::new().unwrap();
        let kp = DeviceKeypair::generate();
        let client = Arc::new(SshTransportClient::new(dir.path().to_path_buf(), kp));
        let events = Arc::new(StdMutex::new(Vec::<SshTunnelState>::new()));
        let events_cb = events.clone();
        client.set_on_status_change(Arc::new(move |snap| {
            events_cb.lock().unwrap().push(snap.state);
        }));

        // Invalid node_id hex lets the supervisor exit cleanly into StoppedError without spawning `ssh`
        let cfg = MeshNodeTransportConfig {
            node_id: "not-hex-id".to_string(),
            transport_mode: MeshTransportMode::Auto,
            ssh_target: Some("hk-test".to_string()),
            ssh_port: None,
            ssh_identity_file: None,
            remote_api_port: 8790,
            host_key_policy: SshHostKeyPolicy::AcceptNew,
        };

        let (r1, r2) = tokio::join!(
            client.reconcile_node_config(cfg.clone()),
            client.reconcile_node_config(cfg.clone())
        );
        r1.unwrap();
        r2.unwrap();

        // Give supervisor a brief moment to emit its terminal StoppedError
        tokio::time::sleep(Duration::from_millis(40)).await;

        let recorded = events.lock().unwrap().clone();
        assert!(
            !recorded.contains(&SshTunnelState::Idle),
            "Concurrent reconcile must never tear down and emit spurious Idle; got: {recorded:?}"
        );
        assert_eq!(
            recorded.first().copied(),
            Some(SshTunnelState::Connecting),
            "Connecting must always be emitted strictly before supervisor events; got: {recorded:?}"
        );
        assert_eq!(
            recorded.last().copied(),
            Some(SshTunnelState::StoppedError),
            "Supervisor terminal state must follow Connecting cleanly; got: {recorded:?}"
        );
        client.shutdown_all().await;
    }

    #[tokio::test]
    async fn wait_backoff_deterministic_stop_ignores_stale_wake_permits() {
        let status = Arc::new(StdMutex::new(SshTunnelRuntimeSnapshot {
            node_id: "hk-stopped".to_string(),
            state: SshTunnelState::StoppedError,
            local_port: None,
            rtt_ms: None,
            server_version: None,
            diag_code: Some(DIAG_HOST_KEY_VERIFICATION_FAILED.to_string()),
            warning: Some("host key changed".to_string()),
            last_checked_at_ms: 0,
        }));
        let wake = Arc::new(Notify::new());
        // Pre-store a stale permit as if wake_all_nodes() fired before entering StoppedError
        wake.notify_one();

        let status_bg = status.clone();
        let wake_bg = wake.clone();
        let (_shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let waiter = tokio::spawn(async move {
            let mut backoff_idx = 3usize;
            let backoff_secs = [1u64, 2, 5, 15, 30];
            let shutdown = wait_backoff_or_wake(
                true,
                &status_bg,
                &mut backoff_idx,
                &backoff_secs,
                &wake_bg,
                &mut shutdown_rx,
            )
            .await;
            (shutdown, backoff_idx)
        });

        // Waiter MUST remain paused despite the pre-stored stale permit
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(
            !waiter.is_finished(),
            "StoppedError pause must ignore stale wake permits while state is still StoppedError"
        );

        // Explicit user retry flips state out of StoppedError then notifies wake
        status.lock().unwrap().state = SshTunnelState::Connecting;
        wake.notify_one();

        let (shutdown, backoff_idx) = tokio::time::timeout(Duration::from_millis(200), waiter)
            .await
            .expect("explicit retry must release StoppedError pause promptly")
            .unwrap();
        assert!(!shutdown);
        assert_eq!(backoff_idx, 0);
    }

    #[tokio::test]
    async fn mark_node_degraded_preserves_stopped_error_and_newer_port_generation() {
        let dir = TempDir::new().unwrap();
        let kp = DeviceKeypair::generate();
        let client = SshTransportClient::new(dir.path().to_path_buf(), kp);

        // 1. Stale port P1 must NOT degrade a newer Ready tunnel on port P2
        client.register_direct_loopback_endpoint("hk-gen", 19002, 24, Some("0.4.20".into()));
        client
            .mark_node_degraded(
                "hk-gen",
                19001,
                DIAG_SSH_NETWORK_UNREACHABLE,
                "stale timeout on old port".into(),
                false,
            )
            .await;
        let after_stale = client.node_status("hk-gen").await.unwrap();
        assert_eq!(after_stale.state, SshTunnelState::Ready);
        assert_eq!(after_stale.local_port, Some(19002));
        assert_eq!(after_stale.diag_code, None);

        // 2. Transient mark_node_degraded(..., stop_retry = false) must NOT erase StoppedError
        client
            .mark_node_degraded(
                "hk-gen",
                19002,
                DIAG_HOST_KEY_VERIFICATION_FAILED,
                "host key changed".into(),
                true,
            )
            .await;
        let stopped = client.node_status("hk-gen").await.unwrap();
        assert_eq!(stopped.state, SshTunnelState::StoppedError);
        assert_eq!(
            stopped.diag_code.as_deref(),
            Some(DIAG_HOST_KEY_VERIFICATION_FAILED)
        );

        client
            .mark_node_degraded(
                "hk-gen",
                19002,
                DIAG_SSH_NETWORK_UNREACHABLE,
                "aborted in-flight rpc".into(),
                false,
            )
            .await;
        let still_stopped = client.node_status("hk-gen").await.unwrap();
        assert_eq!(still_stopped.state, SshTunnelState::StoppedError);
        assert_eq!(
            still_stopped.diag_code.as_deref(),
            Some(DIAG_HOST_KEY_VERIFICATION_FAILED)
        );
    }
}
