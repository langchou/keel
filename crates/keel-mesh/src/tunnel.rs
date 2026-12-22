use crate::alpn::MAX_TUNNEL_CHUNK_BYTES;
use crate::error::{MeshError, MeshResult};
use crate::identity::Blake3Hash;
use crate::policy::LocalInboundPolicy;
use crate::wire::{
    frame_flags, frame_types, read_postcard_frame, write_postcard_frame,
};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use serde::{Deserialize, Serialize};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

pub const TUNNEL_SPLICE_BUF_BYTES: usize = 64 * 1024;
pub const TUNNEL_ERR_PORT_NOT_ALLOWED: &str = "PORT_NOT_ALLOWED";

/// `0x0301`: Request to open a loopback-only TCP-over-QUIC port forward on `keel/tunnel/1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TcpTunnelOpen {
    pub target_host: String,
    pub target_port: u16,
    #[serde(default)]
    pub label: Option<String>,
}

/// `0x0302`: Response to `TcpTunnelOpen`. When `ok == true`, the stream immediately upgrades
/// out of framed mode into bidirectional raw TCP splice (`copy_bidirectional_with_sizes`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TcpTunnelAck {
    pub ok: bool,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferKind {
    GitBundle,
    ContentBlob,
    BuildArtifact,
}

/// `0x0310`: Quota-guarded bulk transfer open frame (`GitBundle` / `ContentBlob` / `BuildArtifact`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferOpen {
    pub transfer_id: [u8; 16],
    pub kind: TransferKind,
    pub expected_bytes: u64,
    pub resume_offset: u64,
    #[serde(default)]
    pub expected_blake3: Option<Blake3Hash>,
}

/// `0x0311`: Quota-guarded bulk transfer acknowledgement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferAck {
    pub ok: bool,
    pub resume_offset: u64,
    #[serde(default)]
    pub error_message: Option<String>,
}

/// Strict SSRF guard for `keel/tunnel/1`:
/// - ONLY permits explicit loopback IP literals (`127.0.0.1`, `::1`, or `"localhost"` -> `127.0.0.1`).
/// - Rejects cloud metadata (`169.254.169.254`), link-local, LAN IPs (`10/8`, `172.16/12`, `192.168/16`),
///   public IPs, and arbitrary DNS hostnames (preventing DNS-rebinding SSRF).
/// - Requires `target_port` to be explicitly present in `policy.allow_tunnel_ports`.
/// - Every violation returns explicit `MeshError::PortNotAllowed`.
pub fn validate_tunnel_target(
    target_host: &str,
    target_port: u16,
    policy: &LocalInboundPolicy,
) -> MeshResult<SocketAddr> {
    let trimmed = target_host.trim();
    let target_desc = format!("{trimmed}:{target_port}");

    if target_port == 0 {
        return Err(MeshError::PortNotAllowed {
            target: target_desc,
            reason: "port 0 is forbidden".to_string(),
        });
    }

    let ip: IpAddr = if trimmed.eq_ignore_ascii_case("localhost") {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        trimmed.parse::<IpAddr>().map_err(|_| MeshError::PortNotAllowed {
            target: target_desc.clone(),
            reason: "non-IP hostnames are rejected to prevent DNS-rebinding SSRF".to_string(),
        })?
    };

    // Unconditional block on cloud metadata & non-loopback targets
    if !ip.is_loopback() {
        return Err(MeshError::PortNotAllowed {
            target: target_desc,
            reason: format!(
                "SSRF guard: non-loopback address {ip} is forbidden (only 127.0.0.1 / ::1 allowed)"
            ),
        });
    }

    // Strictly check loopback allowlist
    if !policy.is_loopback_port_allowed(target_port) {
        return Err(MeshError::PortNotAllowed {
            target: target_desc,
            reason: format!("port {target_port} is not in allow_tunnel_ports"),
        });
    }

    Ok(SocketAddr::new(ip, target_port))
}

/// Combines a QUIC `SendStream` and `RecvStream` into a single `AsyncRead + AsyncWrite` duplex stream
/// for zero-copy `tokio::io::copy_bidirectional_with_sizes`.
pub struct DuplexQuicStream {
    send: SendStream,
    recv: RecvStream,
}

impl DuplexQuicStream {
    pub fn new(send: SendStream, recv: RecvStream) -> Self {
        Self { send, recv }
    }

    pub fn into_parts(self) -> (SendStream, RecvStream) {
        (self.send, self.recv)
    }
}

impl AsyncRead for DuplexQuicStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.recv).poll_read(cx, buf)
    }
}

