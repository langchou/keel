use crate::cert::{CertBundle, CertIssuer, NodeCert, MAX_CLOCK_SKEW_SECS};
use crate::error::{MeshError, MeshResult};
use crate::identity::{
    csprng_bytes, Blake3Hash, MeshId, MeshRootKey, NodeId, CTX_DATA_KEY_WRAP,
};
use crate::revocation::RevocationSet;
use crate::scope::{MeshScope, NodeRole};
use crate::serde_helpers;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ed25519_dalek::{Signature, Signer, SigningKey};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use subtle::ConstantTimeEq;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::Zeroizing;

pub const KEY_ROTATION_VERSION: u16 = 2;
pub const DOMAIN_SEP_KEY_ROTATION: &[u8] = b"keel.mesh.v2.key_rotation\0";
pub const CTX_DATA_KEY_ID: &str = "keel.mesh.v2.dkid";
/// Sentinel `recipient_node_id` (`[0u8; 32]`) denoting the disaster-recovery copy wrapped for `RootRecoveryEncPubKey`.
pub const ROOT_RECOVERY_RECIPIENT_ID: NodeId = NodeId::ZERO;

const XNONCE_LEN: usize = 24;

pub fn compute_data_key_id(raw_key: &[u8; 32]) -> [u8; 16] {
    let full = blake3::derive_key(CTX_DATA_KEY_ID, raw_key);
    let mut id = [0u8; 16];
    id.copy_from_slice(&full[..16]);
    id
}

/// Rotatable 256-bit symmetric `DataEpochKey` used for E2EE `SyncMailbox` batches and blobs.
#[derive(Clone)]
pub struct DataEpochKey {
    pub epoch: u64,
    pub key_id: [u8; 16],
    key: Zeroizing<[u8; 32]>,
}

impl std::fmt::Debug for DataEpochKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataEpochKey")
            .field("epoch", &self.epoch)
            .field("key_id", &hex::encode(self.key_id))
            .finish_non_exhaustive()
    }
}

impl DataEpochKey {
    pub fn generate(epoch: u64) -> Self {
        let raw = Zeroizing::new(csprng_bytes::<32>());
        Self::from_raw(epoch, *raw)
    }

    pub fn from_raw(epoch: u64, raw: [u8; 32]) -> Self {
        let key_id = compute_data_key_id(&raw);
        Self {
            epoch,
            key_id,
            key: Zeroizing::new(raw),
        }
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.key
    }

