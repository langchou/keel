use crate::capability::NodeDiskBudget;
use crate::cert::NodePlatform;
use crate::error::{MeshError, MeshResult};
use crate::policy::LocalInboundPolicy;
use crate::scope::NodeRole;
use iroh::endpoint::RelayMode;
use iroh::{EndpointAddr, RelayMap, RelayUrl, TransportAddr};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Network privacy and relay exposure policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyMode {
    /// Tier 0 default: LAN mDNS + UDP P2P + Private Relay (if configured) + n0 public blind relay fallback.
    #[default]
    #[serde(alias = "standard")]
    Auto,
    /// Prefer private relays, falling back to public blind relay only if unavailable.
    PreferPrivateRelay,
    /// Strict privacy mode: zero public relays and zero n0 Pkarr/DNS traffic.
    /// Allows ONLY direct LAN/WAN P2P + explicitly configured private relays.
    DirectOrPrivateRelayOnly,
    /// Pure LAN / loopback direct mode: disables ALL relays and external lookups.
    #[serde(alias = "lan_direct_only")]
    LanOnly,
}

impl PrivacyMode {
    /// Checks whether dialing `remote_addr` is permitted under this privacy mode.
    pub fn check_remote_addr(
        self,
        remote_addr: &EndpointAddr,
        allowed_private_relays: &[RelayUrl],
    ) -> MeshResult<()> {
        match self {
            Self::Auto | Self::PreferPrivateRelay => Ok(()),
            Self::DirectOrPrivateRelayOnly => {
                let mut has_permitted_addr = false;
                for addr in &remote_addr.addrs {
                    match addr {
                        TransportAddr::Ip(_) => {
                            has_permitted_addr = true;
                        }
                        TransportAddr::Relay(url) => {
                            if allowed_private_relays.contains(url) {
                                has_permitted_addr = true;
                            } else {
                                return Err(MeshError::PrivacyPolicyBlocked(format!(
                                    "public/unlisted relay '{url}' blocked under DirectOrPrivateRelayOnly"
                                )));
                            }
                        }
                        _ => {}
                    }
                }
                if !has_permitted_addr && !remote_addr.addrs.is_empty() {
                    return Err(MeshError::PrivacyPolicyBlocked(
                        "no permitted direct or private-relay transport addresses".to_string(),
                    ));
                }
                Ok(())
            }
            Self::LanOnly => {
                for addr in &remote_addr.addrs {
                    match addr {
                        TransportAddr::Relay(url) => {
                            return Err(MeshError::PrivacyPolicyBlocked(format!(
                                "relay '{url}' blocked under LanOnly"
                            )));
                        }
                        TransportAddr::Ip(sock) if !is_lan_or_loopback_ip(sock.ip()) => {
                            return Err(MeshError::PrivacyPolicyBlocked(format!(
                                "public IP '{}' blocked under LanOnly",
                                sock.ip()
                            )));
                        }
                        _ => {}
                    }
                }
                Ok(())
            }
        }
    }

    /// Returns a sanitized `EndpointAddr` containing only transport addresses permitted by
    /// this privacy mode (and excluding Clash/VPN `198.18.0.0/15` fake-IPs).
    ///
    /// Unlike `check_remote_addr` (which rejects an entire address if any disallowed entry
    /// is present), this allows a `LanOnly` or `DirectOrPrivateRelayOnly` device to still
    /// enroll/connect over LAN direct IPs when the remote peer generated its ticket in `Auto`
    /// mode (with both LAN IPs and a public relay URL).
    pub fn filter_remote_addr(
        self,
        remote_addr: &EndpointAddr,
        allowed_private_relays: &[RelayUrl],
    ) -> MeshResult<EndpointAddr> {
        let mut filtered = EndpointAddr::new(remote_addr.id);
        let mut blocked_reason: Option<String> = None;

        for addr in &remote_addr.addrs {
            match addr {
                TransportAddr::Ip(sock) => {
                    if is_clash_fake_ip(sock.ip()) {
                        continue;
                    }
                    match self {
                        Self::LanOnly if !is_lan_or_loopback_ip(sock.ip()) => {
                            blocked_reason.get_or_insert_with(|| {
                                format!("public IP '{}' blocked under LanOnly", sock.ip())
                            });
                        }
                        _ => {
                            filtered.addrs.insert(TransportAddr::Ip(*sock));
                        }
                    }
                }
                TransportAddr::Relay(url) => match self {
                    Self::Auto | Self::PreferPrivateRelay => {
                        filtered.addrs.insert(TransportAddr::Relay(url.clone()));
                    }
                    Self::DirectOrPrivateRelayOnly => {
                        if allowed_private_relays.contains(url) {
                            filtered.addrs.insert(TransportAddr::Relay(url.clone()));
                        } else {
                            blocked_reason.get_or_insert_with(|| {
                                format!(
                                    "public/unlisted relay '{url}' blocked under DirectOrPrivateRelayOnly"
                                )
                            });
                        }
                    }
                    Self::LanOnly => {
                        blocked_reason
                            .get_or_insert_with(|| format!("relay '{url}' blocked under LanOnly"));
                    }
                },
                other => {
                    if matches!(self, Self::Auto | Self::PreferPrivateRelay) {
                        filtered.addrs.insert(other.clone());
                    }
                }
            }
        }

        if filtered.addrs.is_empty() && !remote_addr.addrs.is_empty() {
            return Err(MeshError::PrivacyPolicyBlocked(blocked_reason.unwrap_or_else(
                || "no permitted transport addresses under current privacy mode".to_string(),
            )));
        }

        Ok(filtered)
    }
}

