use crate::cert::{CertBundle, CertIssuer, NodeCert, MAX_CLOCK_SKEW_SECS};
use crate::error::{MeshError, MeshResult};
use crate::identity::{Blake3Hash, MeshId, MeshRootKey, NodeId};
use crate::scope::{MeshScope, NodeRole};
use crate::serde_helpers;
use ed25519_dalek::{Signature, Signer, SigningKey};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub const REVOCATION_VERSION: u16 = 2;
pub const DOMAIN_SEP_REVOCATION: &[u8] = b"keel.mesh.v2.revocation\0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevocationReason {
    Compromised,
    LostOrStolen,
    Retired,
    ScopeDowngrade,
    AdminRemoved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevocationPayload {
    pub version: u16,
    pub mesh_id: MeshId,
    pub revocation_epoch: u64,
    pub target_node_id: NodeId,
    pub target_cert_expires_at: i64,
    pub revoked_at: i64,
    pub reason: RevocationReason,
    /// When `target_node_id` is a DelegatedAdmin and `cascade_issued_certs == true`,
    /// every Leaf cert issued by that Admin is atomically invalidated across the Mesh.
    pub cascade_issued_certs: bool,
    pub issuer: CertIssuer,
}

impl RevocationPayload {
    pub fn canonical_signing_bytes(&self) -> MeshResult<Vec<u8>> {
        let body = postcard::to_stdvec(self).map_err(|e| {
            MeshError::Serialization(format!("postcard encode RevocationPayload: {e}"))
        })?;
        let mut out = Vec::with_capacity(DOMAIN_SEP_REVOCATION.len() + body.len());
        out.extend_from_slice(DOMAIN_SEP_REVOCATION);
        out.extend_from_slice(&body);
        Ok(out)
    }
}

/// Signed revocation artifact propagated via Gossip, AuthHello Pre-Auth Delta Sync, and SyncMailbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevocationBundle {
    pub payload: RevocationPayload,
    #[serde(with = "serde_helpers::bytes64")]
    pub signature: [u8; 64],
    #[serde(default)]
    pub issuer_cert: Option<NodeCert>,
}

impl RevocationBundle {
    /// Deterministic G-Set primary key: `BLAKE3(DOMAIN_SEP_REVOCATION || postcard(payload) || signature)`.
    pub fn record_hash(&self) -> MeshResult<Blake3Hash> {
        let mut bytes = self.payload.canonical_signing_bytes()?;
        bytes.extend_from_slice(&self.signature);
        Ok(Blake3Hash::of(&bytes))
    }

    /// Issues a Root-signed revocation (can revoke any node including `Admin`, with optional cascade).
    #[allow(clippy::too_many_arguments)]
    pub fn issue_by_root(
        root: &MeshRootKey,
        revocation_epoch: u64,
        target_node_id: NodeId,
        target_cert_expires_at: i64,
        revoked_at: i64,
        reason: RevocationReason,
        cascade_issued_certs: bool,
    ) -> MeshResult<Self> {
        let payload = RevocationPayload {
            version: REVOCATION_VERSION,
            mesh_id: root.mesh_id(),
            revocation_epoch,
            target_node_id,
            target_cert_expires_at,
            revoked_at,
            reason,
            cascade_issued_certs,
            issuer: CertIssuer::Root,
        };
        let msg = payload.canonical_signing_bytes()?;
        let signature = root.sign(&msg);
        Ok(Self {
            payload,
            signature,
            issuer_cert: None,
        })
    }

