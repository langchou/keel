use crate::error::{MeshError, MeshResult};
use serde::{Deserialize, Serialize};
use std::fmt;

/// 9-bit capability scope bitmap for Keel Personal Mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum MeshScope {
    Read = 0,
    #[serde(alias = "chat")]
    Interact = 1,
    Approve = 2,
    #[serde(alias = "terminal")]
    Exec = 3,
    Tunnel = 4,
    RepoSync = 5,
    #[serde(alias = "desktop:view")]
    DesktopView = 6,
    #[serde(alias = "desktop:control")]
    DesktopControl = 7,
    #[serde(alias = "admin")]
    MeshAdmin = 8,
}

impl MeshScope {
    pub const ALL_SCOPES: [MeshScope; 9] = [
        Self::Read,
        Self::Interact,
        Self::Approve,
        Self::Exec,
        Self::Tunnel,
        Self::RepoSync,
        Self::DesktopView,
        Self::DesktopControl,
        Self::MeshAdmin,
    ];

    #[inline]
    pub const fn bit(self) -> u32 {
        1u32 << (self as u8)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Interact => "interact",
            Self::Approve => "approve",
            Self::Exec => "exec",
            Self::Tunnel => "tunnel",
            Self::RepoSync => "repo_sync",
            Self::DesktopView => "desktop_view",
            Self::DesktopControl => "desktop_control",
            Self::MeshAdmin => "mesh_admin",
        }
    }

    /// Maps both v2 canonical names and v1 legacy `DeviceScope` strings without privilege escalation.
    pub fn from_v1_or_v2_str(s: &str) -> Option<ScopeSet> {
        match s.trim().to_ascii_lowercase().as_str() {
            "read" => Some(ScopeSet::from_scope(Self::Read)),
            "interact" | "chat" => Some(ScopeSet::from_scope(Self::Interact)),
            "approve" => Some(ScopeSet::from_scope(Self::Approve)),
            "write" => Some(ScopeSet::from_scopes(&[Self::Interact, Self::RepoSync])),
            "exec" | "terminal" => Some(ScopeSet::from_scope(Self::Exec)),
            "tunnel" => Some(ScopeSet::from_scope(Self::Tunnel)),
            "repo_sync" => Some(ScopeSet::from_scope(Self::RepoSync)),
            "desktop_view" | "desktop:view" => Some(ScopeSet::from_scope(Self::DesktopView)),
            "desktop_control" | "desktop:control" => {
                Some(ScopeSet::from_scope(Self::DesktopControl))
            }
            "mesh_admin" | "admin" => Some(ScopeSet::from_scope(Self::MeshAdmin)),
            _ => None,
        }
    }
}

impl fmt::Display for MeshScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Compact 32-bit scope bitmask (bits 0..=8 defined by `MeshScope`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct ScopeSet(pub u32);

impl ScopeSet {
    pub const EMPTY: Self = Self(0);
    pub const ALL_MASK: u32 = (1u32 << 9) - 1;
    pub const ALL: Self = Self(Self::ALL_MASK);

    #[inline]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    #[inline]
    pub const fn from_bits_truncate(bits: u32) -> Self {
        Self(bits & Self::ALL_MASK)
    }

    #[inline]
    pub const fn from_scope(scope: MeshScope) -> Self {
        Self(scope.bit())
    }

    pub fn from_scopes(scopes: &[MeshScope]) -> Self {
        let mut bits = 0u32;
        for &scope in scopes {
            bits |= scope.bit();
        }
        Self(bits)
    }

    #[inline]
    pub const fn bits(self) -> u32 {
        self.0
    }

    #[inline]
    pub const fn has_unknown_bits(self) -> bool {
        (self.0 & !Self::ALL_MASK) != 0
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    pub const fn contains(self, scope: MeshScope) -> bool {
        (self.0 & scope.bit()) != 0
    }

    #[inline]
    pub fn insert(&mut self, scope: MeshScope) {
        self.0 |= scope.bit();
    }

    #[inline]
    pub fn remove(&mut self, scope: MeshScope) {
        self.0 &= !scope.bit();
    }

    #[inline]
    pub const fn with(self, scope: MeshScope) -> Self {
        Self(self.0 | scope.bit())
    }

    #[inline]
    pub const fn without(self, scope: MeshScope) -> Self {
        Self(self.0 & !scope.bit())
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    #[inline]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    #[inline]
    pub const fn is_subset_of(self, superset: Self) -> bool {
        (self.0 & !superset.0) == 0
    }

    pub fn to_scopes(self) -> Vec<MeshScope> {
        MeshScope::ALL_SCOPES
            .iter()
            .copied()
            .filter(|&s| self.contains(s))
            .collect()
    }

    pub fn to_names(self) -> Vec<&'static str> {
        self.to_scopes().into_iter().map(MeshScope::as_str).collect()
    }

    pub fn from_v1_or_v2_list<'a>(items: impl IntoIterator<Item = &'a str>) -> Result<Self, MeshError> {
        let mut set = ScopeSet::EMPTY;
        for item in items {
            let parsed = MeshScope::from_v1_or_v2_str(item).ok_or_else(|| {
                MeshError::ScopeForbidden(format!("unknown scope '{item}'"))
            })?;
            set = set.union(parsed);
        }
        Ok(set)
    }
}

impl fmt::Display for ScopeSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = self.to_names();
        write!(f, "[{}]", names.join(", "))
    }
}

/// Device role within a Personal Mesh, paired with hard protocol-level privilege ceilings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeRole {
    Admin,
    Workstation,
    Mobile,
    Runner,
    SuperNode,
}