/// Self-hosted or custom relay endpoint specification (with Clash fake-IP bootstrap resilience).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayEndpointSpec {
    pub url: String,
    #[serde(default)]
    pub quic_port: Option<u16>,
    /// Optional pinned bootstrap IPs to bypass Clash/VPN `fake-ip` DNS hijacking while preserving TLS SNI.
    #[serde(default)]
    pub pinned_bootstrap_ips: Vec<IpAddr>,
    #[serde(default = "default_true")]
    pub is_private: bool,
}

fn default_true() -> bool {
    true
}

impl RelayEndpointSpec {
    pub fn parse_relay_url(&self) -> MeshResult<RelayUrl> {
        self.url
            .parse::<RelayUrl>()
            .map_err(|e| MeshError::Transport(format!("invalid relay url '{}': {e}", self.url)))
    }
}

/// Returns true if `ip` lies in `198.18.0.0/15` (RFC 2544 benchmark range commonly used by Clash `fake-ip`).
pub fn is_clash_fake_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            a == 198 && (b == 18 || b == 19)
        }
        IpAddr::V6(_) => false,
    }
}

/// Returns true if `ip` is loopback, RFC1918 private IPv4, IPv4 link-local, or IPv6 ULA/link-local.
pub fn is_lan_or_loopback_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || is_cgnat_v4(v4)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback() || is_unique_local_v6(v6) || is_link_local_v6(v6)
        }
    }
}

fn is_cgnat_v4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 100 && (64..=127).contains(&b)
}

fn is_unique_local_v6(ip: Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xfe00) == 0xfc00
}

fn is_link_local_v6(ip: Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xffc0) == 0xfe80
}

/// Runtime configuration for a symmetric `MeshNode`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshConfig {
    pub mesh_name: String,
    pub display_name: String,
    pub role: NodeRole,
    pub platform: NodePlatform,
    pub privacy_mode: PrivacyMode,
    #[serde(default)]
    pub relays: Vec<RelayEndpointSpec>,
    #[serde(default)]
    pub inbound_policy: LocalInboundPolicy,
    #[serde(default)]
    pub enable_legacy_sync_v1: bool,
    #[serde(default = "default_heartbeat_secs")]
    pub heartbeat_interval_secs: u64,
    #[serde(default = "default_auth_timeout_secs")]
    pub auth_timeout_secs: u64,
    #[serde(default)]
    pub disk_budget: NodeDiskBudget,
    /// Optional HTTP/HTTPS proxy URL (`http://127.0.0.1:7890`) for iroh relay / Pkarr HTTPS traffic.
    /// Direct LAN/WAN UDP P2P paths remain unproxied.
    #[serde(default)]
    pub proxy_url: Option<String>,
}

fn default_heartbeat_secs() -> u64 {
    10
}

fn default_auth_timeout_secs() -> u64 {
    10
}

impl Default for MeshConfig {
    fn default() -> Self {
        Self {
            mesh_name: "Personal Mesh".to_string(),
            display_name: "keel-node".to_string(),
            role: NodeRole::Workstation,
            platform: NodePlatform::current(),
            privacy_mode: PrivacyMode::Auto,
            relays: Vec::new(),
            inbound_policy: LocalInboundPolicy::default(),
            enable_legacy_sync_v1: false,
            heartbeat_interval_secs: default_heartbeat_secs(),
            auth_timeout_secs: default_auth_timeout_secs(),
            disk_budget: NodeDiskBudget::default(),
            proxy_url: None,
        }
    }
}

