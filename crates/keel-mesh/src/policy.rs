use crate::cert::CertBundle;
use crate::error::{MeshError, MeshResult};
use crate::identity::{csprng_bytes, NodeId};
use crate::scope::{MeshScope, NodeRole, ScopeSet};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_DESKTOP_CONSENT_TTL_SECS: i64 = 15 * 60;
pub const DESKTOP_CONTROL_IDLE_TIMEOUT_SECS: i64 = 10 * 60;

/// Node-local inbound authorization firewall policy. Strictly NEVER synced across devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalInboundPolicy {
    /// Allow trusted personal nodes (`Admin`/`Workstation`/`Runner`) to execute commands/PTY.
    pub allow_remote_exec: bool,
    /// Explicitly allow a public `SuperNode` to invoke inbound `Exec` (DEFAULT: `false`!).
    #[serde(default)]
    pub allow_supernode_exec: bool,
    /// Explicitly allow a public `SuperNode` to open inbound `Tunnel` connections (DEFAULT: `false`!).
    #[serde(default)]
    pub allow_supernode_tunnel: bool,
    /// Explicit allowlist of loopback (`127.0.0.1` / `::1`) TCP ports permitted for `keel/tunnel/1`.
    #[serde(default)]
    pub allow_tunnel_ports: Vec<u16>,
    /// Allow forwarding to non-loopback LAN addresses (DEFAULT: `false`! Strictly guarded against SSRF).
    #[serde(default)]
    pub allow_non_loopback_tunnel: bool,
    /// Allow inbound `keel/media/1` screen viewing (DEFAULT: `false`; still requires live `SessionConsentGrant`).
    #[serde(default)]
    pub allow_desktop_view: bool,
    /// Allow inbound remote desktop keyboard/mouse control (DEFAULT: `false`; requires live consent + active media stream).
    #[serde(default)]
    pub allow_desktop_control: bool,
    /// Ephemeral borrowed worktree disk budget ceiling in GiB (DEFAULT: 8 GiB).
    #[serde(default = "default_ephemeral_disk_budget_gb")]
    pub ephemeral_disk_budget_gb: u64,
    /// Optional per-peer maximum scope ceiling overriding default role-based inbound mask.
    #[serde(default)]
    pub peer_scope_overrides: BTreeMap<NodeId, ScopeSet>,
}

fn default_ephemeral_disk_budget_gb() -> u64 {
    8
}

impl Default for LocalInboundPolicy {
    fn default() -> Self {
        Self {
            allow_remote_exec: true,
            allow_supernode_exec: false,
            allow_supernode_tunnel: false,
            allow_tunnel_ports: Vec::new(),
            allow_non_loopback_tunnel: false,
            allow_desktop_view: false,
            allow_desktop_control: false,
            ephemeral_disk_budget_gb: default_ephemeral_disk_budget_gb(),
            peer_scope_overrides: BTreeMap::new(),
        }
    }
}

impl LocalInboundPolicy {
    /// Computes the host-local inbound scope mask permitted for `(peer_node_id, peer_role)`.
    pub fn allowed_scopes_for_peer(&self, peer_node_id: &NodeId, peer_role: NodeRole) -> ScopeSet {
        let mut allowed = ScopeSet::from_scopes(&[
            MeshScope::Read,
            MeshScope::Interact,
            MeshScope::Approve,
            MeshScope::RepoSync,
            MeshScope::MeshAdmin,
        ]);

        // Exec gate (SuperNode rejected by default on personal workstations)
        let exec_ok = match peer_role {
            NodeRole::SuperNode => self.allow_remote_exec && self.allow_supernode_exec,
            NodeRole::Mobile => false,
            _ => self.allow_remote_exec,
        };
        if exec_ok {
            allowed.insert(MeshScope::Exec);
        }

        // Tunnel gate
        let tunnel_ok = match peer_role {
            NodeRole::SuperNode => self.allow_supernode_tunnel,
            _ => true,
        };
        if tunnel_ok {
            allowed.insert(MeshScope::Tunnel);
        }

        if self.allow_desktop_view {
            allowed.insert(MeshScope::DesktopView);
        }
        if self.allow_desktop_control && self.allow_desktop_view {
            allowed.insert(MeshScope::DesktopControl);
        }

        // Always intersect with hard protocol role ceiling
        allowed = allowed.intersection(peer_role.max_allowed_scopes());

        // Apply per-peer narrowing ceiling if present
        if let Some(peer_ceiling) = self.peer_scope_overrides.get(peer_node_id) {
            allowed = allowed.intersection(*peer_ceiling);
        }

        allowed
    }

