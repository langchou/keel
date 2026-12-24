//! Zero-extra-dependency stdio JSON-RPC 2.0 MCP bridge for forwarding MCP tool calls
//! from heterogeneous ACP agents to Keel's local Orchestrator MCP Hub (`keeld`).
//!
//! Phase 2 dynamic self-healing transport:
//! - Prefers `<KEEL_DATA_DIR>/run/keeld.sock` (`/mcp`) on Unix, while preserving legacy
//!   `KEEL_MCP_URL` / `--url` TCP loopback compatibility.
//! - On disconnect/failure, automatically re-reads `<KEEL_DATA_DIR>/run/keeld.json` to update
//!   the live socket or TCP endpoint and retries with `200ms / 600ms` backoff.

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const RETRY_BACKOFFS_MS: [u64; 2] = [200, 600];

#[derive(Debug, Clone, PartialEq, Eq)]
struct TcpEndpoint {
    host: String,
    port: u16,
    path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BridgeTarget {
    #[cfg(unix)]
    UnixSocket { socket_path: PathBuf, path: String },
    TcpHttp(TcpEndpoint),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiscoveryRecord {
    #[serde(default)]
    http_addr: Option<String>,
    #[serde(default)]
    mcp_url: Option<String>,
    #[serde(default)]
    socket_path: Option<String>,
}

fn parse_http_url(raw: &str) -> Result<TcpEndpoint> {
    let trimmed = raw.trim();
    let without_scheme = trimmed
        .strip_prefix("http://")
        .ok_or_else(|| anyhow!("KEEL_MCP_URL must start with 'http://', got '{trimmed}'"))?;

    let (authority, path) = match without_scheme.find('/') {
        Some(idx) => (&without_scheme[..idx], &without_scheme[idx..]),
        None => (without_scheme, "/mcp"),
    };

    let (host, port_str) = authority
        .rsplit_once(':')
        .ok_or_else(|| anyhow!("KEEL_MCP_URL missing explicit port: '{trimmed}'"))?;

    let port: u16 = port_str
        .parse()
        .with_context(|| format!("invalid port in KEEL_MCP_URL: '{port_str}'"))?;

    if host.is_empty() || port == 0 {
        return Err(anyhow!("invalid host/port in KEEL_MCP_URL: '{trimmed}'"));
    }

    Ok(TcpEndpoint {
        host: host.to_string(),
        port,
        path: if path.is_empty() {
            "/mcp".to_string()
        } else {
            path.to_string()
        },
    })
}

fn decode_chunked_body(raw: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut cursor = raw;
    loop {
        let Some(crlf_pos) = cursor.windows(2).position(|w| w == b"\r\n") else {
            return Err(anyhow!(
                "truncated chunked HTTP response: missing chunk size CRLF"
            ));
        };
        let size_line = std::str::from_utf8(&cursor[..crlf_pos])
            .context("invalid chunked transfer size header")?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let chunk_size = usize::from_str_radix(size_line, 16)
            .with_context(|| format!("invalid hex chunk size '{size_line}'"))?;
        cursor = &cursor[crlf_pos + 2..];
        if chunk_size == 0 {
            return Ok(out);
        }
        if cursor.len() < chunk_size + 2 {
            return Err(anyhow!(
                "truncated chunked HTTP response: expected {} bytes + CRLF, got {}",
                chunk_size,
                cursor.len()
            ));
        }
        out.extend_from_slice(&cursor[..chunk_size]);
        if &cursor[chunk_size..chunk_size + 2] != b"\r\n" {
            return Err(anyhow!(
                "malformed chunked HTTP response: missing trailing CRLF after chunk"
            ));
        }
        cursor = &cursor[chunk_size + 2..];
    }
}

fn sanitize_header_value(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| *c != '\r' && *c != '\n')
        .collect()
}

fn parse_content_length(header_text: &str) -> Option<usize> {
    for line in header_text.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                if let Ok(len) = v.trim().parse::<usize>() {
                    return Some(len);
                }
            }
        }
    }
    None
}