impl MeshConfig {
    /// Zero-network deterministic local configuration for offline LAN & automated integration tests.
    pub fn local_test(display_name: impl Into<String>, role: NodeRole) -> Self {
        Self {
            mesh_name: "Test Mesh".to_string(),
            display_name: display_name.into(),
            role,
            platform: NodePlatform::current(),
            privacy_mode: PrivacyMode::LanOnly,
            relays: Vec::new(),
            inbound_policy: LocalInboundPolicy::default(),
            enable_legacy_sync_v1: false,
            heartbeat_interval_secs: 10,
            auth_timeout_secs: 10,
            disk_budget: NodeDiskBudget::default(),
            proxy_url: None,
        }
    }

    pub fn private_relay_urls(&self) -> MeshResult<Vec<RelayUrl>> {
        let mut urls = Vec::new();
        for spec in &self.relays {
            if spec.is_private {
                urls.push(spec.parse_relay_url()?);
            }
        }
        Ok(urls)
    }

    pub fn build_relay_mode(&self) -> MeshResult<RelayMode> {
        match self.privacy_mode {
            PrivacyMode::LanOnly => Ok(RelayMode::Disabled),
            PrivacyMode::DirectOrPrivateRelayOnly => {
                let private_urls = self.private_relay_urls()?;
                if private_urls.is_empty() {
                    Ok(RelayMode::Disabled)
                } else {
                    Ok(RelayMode::custom(private_urls))
                }
            }
            PrivacyMode::Auto | PrivacyMode::PreferPrivateRelay => {
                let custom: Vec<RelayUrl> = self
                    .relays
                    .iter()
                    .map(RelayEndpointSpec::parse_relay_url)
                    .collect::<MeshResult<Vec<_>>>()?;
                if custom.is_empty() {
                    Ok(RelayMode::Default)
                } else {
                    Ok(RelayMode::Custom(RelayMap::from_iter(custom)))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::DeviceKeypair;
    use std::net::SocketAddr;

    #[test]
    fn privacy_mode_blocks_public_relays_and_detects_clash_fake_ip() {
        let kp = DeviceKeypair::generate();
        let pub_relay: RelayUrl = "https://relay.n0.example.com/".parse().unwrap();
        let priv_relay: RelayUrl = "https://relay.my-vps.example.com/".parse().unwrap();

        let addr_with_public =
            EndpointAddr::from_parts(kp.endpoint_id(), [TransportAddr::Relay(pub_relay.clone())]);
        let addr_with_private =
            EndpointAddr::from_parts(kp.endpoint_id(), [TransportAddr::Relay(priv_relay.clone())]);
        let addr_lan = EndpointAddr::from_parts(
            kp.endpoint_id(),
            [TransportAddr::Ip(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)),
                5555,
            ))],
        );

        assert!(matches!(
            PrivacyMode::DirectOrPrivateRelayOnly
                .check_remote_addr(&addr_with_public, std::slice::from_ref(&priv_relay)),
            Err(MeshError::PrivacyPolicyBlocked(_))
        ));
        assert!(PrivacyMode::DirectOrPrivateRelayOnly
            .check_remote_addr(&addr_with_private, &[priv_relay])
            .is_ok());

        assert!(PrivacyMode::LanOnly.check_remote_addr(&addr_lan, &[]).is_ok());
        assert!(matches!(
            PrivacyMode::LanOnly.check_remote_addr(&addr_with_public, &[]),
            Err(MeshError::PrivacyPolicyBlocked(_))
        ));

        assert!(is_clash_fake_ip(IpAddr::V4(Ipv4Addr::new(198, 18, 0, 5))));
        assert!(is_clash_fake_ip(IpAddr::V4(Ipv4Addr::new(198, 19, 255, 1))));
        assert!(!is_clash_fake_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))));

        // Mixed Auto ticket (LAN IP + public relay) can still be dialed under LanOnly by stripping relay
        let mixed = EndpointAddr::from_parts(
            kp.endpoint_id(),
            [
                TransportAddr::Ip(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)), 5555)),
                TransportAddr::Relay(pub_relay.clone()),
            ],
        );
        let filtered_lan = PrivacyMode::LanOnly.filter_remote_addr(&mixed, &[]).unwrap();
        assert_eq!(filtered_lan.ip_addrs().count(), 1);
        assert_eq!(filtered_lan.relay_urls().count(), 0);
        assert!(matches!(
            PrivacyMode::LanOnly.filter_remote_addr(&addr_with_public, &[]),
            Err(MeshError::PrivacyPolicyBlocked(_))
        ));
    }
}
