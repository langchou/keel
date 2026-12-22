use crate::error::{MeshError, MeshResult};
use crate::identity::{csprng_bytes, MeshId, MeshRootKey, NodeId};
use crate::revocation::RevocationSet;
use crate::scope::{MeshScope, NodeRole, ScopeSet};
use crate::serde_helpers;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

pub const NODE_CERT_VERSION: u16 = 2;
pub const DOMAIN_SEP_NODE_CERT: &[u8] = b"keel.mesh.v2.node_cert\0";
pub const DOMAIN_SEP_CERT_RENEW_POP: &[u8] = b"keel.mesh.v2.cert_renew_pop\0";
pub const MAX_CERT_CHAIN_DEPTH: usize = 1;
pub const MAX_CLOCK_SKEW_SECS: i64 = 300;
pub const MAX_DELEGATED_OVERHANG_SECS: i64 = 30 * 86_400;
pub const RENEWAL_WINDOW_SECS: i64 = 14 * 86_400;
pub const MAX_DISPLAY_NAME_BYTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CertIssuer {
    /// Directly issued by `MeshRootKey` (Depth 0), verified by `payload.mesh_id`.
    Root,
    /// Issued by a Root-signed `Admin` node (Depth 1; sub-delegation strictly prohibited).
    DelegatedAdmin { issuer_node_id: NodeId },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodePlatform {
    MacOs,
    Windows,
    Linux,
    Ios,
    Android,
    Unknown,
}

impl NodePlatform {
    pub fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(target_os = "linux")]
        {
            Self::Linux
        }
        #[cfg(target_os = "ios")]
        {
            Self::Ios
        }
        #[cfg(target_os = "android")]
        {
            Self::Android
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux",
            target_os = "ios",
            target_os = "android"
        )))]
        {
            Self::Unknown
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertConstraints {
    #[serde(default)]
    pub allowed_target_roles: Vec<NodeRole>,
    #[serde(default)]
    pub max_lease_ttl_secs: Option<u32>,
    #[serde(default)]
    pub max_remote_disk_mb: Option<u64>,
}

/// Canonical certificate payload signed via `DOMAIN_SEP_NODE_CERT || postcard::to_stdvec(&payload)`.
/// Field order is frozen for protocol v2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeCertPayload {
    pub version: u16,
    pub cert_id: [u8; 16],
    pub mesh_id: MeshId,
    pub node_id: NodeId,
    pub enc_pubkey: [u8; 32],
    pub root_recovery_pubkey: [u8; 32],
    pub issuer: CertIssuer,
    pub role: NodeRole,
    pub platform: NodePlatform,
    pub display_name: String,
    pub granted_scopes: ScopeSet,
    pub issued_at: i64,
    pub expires_at: i64,
    pub epoch: u64,
    pub constraints: CertConstraints,
}

impl NodeCertPayload {
    pub fn canonical_signing_bytes(&self) -> MeshResult<Vec<u8>> {
        let body = postcard::to_stdvec(self)
            .map_err(|e| MeshError::Serialization(format!("postcard encode NodeCertPayload: {e}")))?;
        let mut out = Vec::with_capacity(DOMAIN_SEP_NODE_CERT.len() + body.len());
        out.extend_from_slice(DOMAIN_SEP_NODE_CERT);
        out.extend_from_slice(&body);
        Ok(out)
    }

    pub fn validate_basic(&self, now_secs: i64) -> MeshResult<()> {
        if self.version != NODE_CERT_VERSION {
            return Err(MeshError::CertInvalid(format!(
                "unsupported cert version {}",
                self.version
            )));
        }
        validate_display_name(&self.display_name)?;
        if self.expires_at <= self.issued_at {
            return Err(MeshError::CertInvalid(
                "expires_at must be strictly greater than issued_at".to_string(),
            ));
        }
        if self.issued_at > now_secs + MAX_CLOCK_SKEW_SECS {
            return Err(MeshError::CertNotYetValid {
                issued_at: self.issued_at,
                now: now_secs,
            });
        }
        if now_secs > self.expires_at + MAX_CLOCK_SKEW_SECS {
            return Err(MeshError::CertExpired {
                expires_at: self.expires_at,
                now: now_secs,
            });
        }
        // Hard role privilege ceiling (SuperNode/Mobile/Runner/Workstation guardrails)
        self.role.validate_scopes(self.granted_scopes)?;
        Ok(())
    }
}