async fn forward_over_stream<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    host_header: &str,
    path: &str,
    thread_id: Option<&str>,
    bearer_token: Option<&str>,
    body: &str,
) -> Result<(u16, String)> {
    let mut req = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        path,
        host_header,
        body.len()
    );
    if let Some(tid) = thread_id.map(sanitize_header_value).filter(|s| !s.is_empty()) {
        req.push_str(&format!("X-Keel-Thread-Id: {tid}\r\n"));
    }
    if let Some(tok) = bearer_token.map(sanitize_header_value).filter(|s| !s.is_empty()) {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    req.push_str("\r\n");

    stream.write_all(req.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.flush().await?;

    let mut raw_resp = Vec::new();
    tokio::time::timeout(Duration::from_secs(30), stream.read_to_end(&mut raw_resp))
        .await
        .context("timed out reading response from Keel MCP Hub")??;

    let header_end = raw_resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| anyhow!("malformed HTTP response from Keel MCP Hub"))?;

    let header_text = std::str::from_utf8(&raw_resp[..header_end])
        .context("non-UTF8 HTTP headers from Keel MCP Hub")?;
    let body_bytes = &raw_resp[header_end + 4..];

    let status_code = header_text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(500);

    let is_chunked = header_text.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("transfer-encoding:") && lower.contains("chunked")
    });

    let decoded = if is_chunked {
        decode_chunked_body(body_bytes)?
    } else {
        if let Some(expected_len) = parse_content_length(header_text) {
            if body_bytes.len() < expected_len {
                return Err(anyhow!(
                    "truncated HTTP response from Keel MCP Hub: got {} of {} bytes",
                    body_bytes.len(),
                    expected_len
                ));
            }
            body_bytes[..expected_len].to_vec()
        } else {
            body_bytes.to_vec()
        }
    };

    let body_str = String::from_utf8_lossy(&decoded).trim().to_string();
    Ok((status_code, body_str))
}

async fn forward_to_target(
    target: &BridgeTarget,
    thread_id: Option<&str>,
    bearer_token: Option<&str>,
    body: &str,
) -> Result<(u16, String)> {
    match target {
        #[cfg(unix)]
        BridgeTarget::UnixSocket { socket_path, path } => {
            let mut stream = tokio::time::timeout(
                Duration::from_secs(5),
                tokio::net::UnixStream::connect(socket_path),
            )
            .await
            .with_context(|| {
                format!(
                    "timed out connecting to keeld Unix socket {}",
                    socket_path.display()
                )
            })?
            .with_context(|| {
                format!(
                    "failed to connect to keeld Unix socket {}",
                    socket_path.display()
                )
            })?;
            forward_over_stream(&mut stream, "localhost", path, thread_id, None, body).await
        }
        BridgeTarget::TcpHttp(endpoint) => {
            let addr = format!("{}:{}", endpoint.host, endpoint.port);
            let mut stream =
                tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(&addr))
                    .await
                    .with_context(|| format!("timed out connecting to Keel MCP Hub at {addr}"))?
                    .with_context(|| format!("failed to connect to Keel MCP Hub at {addr}"))?;
            forward_over_stream(
                &mut stream,
                &addr,
                &endpoint.path,
                thread_id,
                bearer_token,
                body,
            )
            .await
        }
    }
}

/// Discover ordered candidate MCP targets from `<data_dir>/run/keeld.json` and `keeld.sock`.
/// On Unix, always prefers the private `keeld.sock` domain socket before falling back to TCP.
fn discover_targets_from_data_dir(data_dir: &Path) -> Vec<BridgeTarget> {
    let mut targets = Vec::new();
    let run_dir = data_dir.join("run");
    let discovery_path = run_dir.join("keeld.json");
    let parsed: Option<DiscoveryRecord> = std::fs::read_to_string(&discovery_path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok());

    #[cfg(unix)]
    {
        if let Some(ref rec) = parsed {
            if let Some(ref sock) = rec.socket_path {
                let sock_path = PathBuf::from(sock.trim());
                if !sock.trim().is_empty() && sock_path.exists() {
                    targets.push(BridgeTarget::UnixSocket {
                        socket_path: sock_path,
                        path: "/mcp".to_string(),
                    });
                }
            }
        }
        let default_sock = run_dir.join("keeld.sock");
        if default_sock.exists()
            && !targets.iter().any(|t| matches!(t, BridgeTarget::UnixSocket { socket_path, .. } if socket_path == &default_sock))
        {
            targets.push(BridgeTarget::UnixSocket {
                socket_path: default_sock,
                path: "/mcp".to_string(),
            });
        }
    }

    if let Some(rec) = parsed {
        if let Some(ref mcp_url) = rec.mcp_url {
            if let Ok(ep) = parse_http_url(mcp_url) {
                targets.push(BridgeTarget::TcpHttp(ep));
            }
        } else if let Some(ref addr) = rec.http_addr {
            let candidate = format!("http://{}/mcp", addr.trim());
            if let Ok(ep) = parse_http_url(&candidate) {
                targets.push(BridgeTarget::TcpHttp(ep));
            }
        }
    }

    targets
}

