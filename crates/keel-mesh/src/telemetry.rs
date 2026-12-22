use crate::config::{is_clash_fake_ip, is_lan_or_loopback_ip};
use crate::identity::NodeId;
use crate::scope::NodeRole;
use iroh::endpoint::Connection;
use iroh::{RelayUrl, TransportAddr};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

/// 5-tier transport path classification matching Protocol Spec §6.1, §7.2 & Keel Connect SSH Spec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    SshDirect,
    LanDirect,
    WanDirect,
    PrivateRelay,
    PublicRelay,
    Offline,
}

impl PathKind {
    /// Higher score means better path preference (`SshDirect == LanDirect > WanDirect > PrivateRelay > PublicRelay > Offline`).
    pub const fn quality_rank(self) -> u8 {
        match self {
            Self::SshDirect | Self::LanDirect => 4,
            Self::WanDirect => 3,
            Self::PrivateRelay => 2,
            Self::PublicRelay => 1,
            Self::Offline => 0,
        }
    }
}

/// UI-facing peer link telemetry snapshot (Desktop React 19 & iOS SwiftUI contract, Spec §7.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkTelemetrySnapshot {
    pub peer_id: String,
    pub device_name: String,
    pub role: NodeRole,
    pub state: String,
    pub path_kind: PathKind,
    #[serde(default)]
    pub selected_remote_addr: Option<String>,
    #[serde(default)]
    pub rtt_ms: Option<u32>,
    #[serde(default)]
    pub rtt_min_ms: Option<u32>,
    #[serde(default)]
    pub jitter_ms: Option<u32>,
    pub packet_loss_permille: u16,
    pub tx_bps: u64,
    pub rx_bps: u64,
    pub active_mtu: u16,
    pub active_channels: Vec<String>,
    pub remote_desktop_ready: bool,
    pub nat_type: String,
    #[serde(default)]
    pub warnings: Vec<String>,
    pub sampled_at_unix_ms: i64,
}

pub fn classify_ip_path(addr: SocketAddr) -> PathKind {
    if is_lan_or_loopback_ip(addr.ip()) {
        PathKind::LanDirect
    } else {
        PathKind::WanDirect
    }
}

pub fn classify_transport_addr(
    addr: &TransportAddr,
    private_relays: &[RelayUrl],
) -> PathKind {
    match addr {
        TransportAddr::Ip(sock) => classify_ip_path(*sock),
        TransportAddr::Relay(url) => {
            if private_relays.contains(url) {
                PathKind::PrivateRelay
            } else {
                PathKind::PublicRelay
            }
        }
        _ => PathKind::WanDirect,
    }
}

/// Builds a live `LinkTelemetrySnapshot` directly from an active `iroh::endpoint::Connection`.
pub fn snapshot_from_connection(
    conn: &Connection,
    device_name: impl Into<String>,
    role: NodeRole,
    private_relays: &[RelayUrl],
    active_channels: Vec<String>,
    has_desktop_view_scope: bool,
) -> LinkTelemetrySnapshot {
    let peer_id = NodeId::from(conn.remote_id()).to_hex();
    let paths = conn.paths();
    let selected = paths
        .iter()
        .find(|p| p.is_selected())
        .or_else(|| paths.iter().next());

    let mut path_kind = PathKind::Offline;
    let mut selected_remote_addr = None;
    let mut rtt_ms = None;
    let mut packet_loss_permille = 0u16;
    let mut active_mtu = 1200u16;
    let mut warnings = Vec::new();

    if let Some(path) = selected {
        let remote = path.remote_addr();
        path_kind = classify_transport_addr(remote, private_relays);
        selected_remote_addr = Some(match remote {
            TransportAddr::Ip(sock) => {
                if is_clash_fake_ip(sock.ip()) {
                    warnings.push("clash_fake_ip_detected".to_string());
                }
                sock.to_string()
            }
            TransportAddr::Relay(url) => {
                if path_kind == PathKind::PublicRelay {
                    warnings.push("public_relay_throttled".to_string());
                }
                url.to_string()
            }
            other => format!("{other:?}"),
        });

        let stats = path.stats();
        let ms = stats.rtt.as_millis().min(u32::MAX as u128) as u32;
        rtt_ms = Some(ms);
        active_mtu = stats.current_mtu;
        if let Some(permille) = stats
            .lost_packets
            .saturating_mul(1000)
            .checked_div(stats.sent_packets)
        {
            packet_loss_permille = permille.min(1000) as u16;
        }
    }

    let is_closed = conn.close_reason().is_some();
    let state = if is_closed {
        "offline".to_string()
    } else if packet_loss_permille > 150 {
        "degraded".to_string()
    } else {
        "connected".to_string()
    };

    let remote_desktop_ready = !is_closed
        && has_desktop_view_scope
        && rtt_ms.map(|r| r <= 80).unwrap_or(false)
        && packet_loss_permille <= 50;

    LinkTelemetrySnapshot {
        peer_id,
        device_name: device_name.into(),
        role,
        state,
        path_kind,
        selected_remote_addr,
        rtt_ms,
        rtt_min_ms: rtt_ms,
        jitter_ms: None,
        packet_loss_permille,
        tx_bps: 0,
        rx_bps: 0,
        active_mtu,
        active_channels,
        remote_desktop_ready,
        nat_type: match path_kind {
            PathKind::SshDirect => "ssh_direct".to_string(),
            PathKind::LanDirect => "lan_direct".to_string(),
            PathKind::WanDirect => "wan_p2p".to_string(),
            PathKind::PrivateRelay | PathKind::PublicRelay => "relayed".to_string(),
            PathKind::Offline => "unknown".to_string(),
        },
        warnings,
        sampled_at_unix_ms: chrono::Utc::now().timestamp_millis(),
    }
}