    /// Encrypts `plaintext` with `XChaCha20-Poly1305` and AAD binding, returning `nonce(24B) || ciphertext || tag(16B)`.
    pub fn encrypt(&self, plaintext: &[u8], aad: &[u8]) -> MeshResult<Vec<u8>> {
        let cipher = XChaCha20Poly1305::new((&*self.key).into());
        let nonce_bytes = csprng_bytes::<XNONCE_LEN>();
        let nonce = XNonce::from_slice(&nonce_bytes);
        let ct = cipher
            .encrypt(nonce, Payload { msg: plaintext, aad })
            .map_err(|e| MeshError::Crypto(format!("XChaCha20-Poly1305 encrypt failed: {e}")))?;
        let mut out = Vec::with_capacity(XNONCE_LEN + ct.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    /// Decrypts `nonce(24B) || ciphertext || tag(16B)` with `XChaCha20-Poly1305` and AAD binding.
    pub fn decrypt(&self, blob: &[u8], aad: &[u8]) -> MeshResult<Vec<u8>> {
        if blob.len() < XNONCE_LEN + 16 {
            return Err(MeshError::Crypto("ciphertext too short".to_string()));
        }
        let cipher = XChaCha20Poly1305::new((&*self.key).into());
        let nonce = XNonce::from_slice(&blob[..XNONCE_LEN]);
        cipher
            .decrypt(
                nonce,
                Payload {
                    msg: &blob[XNONCE_LEN..],
                    aad,
                },
            )
            .map_err(|_| MeshError::Crypto("XChaCha20-Poly1305 authentication failed".to_string()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecipientKey {
    pub node_id: NodeId,
    pub enc_pubkey: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WrappedEpochKey {
    /// Target `NodeId`, or `NodeId::ZERO` (`[0u8; 32]`) for the `RootRecoveryEncPubKey` copy.
    pub recipient_node_id: NodeId,
    /// Ephemeral X25519 public key generated for this wrapped envelope.
    pub ephemeral_pubkey: [u8; 32],
    /// `nonce(24B) || XChaCha20-Poly1305(raw_data_key)(32B) || tag(16B)` = 72 bytes.
    pub wrapped_ciphertext: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyRotationPayload {
    pub version: u16,
    pub mesh_id: MeshId,
    pub revocation_epoch: u64,
    pub data_key_id: [u8; 16],
    pub issued_at: i64,
    pub issuer: CertIssuer,
    pub wrapped_keys: Vec<WrappedEpochKey>,
}

impl KeyRotationPayload {
    pub fn canonical_signing_bytes(&self) -> MeshResult<Vec<u8>> {
        let body = postcard::to_stdvec(self).map_err(|e| {
            MeshError::Serialization(format!("postcard encode KeyRotationPayload: {e}"))
        })?;
        let mut out = Vec::with_capacity(DOMAIN_SEP_KEY_ROTATION.len() + body.len());
        out.extend_from_slice(DOMAIN_SEP_KEY_ROTATION);
        out.extend_from_slice(&body);
        Ok(out)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyRotationBundle {
    pub payload: KeyRotationPayload,
    #[serde(with = "serde_helpers::bytes64")]
    pub signature: [u8; 64],
    #[serde(default)]
    pub issuer_cert: Option<NodeCert>,
}

fn derive_wrap_key(
    shared_secret: &[u8; 32],
    mesh_id: &MeshId,
    epoch: u64,
    recipient_node_id: &NodeId,
) -> Zeroizing<[u8; 32]> {
    let mut material = Zeroizing::new(Vec::with_capacity(32 + 32 + 8 + 32));
    material.extend_from_slice(shared_secret);
    material.extend_from_slice(mesh_id.as_bytes());
    material.extend_from_slice(&epoch.to_le_bytes());
    material.extend_from_slice(recipient_node_id.as_bytes());
    Zeroizing::new(blake3::derive_key(CTX_DATA_KEY_WRAP, &material))
}

fn wrap_aad(
    mesh_id: &MeshId,
    epoch: u64,
    data_key_id: &[u8; 16],
    recipient_node_id: &NodeId,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(32 + 8 + 16 + 32);
    aad.extend_from_slice(mesh_id.as_bytes());
    aad.extend_from_slice(&epoch.to_le_bytes());
    aad.extend_from_slice(data_key_id);
    aad.extend_from_slice(recipient_node_id.as_bytes());
    aad
}

fn wrap_key_for_recipient(
    data_key: &DataEpochKey,
    mesh_id: &MeshId,
    epoch: u64,
    recipient_node_id: NodeId,
    recipient_enc_pubkey: [u8; 32],
) -> MeshResult<WrappedEpochKey> {
    let eph_raw = Zeroizing::new(csprng_bytes::<32>());
    let eph_secret = X25519StaticSecret::from(*eph_raw);
    let eph_pubkey = X25519PublicKey::from(&eph_secret).to_bytes();

    let recipient_pub = X25519PublicKey::from(recipient_enc_pubkey);
    let shared = Zeroizing::new(eph_secret.diffie_hellman(&recipient_pub).to_bytes());
    if shared.iter().all(|&b| b == 0) {
        return Err(MeshError::KeyRotation(
            "degenerate all-zero X25519 shared secret".to_string(),
        ));
    }

    let k_wrap = derive_wrap_key(&shared, mesh_id, epoch, &recipient_node_id);
    let aad = wrap_aad(mesh_id, epoch, &data_key.key_id, &recipient_node_id);
    let cipher = XChaCha20Poly1305::new((&*k_wrap).into());
    let nonce_bytes = csprng_bytes::<XNONCE_LEN>();
    let nonce = XNonce::from_slice(&nonce_bytes);
    let ct = cipher
        .encrypt(
            nonce,
            Payload {
                msg: data_key.as_bytes(),
                aad: &aad,
            },
        )
        .map_err(|e| MeshError::KeyRotation(format!("wrap encrypt failed: {e}")))?;

    let mut wrapped_ciphertext = Vec::with_capacity(XNONCE_LEN + ct.len());
    wrapped_ciphertext.extend_from_slice(&nonce_bytes);
    wrapped_ciphertext.extend_from_slice(&ct);

    Ok(WrappedEpochKey {
        recipient_node_id,
        ephemeral_pubkey: eph_pubkey,
        wrapped_ciphertext,
    })
}

fn unwrap_key_entry(
    entry: &WrappedEpochKey,
    mesh_id: &MeshId,
    epoch: u64,
    expected_data_key_id: &[u8; 16],
    recipient_secret: &X25519StaticSecret,
) -> MeshResult<DataEpochKey> {
    if entry.wrapped_ciphertext.len() < XNONCE_LEN + 32 + 16 {
        return Err(MeshError::KeyRotation(
            "wrapped key ciphertext too short".to_string(),
        ));
    }
    let eph_pub = X25519PublicKey::from(entry.ephemeral_pubkey);
    let shared = Zeroizing::new(recipient_secret.diffie_hellman(&eph_pub).to_bytes());
    if shared.iter().all(|&b| b == 0) {
        return Err(MeshError::KeyRotation(
            "degenerate all-zero X25519 shared secret".to_string(),
        ));
    }

    let k_wrap = derive_wrap_key(&shared, mesh_id, epoch, &entry.recipient_node_id);
    let aad = wrap_aad(mesh_id, epoch, expected_data_key_id, &entry.recipient_node_id);
    let cipher = XChaCha20Poly1305::new((&*k_wrap).into());
    let nonce = XNonce::from_slice(&entry.wrapped_ciphertext[..XNONCE_LEN]);
    let raw_vec = Zeroizing::new(
        cipher
            .decrypt(
                nonce,
                Payload {
                    msg: &entry.wrapped_ciphertext[XNONCE_LEN..],
                    aad: &aad,
                },
            )
            .map_err(|_| MeshError::KeyRotation("failed to unwrap DataEpochKey".to_string()))?,
    );
    if raw_vec.len() != 32 {
        return Err(MeshError::KeyRotation(
            "unwrapped DataEpochKey is not 32 bytes".to_string(),
        ));
    }
    let mut raw = Zeroizing::new([0u8; 32]);
    raw.copy_from_slice(&raw_vec);

    let actual_id = compute_data_key_id(&raw);
    if !bool::from(actual_id.ct_eq(expected_data_key_id)) {
        return Err(MeshError::KeyRotation(
            "unwrapped DataEpochKey id mismatch".to_string(),
        ));
    }
    Ok(DataEpochKey::from_raw(epoch, *raw))
}

impl KeyRotationBundle {
    pub fn bundle_hash(&self) -> MeshResult<Blake3Hash> {
        let mut bytes = self.payload.canonical_signing_bytes()?;
        bytes.extend_from_slice(&self.signature);
        Ok(Blake3Hash::of(&bytes))
    }

    /// Creates a Root-signed `KeyRotationBundle` wrapping `data_key` for every recipient AND `RootRecoveryEncPubKey`.
    pub fn create_by_root(
        root: &MeshRootKey,
        revocation_epoch: u64,
        data_key: &DataEpochKey,
        recipients: &[RecipientKey],
        issued_at: i64,
    ) -> MeshResult<Self> {
        let mesh_id = root.mesh_id();
        let mut wrapped_keys = Vec::with_capacity(recipients.len() + 1);
        for rec in recipients {
            if rec.node_id == ROOT_RECOVERY_RECIPIENT_ID {
                continue;
            }
            wrapped_keys.push(wrap_key_for_recipient(
                data_key,
                &mesh_id,
                revocation_epoch,
                rec.node_id,
                rec.enc_pubkey,
            )?);
        }
        // Always include disaster-recovery envelope for RootRecoveryEncPubKey
        wrapped_keys.push(wrap_key_for_recipient(
            data_key,
            &mesh_id,
            revocation_epoch,
            ROOT_RECOVERY_RECIPIENT_ID,
            root.recovery_pubkey(),
        )?);

        let payload = KeyRotationPayload {
            version: KEY_ROTATION_VERSION,
            mesh_id,
            revocation_epoch,
            data_key_id: data_key.key_id,
            issued_at,
            issuer: CertIssuer::Root,
            wrapped_keys,
        };
        let msg = payload.canonical_signing_bytes()?;
        let signature = root.sign(&msg);
        Ok(Self {
            payload,
            signature,
            issuer_cert: None,
        })
    }

    /// Creates an online DelegatedAdmin-signed `KeyRotationBundle` (NO cold `MeshRootKey` unlock required!).
    /// Automatically encrypts a recovery copy to `admin_bundle.root_recovery_pubkey()`.
    pub fn create_by_admin(
        admin_bundle: &CertBundle,
        admin_signing_key: &SigningKey,
        revocation_epoch: u64,
        data_key: &DataEpochKey,
        recipients: &[RecipientKey],
        issued_at: i64,
    ) -> MeshResult<Self> {
        let adm = &admin_bundle.leaf.payload;
        if adm.issuer != CertIssuer::Root
            || adm.role != NodeRole::Admin
            || !adm.granted_scopes.contains(MeshScope::MeshAdmin)
        {
            return Err(MeshError::ScopeForbidden(
                "only Root-signed Admin with MeshAdmin may rotate DataEpochKey".to_string(),
            ));
        }
        if NodeId(admin_signing_key.verifying_key().to_bytes()) != adm.node_id {
            return Err(MeshError::KeyRotation(
                "admin signing key mismatch".to_string(),
            ));
        }

        let mesh_id = adm.mesh_id;
        let mut wrapped_keys = Vec::with_capacity(recipients.len() + 1);
        for rec in recipients {
            if rec.node_id == ROOT_RECOVERY_RECIPIENT_ID {
                continue;
            }
            wrapped_keys.push(wrap_key_for_recipient(
                data_key,
                &mesh_id,
                revocation_epoch,
                rec.node_id,
                rec.enc_pubkey,
            )?);
        }
        // Disaster-recovery copy encrypted to public RootRecoveryEncPubKey anchored in admin cert
        wrapped_keys.push(wrap_key_for_recipient(
            data_key,
            &mesh_id,
            revocation_epoch,
            ROOT_RECOVERY_RECIPIENT_ID,
            adm.root_recovery_pubkey,
        )?);

        let payload = KeyRotationPayload {
            version: KEY_ROTATION_VERSION,
            mesh_id,
            revocation_epoch,
            data_key_id: data_key.key_id,
            issued_at,
            issuer: CertIssuer::DelegatedAdmin {
                issuer_node_id: adm.node_id,
            },
            wrapped_keys,
        };
        let msg = payload.canonical_signing_bytes()?;
        let signature = admin_signing_key.sign(&msg).to_bytes();
        Ok(Self {
            payload,
            signature,
            issuer_cert: Some(admin_bundle.leaf.clone()),
        })
    }

    pub fn verify(
        &self,
        expected_mesh_id: &MeshId,
        now_secs: i64,
        revocations: &RevocationSet,
    ) -> MeshResult<()> {
        if self.payload.version != KEY_ROTATION_VERSION {
            return Err(MeshError::KeyRotation(format!(
                "unsupported key rotation version {}",
                self.payload.version
            )));
        }
        if self.payload.mesh_id != *expected_mesh_id {
            return Err(MeshError::MeshIdMismatch);
        }
        if self.payload.issued_at > now_secs + MAX_CLOCK_SKEW_SECS {
            return Err(MeshError::KeyRotation(
                "key rotation issued_at is too far in the future".to_string(),
            ));
        }
        // Must contain a RootRecoveryEncPubKey copy
        if !self
            .payload
            .wrapped_keys
            .iter()
            .any(|w| w.recipient_node_id == ROOT_RECOVERY_RECIPIENT_ID)
        {
            return Err(MeshError::KeyRotation(
                "missing RootRecoveryEncPubKey disaster recovery envelope".to_string(),
            ));
        }

        let msg = self.payload.canonical_signing_bytes()?;
        let sig = Signature::from_bytes(&self.signature);
        let root_vk = expected_mesh_id.verifying_key()?;

        match self.payload.issuer {
            CertIssuer::Root => {
                if self.issuer_cert.is_some() {
                    return Err(MeshError::KeyRotation(
                        "Root key rotation must not include issuer_cert".to_string(),
                    ));
                }
                root_vk
                    .verify_strict(&msg, &sig)
                    .map_err(|e| MeshError::KeyRotation(format!("Root signature invalid: {e}")))?;
            }
            CertIssuer::DelegatedAdmin { issuer_node_id } => {
                if revocations.is_node_revoked(&issuer_node_id) {
                    return Err(MeshError::NodeRevoked(format!(
                        "key rotation issuer admin {} is revoked",
                        issuer_node_id.short_id()
                    )));
                }
                let adm_cert = self.issuer_cert.as_ref().ok_or_else(|| {
                    MeshError::KeyRotation(
                        "DelegatedAdmin key rotation missing issuer_cert".to_string(),
                    )
                })?;
                let adm = &adm_cert.payload;
                if adm.mesh_id != *expected_mesh_id || adm.node_id != issuer_node_id {
                    return Err(MeshError::KeyRotation(
                        "issuer_cert mesh_id or node_id mismatch".to_string(),
                    ));
                }
                if adm.issuer != CertIssuer::Root
                    || adm.role != NodeRole::Admin
                    || !adm.granted_scopes.contains(MeshScope::MeshAdmin)
                {
                    return Err(MeshError::KeyRotation(
                        "issuer_cert is not a valid Root-signed Admin".to_string(),
                    ));
                }
                adm.validate_basic(self.payload.issued_at)?;
                adm_cert.verify_signature(&root_vk)?;

                let adm_vk = issuer_node_id.verifying_key()?;
                adm_vk
                    .verify_strict(&msg, &sig)
                    .map_err(|e| MeshError::KeyRotation(format!("Admin signature invalid: {e}")))?;
            }
        }
        Ok(())
    }

    pub fn unwrap_for_device(
        &self,
        node_id: &NodeId,
        enc_secret: &X25519StaticSecret,
    ) -> MeshResult<DataEpochKey> {
        let entry = self
            .payload
            .wrapped_keys
            .iter()
            .find(|w| w.recipient_node_id == *node_id)
            .ok_or_else(|| {
                MeshError::KeyRotation(format!(
                    "no wrapped key envelope for node {}",
                    node_id.short_id()
                ))
            })?;
        unwrap_key_entry(
            entry,
            &self.payload.mesh_id,
            self.payload.revocation_epoch,
            &self.payload.data_key_id,
            enc_secret,
        )
    }

    pub fn unwrap_for_root_recovery(&self, root: &MeshRootKey) -> MeshResult<DataEpochKey> {
        let entry = self
            .payload
            .wrapped_keys
            .iter()
            .find(|w| w.recipient_node_id == ROOT_RECOVERY_RECIPIENT_ID)
            .ok_or_else(|| {
                MeshError::KeyRotation("missing root recovery wrapped key".to_string())
            })?;
        let secret = root.recovery_secret();
        unwrap_key_entry(
            entry,
            &self.payload.mesh_id,
            self.payload.revocation_epoch,
            &self.payload.data_key_id,
            &secret,
        )
    }
}

/// CRDT store of verified `KeyRotationBundle`s with deterministic active key selection:
/// `max((revocation_epoch, data_key_id))` resolves concurrent offline rotations without conflict.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeyRotationStore {
    bundles: BTreeMap<Blake3Hash, KeyRotationBundle>,
}

impl KeyRotationStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.bundles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bundles.is_empty()
    }

    pub fn merge_bundle(
        &mut self,
        bundle: KeyRotationBundle,
        expected_mesh_id: &MeshId,
        now_secs: i64,
        revocations: &RevocationSet,
    ) -> MeshResult<bool> {
        bundle.verify(expected_mesh_id, now_secs, revocations)?;
        let hash = bundle.bundle_hash()?;
        if self.bundles.contains_key(&hash) {
            return Ok(false);
        }
        self.bundles.insert(hash, bundle);
        Ok(true)
    }

    /// Deterministically selects the winning active `KeyRotationBundle` by highest `(revocation_epoch, data_key_id)`.
    pub fn active_bundle(&self) -> Option<&KeyRotationBundle> {
        self.bundles
            .values()
            .max_by_key(|b| (b.payload.revocation_epoch, b.payload.data_key_id))
    }

    pub fn find_by_key_id(&self, data_key_id: &[u8; 16]) -> Option<&KeyRotationBundle> {
        self.bundles
            .values()
            .find(|b| &b.payload.data_key_id == data_key_id)
    }

    pub fn digest(&self) -> Blake3Hash {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"keel.mesh.v2.keyrot.digest\0");
        for h in self.bundles.keys() {
            hasher.update(h.as_bytes());
        }
        Blake3Hash(*hasher.finalize().as_bytes())
    }

    pub fn all_hashes(&self) -> Vec<Blake3Hash> {
        self.bundles.keys().copied().collect()
    }

    pub fn all_bundles(&self) -> Vec<KeyRotationBundle> {
        self.bundles.values().cloned().collect()
    }

    pub fn missing_for_peer(&self, known_hashes: &[Blake3Hash]) -> Vec<KeyRotationBundle> {
        let known: HashSet<Blake3Hash> = known_hashes.iter().copied().collect();
        self.bundles
            .iter()
            .filter(|(h, _)| !known.contains(h))
            .map(|(_, b)| b.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cert::{CertConstraints, NodePlatform};
    use crate::identity::DeviceKeypair;

    #[test]
    fn rotation_after_revocation_excludes_revoked_peer_and_supports_12_word_recovery() {
        let (root, phrase) = MeshRootKey::generate("").unwrap();
        let now = 1_750_000_000;
        let rev = RevocationSet::new();

        let kp_a = DeviceKeypair::generate();
        let kp_b = DeviceKeypair::generate();
        let kp_c = DeviceKeypair::generate();

        let admin_a = CertBundle::issue_by_root(
            &root,
            kp_a.node_id(),
            kp_a.enc_pubkey(),
            NodeRole::Admin,
            NodePlatform::MacOs,
            "AdminA",
            NodeRole::Admin.default_scopes(),
            now,
            90 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        // Epoch 2 rotation by online Admin A excluding revoked peer C (zero cold Root unlock!)
        let key_e2 = DataEpochKey::generate(2);
        let bundle_e2 = KeyRotationBundle::create_by_admin(
            &admin_a,
            &kp_a.signing_key(),
            2,
            &key_e2,
            &[
                RecipientKey {
                    node_id: kp_a.node_id(),
                    enc_pubkey: kp_a.enc_pubkey(),
                },
                RecipientKey {
                    node_id: kp_b.node_id(),
                    enc_pubkey: kp_b.enc_pubkey(),
                },
            ],
            now + 5,
        )
        .unwrap();

        bundle_e2.verify(&root.mesh_id(), now + 10, &rev).unwrap();

        let aad = b"mesh-mailbox-batch-2";
        let secret_msg = b"confidential session checkpoint after C was revoked";
        let ciphertext = key_e2.encrypt(secret_msg, aad).unwrap();

        // B unwraps and decrypts
        let unwrapped_b = bundle_e2
            .unwrap_for_device(&kp_b.node_id(), &kp_b.x25519_secret())
            .unwrap();
        assert_eq!(unwrapped_b.decrypt(&ciphertext, aad).unwrap(), secret_msg);

        // C is excluded and cannot unwrap
        assert!(bundle_e2
            .unwrap_for_device(&kp_c.node_id(), &kp_c.x25519_secret())
            .is_err());

        // Brand-new recovery device reconstructed ONLY from 12-word BIP-39 phrase decrypts!
        let recovered_root = MeshRootKey::from_mnemonic(&phrase, "").unwrap();
        let unwrapped_root = bundle_e2.unwrap_for_root_recovery(&recovered_root).unwrap();
        assert_eq!(
            unwrapped_root.decrypt(&ciphertext, aad).unwrap(),
            secret_msg
        );
    }
}