    /// Issues a DelegatedAdmin-signed revocation (may revoke non-Admin nodes or self-revoke).
    #[allow(clippy::too_many_arguments)]
    pub fn issue_by_admin(
        admin_bundle: &CertBundle,
        admin_signing_key: &SigningKey,
        revocation_epoch: u64,
        target_node_id: NodeId,
        target_role: Option<NodeRole>,
        target_cert_expires_at: i64,
        revoked_at: i64,
        reason: RevocationReason,
        cascade_issued_certs: bool,
    ) -> MeshResult<Self> {
        let adm = &admin_bundle.leaf.payload;
        if adm.issuer != CertIssuer::Root || adm.role != NodeRole::Admin {
            return Err(MeshError::RevocationInvalid(
                "issuer must be a Root-signed Admin".to_string(),
            ));
        }
        if !adm.granted_scopes.contains(MeshScope::MeshAdmin) {
            return Err(MeshError::ScopeForbidden(
                "issuer lacks MeshAdmin scope".to_string(),
            ));
        }
        if NodeId(admin_signing_key.verifying_key().to_bytes()) != adm.node_id {
            return Err(MeshError::RevocationInvalid(
                "admin signing key does not match admin cert".to_string(),
            ));
        }
        let is_self = target_node_id == adm.node_id;
        if !is_self && matches!(target_role, Some(NodeRole::Admin)) {
            return Err(MeshError::ScopeForbidden(
                "DelegatedAdmin cannot revoke another Admin; use MeshRootKey".to_string(),
            ));
        }
        if !is_self && cascade_issued_certs {
            return Err(MeshError::ScopeForbidden(
                "DelegatedAdmin cannot issue cascade revocation for another node".to_string(),
            ));
        }
        let payload = RevocationPayload {
            version: REVOCATION_VERSION,
            mesh_id: adm.mesh_id,
            revocation_epoch,
            target_node_id,
            target_cert_expires_at,
            revoked_at,
            reason,
            cascade_issued_certs,
            issuer: CertIssuer::DelegatedAdmin {
                issuer_node_id: adm.node_id,
            },
        };
        let msg = payload.canonical_signing_bytes()?;
        let signature = admin_signing_key.sign(&msg).to_bytes();
        Ok(Self {
            payload,
            signature,
            issuer_cert: Some(admin_bundle.leaf.clone()),
        })
    }

    /// Cryptographically verifies the revocation bundle against `expected_mesh_id`.
    pub fn verify(&self, expected_mesh_id: &MeshId, now_secs: i64) -> MeshResult<()> {
        if self.payload.version != REVOCATION_VERSION {
            return Err(MeshError::RevocationInvalid(format!(
                "unsupported revocation version {}",
                self.payload.version
            )));
        }
        if self.payload.mesh_id != *expected_mesh_id {
            return Err(MeshError::MeshIdMismatch);
        }
        if self.payload.revoked_at > now_secs + MAX_CLOCK_SKEW_SECS {
            return Err(MeshError::RevocationInvalid(
                "revoked_at is too far in the future".to_string(),
            ));
        }

        let msg = self.payload.canonical_signing_bytes()?;
        let sig = Signature::from_bytes(&self.signature);
        let root_vk = expected_mesh_id.verifying_key()?;

        match self.payload.issuer {
            CertIssuer::Root => {
                if self.issuer_cert.is_some() {
                    return Err(MeshError::RevocationInvalid(
                        "Root revocation must not attach issuer_cert".to_string(),
                    ));
                }
                root_vk.verify_strict(&msg, &sig).map_err(|e| {
                    MeshError::RevocationInvalid(format!("Root revocation sig invalid: {e}"))
                })?;
            }
            CertIssuer::DelegatedAdmin { issuer_node_id } => {
                let adm_cert = self.issuer_cert.as_ref().ok_or_else(|| {
                    MeshError::RevocationInvalid(
                        "DelegatedAdmin revocation missing issuer_cert".to_string(),
                    )
                })?;
                let adm = &adm_cert.payload;
                if adm.mesh_id != *expected_mesh_id || adm.node_id != issuer_node_id {
                    return Err(MeshError::RevocationInvalid(
                        "issuer_cert mesh_id or node_id mismatch".to_string(),
                    ));
                }
                if adm.issuer != CertIssuer::Root
                    || adm.role != NodeRole::Admin
                    || !adm.granted_scopes.contains(MeshScope::MeshAdmin)
                {
                    return Err(MeshError::RevocationInvalid(
                        "issuer_cert is not a Root-signed Admin with MeshAdmin".to_string(),
                    ));
                }
                // Check issuer_cert was valid at the moment of revocation
                adm.validate_basic(self.payload.revoked_at)?;
                adm_cert.verify_signature(&root_vk)?;

                let is_self = self.payload.target_node_id == issuer_node_id;
                if !is_self && self.payload.cascade_issued_certs {
                    return Err(MeshError::RevocationInvalid(
                        "DelegatedAdmin cannot cascade-revoke another node".to_string(),
                    ));
                }

                let adm_vk = issuer_node_id.verifying_key()?;
                adm_vk.verify_strict(&msg, &sig).map_err(|e| {
                    MeshError::RevocationInvalid(format!(
                        "DelegatedAdmin revocation sig invalid: {e}"
                    ))
                })?;
            }
        }
        Ok(())
    }