impl AsyncWrite for DuplexQuicStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        <SendStream as AsyncWrite>::poll_write(Pin::new(&mut self.send), cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        <SendStream as AsyncWrite>::poll_flush(Pin::new(&mut self.send), cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        <SendStream as AsyncWrite>::poll_shutdown(Pin::new(&mut self.send), cx)
    }
}

/// Server-side handler for an inbound `keel/tunnel/1` bidirectional TCP port forward stream.
/// Assumes peer authentication and `MeshScope::Tunnel` authorization have already been checked.
pub async fn handle_inbound_tcp_tunnel(
    mut send: SendStream,
    mut recv: RecvStream,
    policy: &LocalInboundPolicy,
) -> MeshResult<(u64, u64)> {
    let (hdr, open): (_, TcpTunnelOpen) =
        read_postcard_frame(&mut recv, MAX_TUNNEL_CHUNK_BYTES).await?;
    if hdr.frame_type != frame_types::TUNNEL_TCP_OPEN {
        let ack = TcpTunnelAck {
            ok: false,
            error_code: Some("PROTOCOL_VIOLATION".to_string()),
            error_message: Some(format!("expected TUNNEL_TCP_OPEN, got 0x{:04x}", hdr.frame_type)),
        };
        let _ = write_postcard_frame(
            &mut send,
            frame_types::TUNNEL_TCP_ACK,
            &ack,
            frame_flags::NONE,
            MAX_TUNNEL_CHUNK_BYTES,
        )
        .await;
        let _ = send.finish();
        return Err(MeshError::ProtocolViolation(
            "unexpected tunnel open frame type".to_string(),
        ));
    }

    let target_addr = match validate_tunnel_target(&open.target_host, open.target_port, policy) {
        Ok(addr) => addr,
        Err(err) => {
            let ack = TcpTunnelAck {
                ok: false,
                error_code: Some(TUNNEL_ERR_PORT_NOT_ALLOWED.to_string()),
                error_message: Some(err.to_string()),
            };
            let _ = write_postcard_frame(
                &mut send,
                frame_types::TUNNEL_TCP_ACK,
                &ack,
                frame_flags::NONE,
                MAX_TUNNEL_CHUNK_BYTES,
            )
            .await;
            let _ = send.finish();
            return Err(err);
        }
    };

    let mut tcp = match TcpStream::connect(target_addr).await {
        Ok(s) => s,
        Err(io_err) => {
            let ack = TcpTunnelAck {
                ok: false,
                error_code: Some("TARGET_CONNECT_FAILED".to_string()),
                error_message: Some(format!("failed to connect {target_addr}: {io_err}")),
            };
            let _ = write_postcard_frame(
                &mut send,
                frame_types::TUNNEL_TCP_ACK,
                &ack,
                frame_flags::NONE,
                MAX_TUNNEL_CHUNK_BYTES,
            )
            .await;
            let _ = send.finish();
            return Err(MeshError::Tunnel(format!(
                "connect {target_addr} failed: {io_err}"
            )));
        }
    };
    let _ = tcp.set_nodelay(true);

    let ack = TcpTunnelAck {
        ok: true,
        error_code: None,
        error_message: None,
    };
    write_postcard_frame(
        &mut send,
        frame_types::TUNNEL_TCP_ACK,
        &ack,
        frame_flags::NONE,
        MAX_TUNNEL_CHUNK_BYTES,
    )
    .await?;

    // Upgrade out of framed mode into bidirectional raw TCP splice
    let mut quic = DuplexQuicStream::new(send, recv);
    let (to_quic, to_tcp) = tokio::io::copy_bidirectional_with_sizes(
        &mut tcp,
        &mut quic,
        TUNNEL_SPLICE_BUF_BYTES,
        TUNNEL_SPLICE_BUF_BYTES,
    )
    .await
    .map_err(|e| MeshError::Tunnel(format!("bidirectional splice error: {e}")))?;

    Ok((to_quic, to_tcp))
}