    pub fn is_loopback_port_allowed(&self, port: u16) -> bool {
        self.allow_tunnel_ports.contains(&port)
    }
}

/// Ephemeral in-memory high-risk session consent grant (cleared on restart/sleep/lock).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionConsentGrant {
    pub grant_id: [u8; 16],
    pub peer_node_id: NodeId,
    pub granted_scopes: ScopeSet,
    pub issued_at: i64,
    pub expires_at: i64,
    pub last_activity_at: i64,
    /// Must be true while `DesktopControl` is active to prevent blind input injection.
    pub media_stream_active: bool,
    pub allow_clipboard: bool,
    pub revoked: bool,
}

impl SessionConsentGrant {
    pub fn issue(
        peer_node_id: NodeId,
        granted_scopes: ScopeSet,
        now_secs: i64,
        ttl_secs: i64,
        allow_clipboard: bool,
    ) -> MeshResult<Self> {
        if ttl_secs <= 0 {
            return Err(MeshError::ConsentRequired(
                "consent ttl_secs must be positive".to_string(),
            ));
        }
        let clamped_ttl = if granted_scopes.contains(MeshScope::DesktopView)
            || granted_scopes.contains(MeshScope::DesktopControl)
        {
            ttl_secs.min(MAX_DESKTOP_CONSENT_TTL_SECS)
        } else {
            ttl_secs
        };
        let mut scopes = granted_scopes;
        // DesktopControl requires DesktopView
        if scopes.contains(MeshScope::DesktopControl) {
            scopes.insert(MeshScope::DesktopView);
        }
        Ok(Self {
            grant_id: csprng_bytes::<16>(),
            peer_node_id,
            granted_scopes: scopes,
            issued_at: now_secs,
            expires_at: now_secs.saturating_add(clamped_ttl),
            last_activity_at: now_secs,
            media_stream_active: false,
            allow_clipboard,
            revoked: false,
        })
    }

    pub fn is_active(&self, now_secs: i64) -> bool {
        if self.revoked || now_secs < self.issued_at || now_secs > self.expires_at {
            return false;
        }
        if self.granted_scopes.contains(MeshScope::DesktopControl)
            && now_secs.saturating_sub(self.last_activity_at) > DESKTOP_CONTROL_IDLE_TIMEOUT_SECS
        {
            return false;
        }
        true
    }

    pub fn touch_activity(&mut self, now_secs: i64) {
        self.last_activity_at = now_secs;
    }

    pub fn downgrade_to_view_only(&mut self) {
        self.granted_scopes.remove(MeshScope::DesktopControl);
    }

    pub fn revoke(&mut self) {
        self.revoked = true;
        self.media_stream_active = false;
    }
}

/// Sensitive local administrative UI/cryptographic operations blocked during active remote control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensitiveLocalAction {
    UnlockMeshRootKey,
    CreateEnrollTicket,
    ModifyInboundPolicy,
    RevokeNode,
    ApproveNewConsent,
    ExportRecoveryPhrase,
}

/// Anti-self-escalation guard: whenever any active `DesktopControl` consent grant exists on this host,
/// synthetic remote input is strictly barred from unlocking root keys, enrolling devices, revoking peers,
/// modifying local inbound policies, or approving new consents.
#[derive(Debug, Clone, Copy, Default)]
pub struct RemoteControlledGuardMode;

impl RemoteControlledGuardMode {
    pub fn is_engaged(active_grants: &[SessionConsentGrant], now_secs: i64) -> bool {
        active_grants.iter().any(|g| {
            g.is_active(now_secs) && g.granted_scopes.contains(MeshScope::DesktopControl)
        })
    }