impl NodeRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Workstation => "workstation",
            Self::Mobile => "mobile",
            Self::Runner => "runner",
            Self::SuperNode => "super_node",
        }
    }

    /// Scopes that are unconditionally forbidden for this role at protocol verification time.
    ///
    /// Hard invariants:
    /// - `SuperNode` NEVER holds `MeshAdmin`, `Approve`, `DesktopView`, or `DesktopControl`.
    /// - `Mobile` NEVER holds `MeshAdmin`, `Exec`, or `DesktopControl`.
    /// - `Runner` NEVER holds `MeshAdmin`, `Approve`, `DesktopView`, or `DesktopControl`.
    /// - `Workstation` NEVER holds `MeshAdmin`.
    pub const fn forbidden_scopes(self) -> ScopeSet {
        match self {
            Self::Admin => ScopeSet::EMPTY,
            Self::Workstation => ScopeSet::from_scope(MeshScope::MeshAdmin),
            Self::Mobile => ScopeSet(
                MeshScope::MeshAdmin.bit()
                    | MeshScope::Exec.bit()
                    | MeshScope::DesktopControl.bit(),
            ),
            Self::Runner => ScopeSet(
                MeshScope::MeshAdmin.bit()
                    | MeshScope::Approve.bit()
                    | MeshScope::DesktopView.bit()
                    | MeshScope::DesktopControl.bit(),
            ),
            Self::SuperNode => ScopeSet(
                MeshScope::MeshAdmin.bit()
                    | MeshScope::Approve.bit()
                    | MeshScope::DesktopView.bit()
                    | MeshScope::DesktopControl.bit(),
            ),
        }
    }

    /// Maximum scopes this role is ever permitted to hold under the protocol specification.
    pub const fn max_allowed_scopes(self) -> ScopeSet {
        ScopeSet::ALL.difference(self.forbidden_scopes())
    }

    /// Safe default scopes for enrollment (never grants `DesktopView` or `DesktopControl`).
    pub const fn default_scopes(self) -> ScopeSet {
        match self {
            Self::Admin => ScopeSet(
                MeshScope::Read.bit()
                    | MeshScope::Interact.bit()
                    | MeshScope::Approve.bit()
                    | MeshScope::Exec.bit()
                    | MeshScope::Tunnel.bit()
                    | MeshScope::RepoSync.bit()
                    | MeshScope::MeshAdmin.bit(),
            ),
            Self::Workstation => ScopeSet(
                MeshScope::Read.bit()
                    | MeshScope::Interact.bit()
                    | MeshScope::Approve.bit()
                    | MeshScope::Exec.bit()
                    | MeshScope::Tunnel.bit()
                    | MeshScope::RepoSync.bit(),
            ),
            Self::Mobile => ScopeSet(
                MeshScope::Read.bit()
                    | MeshScope::Interact.bit()
                    | MeshScope::Approve.bit()
                    | MeshScope::Tunnel.bit(),
            ),
            Self::Runner => ScopeSet(
                MeshScope::Read.bit()
                    | MeshScope::Interact.bit()
                    | MeshScope::Exec.bit()
                    | MeshScope::Tunnel.bit()
                    | MeshScope::RepoSync.bit(),
            ),
            Self::SuperNode => ScopeSet(
                MeshScope::Read.bit()
                    | MeshScope::Interact.bit()
                    | MeshScope::Tunnel.bit()
                    | MeshScope::RepoSync.bit(),
            ),
        }
    }

    /// Default certificate TTL in seconds (Workstation/Mobile/Admin = 90d, SuperNode/Runner = 30d).
    pub const fn default_cert_ttl_secs(self) -> i64 {
        match self {
            Self::Admin | Self::Workstation | Self::Mobile => 90 * 86_400,
            Self::Runner | Self::SuperNode => 30 * 86_400,
        }
    }

    /// Enforces hard protocol privilege ceiling and rejects unknown high bits.
    pub fn validate_scopes(self, scopes: ScopeSet) -> MeshResult<()> {
        if scopes.has_unknown_bits() {
            return Err(MeshError::RolePrivilegeCeiling {
                role: self.as_str().to_string(),
                forbidden: format!("unknown_bits(0x{:x})", scopes.bits() & !ScopeSet::ALL_MASK),
            });
        }
        let violated = scopes.intersection(self.forbidden_scopes());
        if !violated.is_empty() {
            return Err(MeshError::RolePrivilegeCeiling {
                role: self.as_str().to_string(),
                forbidden: violated.to_string(),
            });
        }
        Ok(())
    }
}

impl fmt::Display for NodeRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supernode_privilege_ceiling_enforced() {
        for forbidden in [
            MeshScope::MeshAdmin,
            MeshScope::Approve,
            MeshScope::DesktopView,
            MeshScope::DesktopControl,
        ] {
            let err = NodeRole::SuperNode
                .validate_scopes(ScopeSet::from_scope(forbidden))
                .expect_err("SuperNode must never hold forbidden scope");
            assert!(matches!(err, MeshError::RolePrivilegeCeiling { .. }));
        }
        assert!(NodeRole::SuperNode
            .validate_scopes(NodeRole::SuperNode.default_scopes())
            .is_ok());
    }

    #[test]
    fn v1_scope_mapping_preserves_zero_escalation() {
        let write = MeshScope::from_v1_or_v2_str("write").unwrap();
        assert!(write.contains(MeshScope::Interact));
        assert!(write.contains(MeshScope::RepoSync));
        assert!(!write.contains(MeshScope::Exec));
        assert!(!write.contains(MeshScope::MeshAdmin));
        assert_eq!(
            MeshScope::from_v1_or_v2_str("desktop:view").unwrap(),
            ScopeSet::from_scope(MeshScope::DesktopView)
        );
        assert_eq!(
            MeshScope::from_v1_or_v2_str("desktop:control").unwrap(),
            ScopeSet::from_scope(MeshScope::DesktopControl)
        );
    }
}