/// Client-side helper opening a single SSRF-guarded loopback TCP stream over `keel/tunnel/1`.
pub async fn open_tcp_tunnel(
    conn: &Connection,
    target_host: impl Into<String>,
    target_port: u16,
    label: Option<String>,
) -> MeshResult<DuplexQuicStream> {
    let target_host = target_host.into();
    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| MeshError::Transport(format!("open_bi on keel/tunnel/1 failed: {e}")))?;
    let _ = send.set_priority(20);

    let req = TcpTunnelOpen {
        target_host: target_host.clone(),
        target_port,
        label,
    };
    write_postcard_frame(
        &mut send,
        frame_types::TUNNEL_TCP_OPEN,
        &req,
        frame_flags::NONE,
        MAX_TUNNEL_CHUNK_BYTES,
    )
    .await?;

    let (hdr, ack): (_, TcpTunnelAck) =
        read_postcard_frame(&mut recv, MAX_TUNNEL_CHUNK_BYTES).await?;
    if hdr.frame_type != frame_types::TUNNEL_TCP_ACK {
        return Err(MeshError::ProtocolViolation(
            "expected TUNNEL_TCP_ACK".to_string(),
        ));
    }
    if !ack.ok {
        let code = ack.error_code.as_deref().unwrap_or("");
        let msg = ack
            .error_message
            .unwrap_or_else(|| "tunnel rejected".to_string());
        if code == TUNNEL_ERR_PORT_NOT_ALLOWED {
            return Err(MeshError::PortNotAllowed {
                target: format!("{target_host}:{target_port}"),
                reason: msg,
            });
        }
        return Err(MeshError::Tunnel(msg));
    }

    Ok(DuplexQuicStream::new(send, recv))
}

/// Binds a local loopback TCP listener that forwards every accepted TCP connection over
/// `keel/tunnel/1` to `(remote_host, remote_port)` on the peer.
pub async fn spawn_local_port_forwarder(
    bind_addr: SocketAddr,
    conn: Connection,
    remote_host: String,
    remote_port: u16,
) -> MeshResult<(SocketAddr, JoinHandle<()>)> {
    if !bind_addr.ip().is_loopback() {
        return Err(MeshError::PortNotAllowed {
            target: bind_addr.to_string(),
            reason: "local forwarder bind address must be loopback".to_string(),
        });
    }
    let listener = TcpListener::bind(bind_addr).await?;
    let actual_addr = listener.local_addr()?;

    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut local_tcp, _)) = listener.accept().await else {
                break;
            };
            let conn = conn.clone();
            let remote_host = remote_host.clone();
            tokio::spawn(async move {
                let _ = local_tcp.set_nodelay(true);
                if let Ok(mut quic) = open_tcp_tunnel(&conn, remote_host, remote_port, None).await {
                    let _ = tokio::io::copy_bidirectional_with_sizes(
                        &mut local_tcp,
                        &mut quic,
                        TUNNEL_SPLICE_BUF_BYTES,
                        TUNNEL_SPLICE_BUF_BYTES,
                    )
                    .await;
                }
            });
        }
    });

    Ok((actual_addr, handle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssrf_guard_rejects_metadata_lan_and_unlisted_ports() {
        let mut policy = LocalInboundPolicy {
            allow_tunnel_ports: vec![5173, 9229],
            ..LocalInboundPolicy::default()
        };

        // Allowed loopback + allowlisted ports
        assert_eq!(
            validate_tunnel_target("127.0.0.1", 5173, &policy).unwrap(),
            "127.0.0.1:5173".parse::<SocketAddr>().unwrap()
        );
        assert_eq!(
            validate_tunnel_target("::1", 9229, &policy).unwrap(),
            "[::1]:9229".parse::<SocketAddr>().unwrap()
        );

        // Cloud metadata IP strictly rejected
        assert!(matches!(
            validate_tunnel_target("169.254.169.254", 80, &policy),
            Err(MeshError::PortNotAllowed { .. })
        ));
        // Even if port 80 were allowlisted, metadata IP is STILL rejected!
        policy.allow_tunnel_ports.push(80);
        assert!(matches!(
            validate_tunnel_target("169.254.169.254", 80, &policy),
            Err(MeshError::PortNotAllowed { .. })
        ));
        // LAN IP strictly rejected
        assert!(matches!(
            validate_tunnel_target("192.168.1.50", 80, &policy),
            Err(MeshError::PortNotAllowed { .. })
        ));
        assert!(matches!(
            validate_tunnel_target("10.0.0.1", 80, &policy),
            Err(MeshError::PortNotAllowed { .. })
        ));
        // Arbitrary DNS hostname rejected
        assert!(matches!(
            validate_tunnel_target("internal.corp", 80, &policy),
            Err(MeshError::PortNotAllowed { .. })
        ));
        // Loopback on non-allowlisted port rejected
        assert!(matches!(
            validate_tunnel_target("127.0.0.1", 5432, &policy),
            Err(MeshError::PortNotAllowed { .. })
        ));
    }
}