    pub fn check_local_action(
        action: SensitiveLocalAction,
        active_grants: &[SessionConsentGrant],
        now_secs: i64,
    ) -> MeshResult<()> {
        if Self::is_engaged(active_grants, now_secs) {
            return Err(MeshError::GuardModeBlocked(format!(
                "{action:?} is locked while an inbound DesktopControl session is active"
            )));
        }
        Ok(())
    }
}

/// Evaluates the 3-layer zero-trust authorization intersection:
/// `EffectiveScope(P -> T, op) = CertScopes(P) ∩ LocalInboundPolicy(T, P) ∩ ActiveSessionConsent(T, P, op)`.
pub fn authorize_operation(
    peer_cert: &CertBundle,
    policy: &LocalInboundPolicy,
    active_grants: &[SessionConsentGrant],
    required_scope: MeshScope,
    now_secs: i64,
) -> MeshResult<ScopeSet> {
    let peer_role = peer_cert.role();
    let cert_scopes = peer_cert.scopes();

    // Enforce hard role privilege ceiling even on already-parsed certs
    peer_role.validate_scopes(cert_scopes)?;

    let policy_scopes = policy.allowed_scopes_for_peer(&peer_cert.node_id(), peer_role);
    // Static scopes intersect `CertScopes ∩ LocalInboundPolicy`.
    // Interactive desktop scopes (`DesktopView` / `DesktopControl`) are intentionally stripped from
    // `EnrollTicketV2` default certs so enrollment alone never grants desktop access; for verified
    // `Admin` / `Workstation` peers they are authorized via
    // `RoleMaxCeiling ∩ LocalInboundPolicy ∩ ActiveSessionConsent` (SuperNode/Mobile/Runner stay barred).
    let static_effective = match required_scope {
        MeshScope::DesktopView | MeshScope::DesktopControl => {
            peer_role.max_allowed_scopes().intersection(policy_scopes)
        }
        _ => cert_scopes.intersection(policy_scopes),
    };

    if !static_effective.contains(required_scope) {
        return Err(MeshError::ScopeForbidden(format!(
            "peer {} ({}) denied scope '{required_scope}' (cert={cert_scopes}, local_policy={policy_scopes})",
            peer_cert.node_id().short_id(),
            peer_role
        )));
    }

    // High-risk desktop scopes require a live SessionConsentGrant
    match required_scope {
        MeshScope::DesktopView => {
            let matching_grant = active_grants
                .iter()
                .find(|g| {
                    g.peer_node_id == peer_cert.node_id()
                        && g.is_active(now_secs)
                        && g.granted_scopes.contains(MeshScope::DesktopView)
                })
                .ok_or_else(|| {
                    if active_grants
                        .iter()
                        .any(|g| g.peer_node_id == peer_cert.node_id() && g.revoked)
                    {
                        MeshError::ConsentRevoked("desktop_view consent was revoked".to_string())
                    } else {
                        MeshError::ConsentRequired(
                            "active SessionConsentGrant required for desktop_view".to_string(),
                        )
                    }
                })?;
            Ok(static_effective.intersection(matching_grant.granted_scopes))
        }
        MeshScope::DesktopControl => {
            let matching_grant = active_grants
                .iter()
                .find(|g| {
                    g.peer_node_id == peer_cert.node_id()
                        && g.is_active(now_secs)
                        && g.granted_scopes.contains(MeshScope::DesktopControl)
                        && g.granted_scopes.contains(MeshScope::DesktopView)
                })
                .ok_or_else(|| {
                    if active_grants
                        .iter()
                        .any(|g| g.peer_node_id == peer_cert.node_id() && g.revoked)
                    {
                        MeshError::ConsentRevoked("desktop_control consent was revoked".to_string())
                    } else {
                        MeshError::ConsentRequired(
                            "active SessionConsentGrant required for desktop_control".to_string(),
                        )
                    }
                })?;
            if !matching_grant.media_stream_active {
                return Err(MeshError::ConsentRequired(
                    "desktop_control requires an active keel/media/1 video stream (no blind input injection)"
                        .to_string(),
                ));
            }
            Ok(static_effective.intersection(matching_grant.granted_scopes))
        }
        _ => Ok(static_effective),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cert::{CertConstraints, NodePlatform};
    use crate::identity::{DeviceKeypair, MeshRootKey};

    #[test]
    fn three_layer_intersection_and_guard_mode() {
        let (root, _) = MeshRootKey::generate("").unwrap();
        let now = 1_750_000_000;
        let kp_win = DeviceKeypair::generate();
        let cert_win = CertBundle::issue_by_root(
            &root,
            kp_win.node_id(),
            kp_win.enc_pubkey(),
            NodeRole::Workstation,
            NodePlatform::Windows,
            "WinPC",
            NodeRole::Workstation
                .default_scopes()
                .with(MeshScope::DesktopView)
                .with(MeshScope::DesktopControl),
            now,
            90 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        // Default policy blocks desktop_view & desktop_control
        let mut policy = LocalInboundPolicy::default();
        assert!(matches!(
            authorize_operation(&cert_win, &policy, &[], MeshScope::DesktopView, now + 1),
            Err(MeshError::ScopeForbidden(_))
        ));

        // Even with local policy enabled, consent is still required!
        policy.allow_desktop_view = true;
        policy.allow_desktop_control = true;
        assert!(matches!(
            authorize_operation(&cert_win, &policy, &[], MeshScope::DesktopControl, now + 1),
            Err(MeshError::ConsentRequired(_))
        ));

        // Issue consent, but without active media stream -> blind input injection blocked!
        let mut grant = SessionConsentGrant::issue(
            kp_win.node_id(),
            ScopeSet::from_scopes(&[MeshScope::DesktopView, MeshScope::DesktopControl]),
            now + 1,
            600,
            false,
        )
        .unwrap();
        assert!(matches!(
            authorize_operation(
                &cert_win,
                &policy,
                std::slice::from_ref(&grant),
                MeshScope::DesktopControl,
                now + 2
            ),
            Err(MeshError::ConsentRequired(_))
        ));

        // Activate media stream -> DesktopControl succeeds AND GuardMode blocks sensitive local actions!
        grant.media_stream_active = true;
        let eff = authorize_operation(
            &cert_win,
            &policy,
            std::slice::from_ref(&grant),
            MeshScope::DesktopControl,
            now + 2,
        )
        .unwrap();
        assert!(eff.contains(MeshScope::DesktopControl));

        assert!(RemoteControlledGuardMode::is_engaged(
            std::slice::from_ref(&grant),
            now + 2
        ));
        assert!(matches!(
            RemoteControlledGuardMode::check_local_action(
                SensitiveLocalAction::UnlockMeshRootKey,
                std::slice::from_ref(&grant),
                now + 2,
            ),
            Err(MeshError::GuardModeBlocked(_))
        ));

        // Kill-switch revokes grant -> DesktopControl rejected and GuardMode disengages
        grant.revoke();
        assert!(matches!(
            authorize_operation(
                &cert_win,
                &policy,
                std::slice::from_ref(&grant),
                MeshScope::DesktopControl,
                now + 3
            ),
            Err(MeshError::ConsentRevoked(_))
        ));
        assert!(!RemoteControlledGuardMode::is_engaged(&[grant], now + 3));
    }

    #[test]
    fn supernode_exec_blocked_by_default_policy() {
        let (root, _) = MeshRootKey::generate("").unwrap();
        let now = 1_750_000_000;
        let kp_sup = DeviceKeypair::generate();
        let cert_sup = CertBundle::issue_by_root(
            &root,
            kp_sup.node_id(),
            kp_sup.enc_pubkey(),
            NodeRole::SuperNode,
            NodePlatform::Linux,
            "SG-Oracle",
            NodeRole::SuperNode.default_scopes().with(MeshScope::Exec),
            now,
            30 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        let policy = LocalInboundPolicy::default();
        assert!(matches!(
            authorize_operation(&cert_sup, &policy, &[], MeshScope::Exec, now + 1),
            Err(MeshError::ScopeForbidden(_))
        ));
        assert!(authorize_operation(&cert_sup, &policy, &[], MeshScope::Interact, now + 1).is_ok());
    }
}