struct BridgeResolver {
    #[cfg(unix)]
    explicit_socket: Option<PathBuf>,
    discovery_data_dir: Option<PathBuf>,
    fallback_tcp: Option<TcpEndpoint>,
    active_target: Option<BridgeTarget>,
}

impl BridgeResolver {
    fn from_args_and_env() -> Result<(Self, Option<String>)> {
        let (cli_url, cli_socket, cli_data_dir, cli_thread) = parse_cli_overrides();
        let raw_url = cli_url.or_else(|| read_non_empty_env("KEEL_MCP_URL"));
        let explicit_socket = cli_socket
            .or_else(|| read_non_empty_env("KEEL_MCP_SOCKET"))
            .map(PathBuf::from);
        let explicit_data_dir = cli_data_dir
            .or_else(|| read_non_empty_env("KEEL_DATA_DIR"))
            .map(PathBuf::from);
        let thread_id = cli_thread.or_else(|| read_non_empty_env("KEEL_THREAD_ID"));

        let fallback_tcp = match raw_url {
            Some(ref u) => Some(parse_http_url(u)?),
            None => None,
        };

        // Only fall back to default `~/.keel` discovery when neither explicit `--data-dir` /
        // `KEEL_DATA_DIR` nor explicit `--url` / `KEEL_MCP_URL` was supplied (preserves isolated
        // standalone TCP tests where an unreachable KEEL_MCP_URL must not hijack ~/.keel).
        let discovery_data_dir = explicit_data_dir.or_else(|| {
            if fallback_tcp.is_none() && explicit_socket.is_none() {
                dirs::home_dir().map(|h| h.join(".keel"))
            } else {
                None
            }
        });

        #[cfg(not(unix))]
        let _ = explicit_socket;

        let mut resolver = Self {
            #[cfg(unix)]
            explicit_socket,
            discovery_data_dir,
            fallback_tcp,
            active_target: None,
        };

        let initial_candidates = resolver.candidate_targets();
        if initial_candidates.is_empty() {
            return Err(anyhow!(
                "no MCP endpoint available: set KEEL_DATA_DIR (for keeld.sock / keeld.json) or KEEL_MCP_URL"
            ));
        }
        resolver.active_target = initial_candidates.into_iter().next();

        Ok((resolver, thread_id))
    }

    fn read_live_bearer_token(&self) -> Option<String> {
        if let Some(ref data_dir) = self.discovery_data_dir {
            let token_path = data_dir.join("run").join("keeld.token");
            if let Ok(raw) = std::fs::read_to_string(&token_path) {
                let trimmed = raw.trim().to_string();
                if !trimmed.is_empty() {
                    return Some(trimmed);
                }
            }
        }
        read_non_empty_env("KEEL_DAEMON_TOKEN")
    }