    pub fn into_record(self) -> MeshResult<RevocationRecord> {
        let record_hash = self.record_hash()?;
        Ok(RevocationRecord {
            record_hash,
            bundle: self,
        })
    }
}

/// Verified G-Set CRDT revocation entry keyed by BLAKE3 `record_hash`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevocationRecord {
    pub record_hash: Blake3Hash,
    pub bundle: RevocationBundle,
}

/// Grow-only CRDT set of cryptographically verified revocations, immune to concurrent epoch clobbering.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevocationSet {
    records: BTreeMap<Blake3Hash, RevocationRecord>,
}

impl RevocationSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Verifies and inserts a `RevocationBundle`. Returns `Ok(true)` if newly added, `Ok(false)` if already present.
    pub fn merge_bundle(
        &mut self,
        bundle: RevocationBundle,
        expected_mesh_id: &MeshId,
        now_secs: i64,
    ) -> MeshResult<bool> {
        bundle.verify(expected_mesh_id, now_secs)?;
        let record = bundle.into_record()?;
        if self.records.contains_key(&record.record_hash) {
            return Ok(false);
        }
        self.records.insert(record.record_hash, record);
        Ok(true)
    }

    /// Verifies and merges a batch of bundles, returning newly inserted records.
    pub fn merge_bundles(
        &mut self,
        bundles: impl IntoIterator<Item = RevocationBundle>,
        expected_mesh_id: &MeshId,
        now_secs: i64,
    ) -> MeshResult<Vec<RevocationRecord>> {
        let mut inserted = Vec::new();
        for bundle in bundles {
            bundle.verify(expected_mesh_id, now_secs)?;
            let record = bundle.into_record()?;
            if let std::collections::btree_map::Entry::Vacant(slot) =
                self.records.entry(record.record_hash)
            {
                slot.insert(record.clone());
                inserted.push(record);
            }
        }
        Ok(inserted)
    }

    /// Effective monotonic revocation epoch (`max` across all records, or `1` if empty).
    pub fn effective_epoch(&self) -> u64 {
        self.records
            .values()
            .map(|r| r.bundle.payload.revocation_epoch)
            .max()
            .unwrap_or(1)
    }

    /// Deterministic BLAKE3 digest over sorted `record_hash` keys (used in `AuthHello` and Gossip).
    pub fn digest(&self) -> Blake3Hash {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"keel.mesh.v2.revset.digest\0");
        for hash in self.records.keys() {
            hasher.update(hash.as_bytes());
        }
        Blake3Hash(*hasher.finalize().as_bytes())
    }

    /// True if `node_id` is directly named by any valid revocation record.
    pub fn is_node_revoked(&self, node_id: &NodeId) -> bool {
        self.records
            .values()
            .any(|r| r.bundle.payload.target_node_id == *node_id)
    }

    /// True if `issuer_node_id` has a revocation with `cascade_issued_certs == true`.
    pub fn is_issuer_cascaded(&self, issuer_node_id: &NodeId) -> bool {
        self.records.values().any(|r| {
            r.bundle.payload.target_node_id == *issuer_node_id
                && r.bundle.payload.cascade_issued_certs
        })
    }

    /// Checks both direct revocation AND cascade revocation of the leaf's issuing Admin.
    pub fn is_cert_bundle_revoked(&self, bundle: &CertBundle) -> bool {
        if self.is_node_revoked(&bundle.leaf.payload.node_id) {
            return true;
        }
        if let CertIssuer::DelegatedAdmin { issuer_node_id } = bundle.leaf.payload.issuer {
            if self.is_issuer_cascaded(&issuer_node_id) {
                return true;
            }
        }
        false
    }

    pub fn all_hashes(&self) -> Vec<Blake3Hash> {
        self.records.keys().copied().collect()
    }

    pub fn all_bundles(&self) -> Vec<RevocationBundle> {
        self.records.values().map(|r| r.bundle.clone()).collect()
    }

    /// Returns bundles present in `self` whose hashes are not in `known_hashes`.
    pub fn missing_for_peer(&self, known_hashes: &[Blake3Hash]) -> Vec<RevocationBundle> {
        let known: HashSet<Blake3Hash> = known_hashes.iter().copied().collect();
        self.records
            .iter()
            .filter(|(h, _)| !known.contains(h))
            .map(|(_, r)| r.bundle.clone())
            .collect()
    }

    pub fn iter(&self) -> impl Iterator<Item = &RevocationRecord> {
        self.records.values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cert::{CertConstraints, NodePlatform};
    use crate::identity::DeviceKeypair;

    #[test]
    fn concurrent_same_epoch_revocations_merge_losslessly_and_cascade() {
        let (root, _) = MeshRootKey::generate("").unwrap();
        let now = 1_750_000_000;

        let kp_adm1 = DeviceKeypair::generate();
        let kp_adm2 = DeviceKeypair::generate();
        let kp_leaf1 = DeviceKeypair::generate();
        let kp_leaf2 = DeviceKeypair::generate();

        let adm1 = CertBundle::issue_by_root(
            &root,
            kp_adm1.node_id(),
            kp_adm1.enc_pubkey(),
            NodeRole::Admin,
            NodePlatform::MacOs,
            "Admin1",
            NodeRole::Admin.default_scopes(),
            now,
            90 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();
        let adm2 = CertBundle::issue_by_root(
            &root,
            kp_adm2.node_id(),
            kp_adm2.enc_pubkey(),
            NodeRole::Admin,
            NodePlatform::Linux,
            "Admin2",
            NodeRole::Admin.default_scopes(),
            now,
            90 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        let leaf1 = CertBundle::issue_by_admin(
            &adm1,
            &kp_adm1.signing_key(),
            kp_leaf1.node_id(),
            kp_leaf1.enc_pubkey(),
            NodeRole::Workstation,
            NodePlatform::Windows,
            "Leaf1",
            NodeRole::Workstation.default_scopes(),
            now,
            30 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();
        let leaf2 = CertBundle::issue_by_admin(
            &adm2,
            &kp_adm2.signing_key(),
            kp_leaf2.node_id(),
            kp_leaf2.enc_pubkey(),
            NodeRole::Mobile,
            NodePlatform::Ios,
            "Leaf2",
            NodeRole::Mobile.default_scopes(),
            now,
            30 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        // Two offline admins concurrently revoke two different targets at the SAME epoch=2
        let r1 = RevocationBundle::issue_by_admin(
            &adm1,
            &kp_adm1.signing_key(),
            2,
            kp_leaf2.node_id(),
            Some(NodeRole::Mobile),
            now + 30 * 86_400,
            now + 5,
            RevocationReason::LostOrStolen,
            false,
        )
        .unwrap();

        let r2 = RevocationBundle::issue_by_root(
            &root,
            2,
            kp_adm1.node_id(),
            now + 90 * 86_400,
            now + 6,
            RevocationReason::AdminRemoved,
            true, // cascade!
        )
        .unwrap();

        let mut set_a = RevocationSet::new();
        set_a.merge_bundle(r1.clone(), &root.mesh_id(), now + 10).unwrap();
        set_a.merge_bundle(r2.clone(), &root.mesh_id(), now + 10).unwrap();

        let mut set_b = RevocationSet::new();
        set_b.merge_bundle(r2, &root.mesh_id(), now + 10).unwrap();
        set_b.merge_bundle(r1, &root.mesh_id(), now + 10).unwrap();

        // Commutative G-Set CRDT: identical digest regardless of arrival order!
        assert_eq!(set_a.digest(), set_b.digest());
        assert_eq!(set_a.len(), 2);
        assert!(set_a.is_node_revoked(&kp_leaf2.node_id()));
        assert!(set_a.is_cert_bundle_revoked(&leaf2));

        // Leaf1 was NOT directly revoked, but its issuing Admin1 was cascade-revoked!
        assert!(!set_a.is_node_revoked(&kp_leaf1.node_id()));
        assert!(set_a.is_cert_bundle_revoked(&leaf1));
        assert!(matches!(
            leaf1.verify(&root.mesh_id(), &kp_leaf1.node_id(), now + 10, &set_a),
            Err(MeshError::NodeRevoked(_))
        ));
    }
}
