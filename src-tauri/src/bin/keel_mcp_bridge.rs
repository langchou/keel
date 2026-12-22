//! Zero-extra-dependency stdio JSON-RPC 2.0 MCP bridge for forwarding MCP tool calls
//! from heterogeneous ACP agents to Keel's embedded local Orchestrator MCP Hub over HTTP/1.1 TCP.

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

#[derive(Debug, Clone)]
struct Endpoint {
    host: String,
    port: u16,
    path: String,
}

fn parse_http_url(raw: &str) -> Result<Endpoint> {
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

    Ok(Endpoint {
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
            break;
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
            break;
        }
        if cursor.len() < chunk_size {
            out.extend_from_slice(cursor);
            break;
        }
        out.extend_from_slice(&cursor[..chunk_size]);
        cursor = &cursor[chunk_size..];
        if cursor.starts_with(b"\r\n") {
            cursor = &cursor[2..];
        }
    }
    Ok(out)
}

async fn forward_http_post(
    endpoint: &Endpoint,
    thread_id: Option<&str>,
    body: &str,
) -> Result<(u16, String)> {
    let addr = format!("{}:{}", endpoint.host, endpoint.port);
    let mut stream = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(&addr))
        .await
        .with_context(|| format!("timed out connecting to Keel MCP Hub at {addr}"))?
        .with_context(|| format!("failed to connect to Keel MCP Hub at {addr}"))?;

    let mut req = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        endpoint.path,
        addr,
        body.len()
    );
    if let Some(tid) = thread_id.filter(|s| !s.trim().is_empty()) {
        req.push_str(&format!("X-Keel-Thread-Id: {}\r\n", tid.trim()));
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
        body_bytes.to_vec()
    };

    let body_str = String::from_utf8_lossy(&decoded).trim().to_string();
    Ok((status_code, body_str))
}

fn parse_cli_overrides() -> (Option<String>, Option<String>) {
    let mut url = None;
    let mut thread_id = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--url" => url = args.next(),
            "--thread-id" => thread_id = args.next(),
            _ => {}
        }
    }
    (url, thread_id)
}

fn read_non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let (cli_url, cli_thread) = parse_cli_overrides();
    let mcp_url = cli_url
        .or_else(|| read_non_empty_env("KEEL_MCP_URL"))
        .unwrap_or_default();
    let thread_id = cli_thread.or_else(|| read_non_empty_env("KEEL_THREAD_ID"));

    let endpoint = match parse_http_url(&mcp_url) {
        Ok(ep) => ep,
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

        match forward_http_post(&endpoint, thread_id.as_deref(), trimmed).await {
            Ok((status, resp_body)) => {
                if resp_body.is_empty() || status == 202 || status == 204 {
                    continue;
                }
                // Compact valid JSON to a single NDJSON line for stdio MCP clients
                let single_line = serde_json::from_str::<Value>(&resp_body)
                    .and_then(|v| serde_json::to_string(&v))
                    .unwrap_or_else(|_| resp_body.replace(['\r', '\n'], " "));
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