    fn candidate_targets(&self) -> Vec<BridgeTarget> {
        let mut out = Vec::new();
        #[cfg(unix)]
        if let Some(ref sock) = self.explicit_socket {
            out.push(BridgeTarget::UnixSocket {
                socket_path: sock.clone(),
                path: "/mcp".to_string(),
            });
        }
        if let Some(ref data_dir) = self.discovery_data_dir {
            for t in discover_targets_from_data_dir(data_dir) {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
        if let Some(ref ep) = self.fallback_tcp {
            let t = BridgeTarget::TcpHttp(ep.clone());
            if !out.contains(&t) {
                out.push(t);
            }
        }
        out
    }

    async fn try_target(
        target: &BridgeTarget,
        thread_id: Option<&str>,
        token: Option<&str>,
        body: &str,
    ) -> Result<(u16, String)> {
        let (status, resp_body) = forward_to_target(target, thread_id, token, body).await?;
        // Treat transient `503` (e.g., daemon draining/restarting) or `401` (rotated token
        // mid-restart) as retryable so self-heal re-reads `keeld.json` and `keeld.token`.
        if status == 503 || status == 401 {
            return Err(anyhow!(
                "transient HTTP {status} from Keel MCP Hub (retrying with fresh discovery)"
            ));
        }
        Ok((status, resp_body))
    }

    async fn forward_with_self_heal(
        &mut self,
        thread_id: Option<&str>,
        body: &str,
    ) -> Result<(u16, String)> {
        let mut last_err: Option<anyhow::Error> = None;
        let initial_token = self.read_live_bearer_token();

        // Initial attempt against cached active target first.
        if let Some(target) = self.active_target.clone() {
            match Self::try_target(&target, thread_id, initial_token.as_deref(), body).await {
                Ok(resp) => return Ok(resp),
                Err(err) => {
                    last_err = Some(err);
                }
            }
        }

        // Immediate secondary candidate attempt (e.g., stale socket -> live TCP from keeld.json)
        let refreshed_token = self.read_live_bearer_token();
        for cand in self.candidate_targets() {
            if self.active_target.as_ref() == Some(&cand) {
                continue;
            }
            match Self::try_target(&cand, thread_id, refreshed_token.as_deref(), body).await {
                Ok(resp) => {
                    self.active_target = Some(cand);
                    return Ok(resp);
                }
                Err(err) => {
                    last_err = Some(err);
                }
            }
        }

        // Backoff retries (`200ms`, `600ms`) with fresh `<KEEL_DATA_DIR>/run/keeld.{json,token}` re-read.
        for delay_ms in RETRY_BACKOFFS_MS {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            let token = self.read_live_bearer_token();
            let refreshed = self.candidate_targets();
            for cand in refreshed {
                match Self::try_target(&cand, thread_id, token.as_deref(), body).await {
                    Ok(resp) => {
                        self.active_target = Some(cand);
                        return Ok(resp);
                    }
                    Err(err) => {
                        last_err = Some(err);
                    }
                }
            }
        }

        Err(last_err.unwrap_or_else(|| anyhow!("no reachable Keel MCP Hub target")))
    }
}

fn parse_cli_overrides() -> (Option<String>, Option<String>, Option<String>, Option<String>) {
    let mut url = None;
    let mut socket = None;
    let mut data_dir = None;
    let mut thread_id = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--url" => url = args.next(),
            "--socket" => socket = args.next(),
            "--data-dir" => data_dir = args.next(),
            "--thread-id" => thread_id = args.next(),
            _ => {}
        }
    }
    (url, socket, data_dir, thread_id)
}

fn read_non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let (mut resolver, thread_id) = match BridgeResolver::from_args_and_env() {
        Ok(res) => res,
        Err(err) => {
            eprintln!("keel-mcp-bridge error: {err}");
            std::process::exit(2);
        }
    };

    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let incoming_id: Option<Value> = serde_json::from_str::<Value>(trimmed)
            .ok()
            .and_then(|v| v.get("id").cloned());

        match resolver
            .forward_with_self_heal(thread_id.as_deref(), trimmed)
            .await
        {
            Ok((status, resp_body)) => {
                if resp_body.is_empty() || status == 202 || status == 204 {
                    continue;
                }
                let parsed = serde_json::from_str::<Value>(&resp_body).ok();
                let is_valid_jsonrpc = parsed.as_ref().is_some_and(|v| {
                    v.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
                        && (v.get("result").is_some() || v.get("error").is_some())
                });
                let single_line = if status >= 400 && !is_valid_jsonrpc {
                    let Some(id) = incoming_id else {
                        continue;
                    };
                    let err_payload = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32000,
                            "message": format!("Keel MCP Hub HTTP {status}: {}", resp_body.replace(['\r', '\n'], " "))
                        }
                    });
                    serde_json::to_string(&err_payload).unwrap_or_default()
                } else if let Some(val) = parsed {
                    serde_json::to_string(&val).unwrap_or_else(|_| resp_body.replace(['\r', '\n'], " "))
                } else {
                    resp_body.replace(['\r', '\n'], " ")
                };
                if single_line.is_empty() {
                    continue;
                }
                if stdout.write_all(single_line.as_bytes()).await.is_err()
                    || stdout.write_all(b"\n").await.is_err()
                    || stdout.flush().await.is_err()
                {
                    break;
                }
            }
            Err(err) => {
                eprintln!("keel-mcp-bridge forward error: {err:#}");
                if let Some(id) = incoming_id {
                    let err_payload = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32000,
                            "message": format!("Keel MCP bridge error: {err}")
                        }
                    });
                    if let Ok(line) = serde_json::to_string(&err_payload) {
                        let _ = stdout.write_all(line.as_bytes()).await;
                        let _ = stdout.write_all(b"\n").await;
                        let _ = stdout.flush().await;
                    }
                }
            }
        }
    }
}