pub fn validate_display_name(name: &str) -> MeshResult<()> {
    if name.is_empty() {
        return Err(MeshError::CertInvalid("display_name cannot be empty".to_string()));
    }
    if name.len() > MAX_DISPLAY_NAME_BYTES {
        return Err(MeshError::CertInvalid(format!(
            "display_name exceeds {MAX_DISPLAY_NAME_BYTES} bytes"
        )));
    }
    if name.chars().any(|c| c.is_control()) {
        return Err(MeshError::CertInvalid(
            "display_name must not contain control characters".to_string(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeCert {
    pub payload: NodeCertPayload,
    #[serde(with = "serde_helpers::bytes64")]
    pub signature: [u8; 64],
}

impl NodeCert {
    /// Signs a payload directly without business-rule checks (used internally and in adversarial tests).
    pub fn sign_raw(payload: NodeCertPayload, signing_key: &SigningKey) -> MeshResult<Self> {
        let msg = payload.canonical_signing_bytes()?;
        let signature = signing_key.sign(&msg).to_bytes();
        Ok(Self { payload, signature })
    }

    pub fn verify_signature(&self, verifying_key: &VerifyingKey) -> MeshResult<()> {
        let msg = self.payload.canonical_signing_bytes()?;
        let sig = Signature::from_bytes(&self.signature);
        verifying_key
            .verify_strict(&msg, &sig)
            .map_err(|e| MeshError::CertInvalid(format!("ed25519 strict verify failed: {e}")))
    }

    pub fn needs_renewal(&self, now_secs: i64) -> bool {
        now_secs >= self.payload.expires_at - RENEWAL_WINDOW_SECS
    }
}

/// Complete Depth <= 1 certificate bundle presented during mutual handshakes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertBundle {
    pub leaf: NodeCert,
    #[serde(default)]
    pub issuer_cert: Option<Box<NodeCert>>,
}

impl CertBundle {
    /// Issues a Depth-0 certificate signed directly by `MeshRootKey`.
    #[allow(clippy::too_many_arguments)]
    pub fn issue_by_root(
        root: &MeshRootKey,
        node_id: NodeId,
        enc_pubkey: [u8; 32],
        role: NodeRole,
        platform: NodePlatform,
        display_name: impl Into<String>,
        granted_scopes: ScopeSet,
        issued_at: i64,
        ttl_secs: i64,
        epoch: u64,
        constraints: CertConstraints,
    ) -> MeshResult<Self> {
        if ttl_secs <= 0 {
            return Err(MeshError::CertInvalid("ttl_secs must be positive".to_string()));
        }
        let display_name = display_name.into();
        validate_display_name(&display_name)?;
        role.validate_scopes(granted_scopes)?;

        let payload = NodeCertPayload {
            version: NODE_CERT_VERSION,
            cert_id: csprng_bytes::<16>(),
            mesh_id: root.mesh_id(),
            node_id,
            enc_pubkey,
            root_recovery_pubkey: root.recovery_pubkey(),
            issuer: CertIssuer::Root,
            role,
            platform,
            display_name,
            granted_scopes,
            issued_at,
            expires_at: issued_at.saturating_add(ttl_secs),
            epoch,
            constraints,
        };
        let leaf = NodeCert::sign_raw(payload, root.signing_key())?;
        Ok(Self {
            leaf,
            issuer_cert: None,
        })
    }

    /// Issues a Depth-1 leaf certificate signed by a Root-certified `Admin` node.
    ///
    /// Enforces:
    /// - Issuer MUST be Depth-0 (`CertIssuer::Root`), `NodeRole::Admin`, and hold `MeshScope::MeshAdmin`.
    /// - Leaf CANNOT be `NodeRole::Admin` and CANNOT hold `MeshScope::MeshAdmin` (Depth <= 1).
    /// - `granted_scopes` MUST be a subset of the issuer's scopes and satisfy `role.validate_scopes()`.
    /// - `expires_at <= admin.expires_at + 30d`.
    #[allow(clippy::too_many_arguments)]
    pub fn issue_by_admin(
        admin_bundle: &CertBundle,
        admin_signing_key: &SigningKey,
        node_id: NodeId,
        enc_pubkey: [u8; 32],
        role: NodeRole,
        platform: NodePlatform,
        display_name: impl Into<String>,
        granted_scopes: ScopeSet,
        issued_at: i64,
        ttl_secs: i64,
        epoch: u64,
        constraints: CertConstraints,
    ) -> MeshResult<Self> {
        let adm = &admin_bundle.leaf.payload;
        if adm.issuer != CertIssuer::Root || admin_bundle.issuer_cert.is_some() {
            return Err(MeshError::CertInvalid(
                "delegation depth > 1 forbidden: issuer must be a Root-signed Admin".to_string(),
            ));
        }
        if adm.role != NodeRole::Admin || !adm.granted_scopes.contains(MeshScope::MeshAdmin) {
            return Err(MeshError::ScopeForbidden(
                "issuer lacks Admin role or MeshAdmin scope".to_string(),
            ));
        }
        let signer_node_id = NodeId(admin_signing_key.verifying_key().to_bytes());
        if signer_node_id != adm.node_id {
            return Err(MeshError::CertInvalid(
                "admin_signing_key does not match admin_bundle node_id".to_string(),
            ));
        }
        if role == NodeRole::Admin || granted_scopes.contains(MeshScope::MeshAdmin) {
            return Err(MeshError::RolePrivilegeCeiling {
                role: role.as_str().to_string(),
                forbidden: "delegated admin cannot issue Admin role or MeshAdmin scope".to_string(),
            });
        }
        if !adm.constraints.allowed_target_roles.is_empty()
            && !adm.constraints.allowed_target_roles.contains(&role)
        {
            return Err(MeshError::RolePrivilegeCeiling {
                role: role.as_str().to_string(),
                forbidden: "target role disallowed by admin cert constraints".to_string(),
            });
        }
        if ttl_secs <= 0 {
            return Err(MeshError::CertInvalid("ttl_secs must be positive".to_string()));
        }
        let display_name = display_name.into();
        validate_display_name(&display_name)?;
        role.validate_scopes(granted_scopes)?;
        if !granted_scopes.is_subset_of(adm.granted_scopes) {
            return Err(MeshError::ScopeForbidden(format!(
                "scope escalation forbidden: requested {granted_scopes} not subset of admin {}",
                adm.granted_scopes
            )));
        }

        let expires_at = issued_at.saturating_add(ttl_secs);
        if expires_at > adm.expires_at.saturating_add(MAX_DELEGATED_OVERHANG_SECS) {
            return Err(MeshError::CertInvalid(
                "delegated leaf expires_at exceeds admin expires_at + 30d".to_string(),
            ));
        }

        let payload = NodeCertPayload {
            version: NODE_CERT_VERSION,
            cert_id: csprng_bytes::<16>(),
            mesh_id: adm.mesh_id,
            node_id,
            enc_pubkey,
            root_recovery_pubkey: adm.root_recovery_pubkey,
            issuer: CertIssuer::DelegatedAdmin {
                issuer_node_id: adm.node_id,
            },
            role,
            platform,
            display_name,
            granted_scopes,
            issued_at,
            expires_at,
            epoch,
            constraints,
        };
        let leaf = NodeCert::sign_raw(payload, admin_signing_key)?;
        Ok(Self {
            leaf,
            issuer_cert: Some(Box::new(admin_bundle.leaf.clone())),
        })
    }

    /// Deterministic verification procedure per Protocol Spec §2.3 (steps 1..6).
    pub fn verify(
        &self,
        expected_mesh_id: &MeshId,
        transport_peer_id: &NodeId,
        now_secs: i64,
        revocations: &RevocationSet,
    ) -> MeshResult<()> {
        let leaf = &self.leaf.payload;

        // Step 1: Version, display_name, validity window, and hard role ceiling
        leaf.validate_basic(now_secs)?;

        // Step 2: MeshId and transport peer NodeId anchor
        if leaf.mesh_id != *expected_mesh_id {
            return Err(MeshError::MeshIdMismatch);
        }
        if leaf.node_id != *transport_peer_id {
            return Err(MeshError::NodeIdMismatch);
        }

        // Step 5: Depth <= 1 delegation chain + strict Ed25519 signature verification
        let root_vk = expected_mesh_id.verifying_key()?;
        match leaf.issuer {
            CertIssuer::Root => {
                if self.issuer_cert.is_some() {
                    return Err(MeshError::CertInvalid(
                        "Root-issued leaf must not include issuer_cert".to_string(),
                    ));
                }
                self.leaf.verify_signature(&root_vk)?;
            }
            CertIssuer::DelegatedAdmin { issuer_node_id } => {
                let adm_cert = self.issuer_cert.as_deref().ok_or_else(|| {
                    MeshError::CertInvalid(
                        "DelegatedAdmin leaf missing issuer_cert".to_string(),
                    )
                })?;
                let adm = &adm_cert.payload;
                adm.validate_basic(now_secs)?;
                if adm.mesh_id != *expected_mesh_id {
                    return Err(MeshError::MeshIdMismatch);
                }
                if adm.node_id != issuer_node_id {
                    return Err(MeshError::CertInvalid(
                        "issuer_cert node_id mismatch".to_string(),
                    ));
                }
                if adm.issuer != CertIssuer::Root {
                    return Err(MeshError::CertInvalid(
                        "delegation depth > 1 rejected: issuer_cert is not Root-signed".to_string(),
                    ));
                }
                if adm.role != NodeRole::Admin || !adm.granted_scopes.contains(MeshScope::MeshAdmin)
                {
                    return Err(MeshError::CertInvalid(
                        "issuer_cert must have Admin role and MeshAdmin scope".to_string(),
                    ));
                }
                adm_cert.verify_signature(&root_vk)?;

                // No escalation / no sub-admin minting
                if leaf.role == NodeRole::Admin || leaf.granted_scopes.contains(MeshScope::MeshAdmin)
                {
                    return Err(MeshError::RolePrivilegeCeiling {
                        role: leaf.role.as_str().to_string(),
                        forbidden: "DelegatedAdmin cannot mint Admin or MeshAdmin".to_string(),
                    });
                }
                if !adm.constraints.allowed_target_roles.is_empty()
                    && !adm.constraints.allowed_target_roles.contains(&leaf.role)
                {
                    return Err(MeshError::RolePrivilegeCeiling {
                        role: leaf.role.as_str().to_string(),
                        forbidden: "leaf role forbidden by issuer constraints".to_string(),
                    });
                }
                if !leaf.granted_scopes.is_subset_of(adm.granted_scopes) {
                    return Err(MeshError::ScopeForbidden(
                        "leaf granted_scopes exceeds issuer admin granted_scopes".to_string(),
                    ));
                }
                if leaf.expires_at > adm.expires_at.saturating_add(MAX_DELEGATED_OVERHANG_SECS) {
                    return Err(MeshError::CertInvalid(
                        "leaf expires_at exceeds issuer expires_at + 30d".to_string(),
                    ));
                }
                if leaf.root_recovery_pubkey != adm.root_recovery_pubkey {
                    return Err(MeshError::CertInvalid(
                        "leaf root_recovery_pubkey disagrees with Root-signed issuer".to_string(),
                    ));
                }

                let adm_vk = issuer_node_id.verifying_key()?;
                self.leaf.verify_signature(&adm_vk)?;
            }
        }

        // Step 6: Direct & cascaded revocation checks
        if revocations.is_node_revoked(&leaf.node_id) {
            return Err(MeshError::NodeRevoked(format!(
                "node {} is directly revoked",
                leaf.node_id.short_id()
            )));
        }
        if let CertIssuer::DelegatedAdmin { issuer_node_id } = leaf.issuer {
            if revocations.is_issuer_cascaded(&issuer_node_id) {
                return Err(MeshError::NodeRevoked(format!(
                    "issuer admin {} was cascade-revoked",
                    issuer_node_id.short_id()
                )));
            }
        }

        Ok(())
    }

    pub fn node_id(&self) -> NodeId {
        self.leaf.payload.node_id
    }

    pub fn mesh_id(&self) -> MeshId {
        self.leaf.payload.mesh_id
    }

    pub fn role(&self) -> NodeRole {
        self.leaf.payload.role
    }

    pub fn scopes(&self) -> ScopeSet {
        self.leaf.payload.granted_scopes
    }

    pub fn enc_pubkey(&self) -> [u8; 32] {
        self.leaf.payload.enc_pubkey
    }

    pub fn root_recovery_pubkey(&self) -> [u8; 32] {
        self.leaf.payload.root_recovery_pubkey
    }

    pub fn display_name(&self) -> &str {
        &self.leaf.payload.display_name
    }

    pub fn needs_renewal(&self, now_secs: i64) -> bool {
        self.leaf.needs_renewal(now_secs)
    }
}

/// Auto-renewal request sent within the final 14 days of a certificate's TTL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertRenewRequest {
    pub current_bundle: CertBundle,
    pub nonce: [u8; 32],
    #[serde(with = "serde_helpers::bytes64")]
    pub pop_sig: [u8; 64],
}

impl CertRenewRequest {
    pub fn create(current_bundle: CertBundle, device_signing_key: &SigningKey) -> Self {
        let nonce = csprng_bytes::<32>();
        let msg = Self::pop_message(&current_bundle.leaf.payload.cert_id, &nonce);
        let pop_sig = device_signing_key.sign(&msg).to_bytes();
        Self {
            current_bundle,
            nonce,
            pop_sig,
        }
    }

    pub fn verify_pop(&self) -> MeshResult<()> {
        let vk = self.current_bundle.node_id().verifying_key()?;
        let msg = Self::pop_message(&self.current_bundle.leaf.payload.cert_id, &self.nonce);
        let sig = Signature::from_bytes(&self.pop_sig);
        vk.verify_strict(&msg, &sig)
            .map_err(|e| MeshError::CertInvalid(format!("renewal PoP invalid: {e}")))
    }

    fn pop_message(cert_id: &[u8; 16], nonce: &[u8; 32]) -> Vec<u8> {
        let mut msg = Vec::with_capacity(DOMAIN_SEP_CERT_RENEW_POP.len() + 16 + 32);
        msg.extend_from_slice(DOMAIN_SEP_CERT_RENEW_POP);
        msg.extend_from_slice(cert_id);
        msg.extend_from_slice(nonce);
        msg
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertRenewResponse {
    pub ok: bool,
    #[serde(default)]
    pub renewed_bundle: Option<CertBundle>,
    #[serde(default)]
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::DeviceKeypair;

    #[test]
    fn root_and_delegated_admin_chain_verifies_offline() {
        let (root, _) = MeshRootKey::generate("").unwrap();
        let now = 1_750_000_000;
        let rev = RevocationSet::new();

        let kp_a = DeviceKeypair::generate();
        let kp_b = DeviceKeypair::generate();

        let cert_a = CertBundle::issue_by_root(
            &root,
            kp_a.node_id(),
            kp_a.enc_pubkey(),
            NodeRole::Admin,
            NodePlatform::MacOs,
            "PCa-MacBook",
            NodeRole::Admin.default_scopes(),
            now,
            90 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        let cert_b = CertBundle::issue_by_admin(
            &cert_a,
            &kp_a.signing_key(),
            kp_b.node_id(),
            kp_b.enc_pubkey(),
            NodeRole::Workstation,
            NodePlatform::Windows,
            "PCb-Win",
            NodeRole::Workstation.default_scopes(),
            now,
            90 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        cert_a
            .verify(&root.mesh_id(), &kp_a.node_id(), now + 10, &rev)
            .unwrap();
        cert_b
            .verify(&root.mesh_id(), &kp_b.node_id(), now + 10, &rev)
            .unwrap();

        // Wrong transport peer id is rejected
        assert!(matches!(
            cert_b.verify(&root.mesh_id(), &kp_a.node_id(), now + 10, &rev),
            Err(MeshError::NodeIdMismatch)
        ));

        // Expired cert is rejected
        assert!(matches!(
            cert_b.verify(&root.mesh_id(), &kp_b.node_id(), now + 91 * 86_400, &rev),
            Err(MeshError::CertExpired { .. })
        ));
    }

    #[test]
    fn forged_supernode_with_forbidden_scopes_rejected_at_verify() {
        let (root, _) = MeshRootKey::generate("").unwrap();
        let now = 1_750_000_000;
        let rev = RevocationSet::new();
        let kp_sup = DeviceKeypair::generate();

        for forbidden in [
            MeshScope::MeshAdmin,
            MeshScope::Approve,
            MeshScope::DesktopView,
            MeshScope::DesktopControl,
        ] {
            // Issuing through API must fail
            assert!(matches!(
                CertBundle::issue_by_root(
                    &root,
                    kp_sup.node_id(),
                    kp_sup.enc_pubkey(),
                    NodeRole::SuperNode,
                    NodePlatform::Linux,
                    "SG-VPS",
                    NodeRole::SuperNode.default_scopes().with(forbidden),
                    now,
                    30 * 86_400,
                    1,
                    CertConstraints::default(),
                ),
                Err(MeshError::RolePrivilegeCeiling { .. })
            ));

            // Even a raw cert genuinely signed by MeshRootKey must fail verification!
            let forged_payload = NodeCertPayload {
                version: NODE_CERT_VERSION,
                cert_id: csprng_bytes::<16>(),
                mesh_id: root.mesh_id(),
                node_id: kp_sup.node_id(),
                enc_pubkey: kp_sup.enc_pubkey(),
                root_recovery_pubkey: root.recovery_pubkey(),
                issuer: CertIssuer::Root,
                role: NodeRole::SuperNode,
                platform: NodePlatform::Linux,
                display_name: "SG-VPS".to_string(),
                granted_scopes: NodeRole::SuperNode.default_scopes().with(forbidden),
                issued_at: now,
                expires_at: now + 30 * 86_400,
                epoch: 1,
                constraints: CertConstraints::default(),
            };
            let forged_bundle = CertBundle {
                leaf: NodeCert::sign_raw(forged_payload, root.signing_key()).unwrap(),
                issuer_cert: None,
            };
            assert!(matches!(
                forged_bundle.verify(&root.mesh_id(), &kp_sup.node_id(), now + 1, &rev),
                Err(MeshError::RolePrivilegeCeiling { .. })
            ));
        }
    }

    #[test]
    fn depth_gt_1_and_scope_escalation_rejected() {
        let (root, _) = MeshRootKey::generate("").unwrap();
        let now = 1_750_000_000;
        let kp_a = DeviceKeypair::generate();
        let kp_b = DeviceKeypair::generate();
        let kp_c = DeviceKeypair::generate();

        // Admin A with limited scopes (no Exec)
        let cert_a = CertBundle::issue_by_root(
            &root,
            kp_a.node_id(),
            kp_a.enc_pubkey(),
            NodeRole::Admin,
            NodePlatform::MacOs,
            "AdminA",
            ScopeSet::from_scopes(&[MeshScope::Read, MeshScope::Interact, MeshScope::MeshAdmin]),
            now,
            90 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        // Trying to grant Exec (not held by AdminA) fails
        assert!(matches!(
            CertBundle::issue_by_admin(
                &cert_a,
                &kp_a.signing_key(),
                kp_b.node_id(),
                kp_b.enc_pubkey(),
                NodeRole::Workstation,
                NodePlatform::Windows,
                "PCb",
                ScopeSet::from_scopes(&[MeshScope::Read, MeshScope::Exec]),
                now,
                30 * 86_400,
                1,
                CertConstraints::default(),
            ),
            Err(MeshError::ScopeForbidden(_))
        ));

        // Issuing valid leaf B
        let cert_b = CertBundle::issue_by_admin(
            &cert_a,
            &kp_a.signing_key(),
            kp_b.node_id(),
            kp_b.enc_pubkey(),
            NodeRole::Workstation,
            NodePlatform::Windows,
            "PCb",
            ScopeSet::from_scopes(&[MeshScope::Read, MeshScope::Interact]),
            now,
            30 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        // Leaf B cannot sub-delegate to C (Depth > 1)
        assert!(CertBundle::issue_by_admin(
            &cert_b,
            &kp_b.signing_key(),
            kp_c.node_id(),
            kp_c.enc_pubkey(),
            NodeRole::Mobile,
            NodePlatform::Ios,
            "iPhone",
            ScopeSet::from_scope(MeshScope::Read),
            now,
            30 * 86_400,
            1,
            CertConstraints::default(),
        )
        .is_err());
    }
}
