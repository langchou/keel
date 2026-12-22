use std::collections::HashMap;
use std::fmt;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::SyncError;
use crate::event::{Blake3Hash, BlobHash, MeshId, NodeId, SyncEvent};

/// Domain prefix for deriving a `DataEpochKey`'s 16-byte `key_id`.
const DOMAIN_DATA_KEY_ID: &[u8] = b"keel.mesh.v2.dkid";

/// BLAKE3 derive_key context for per-blob AEAD key derivation.
const CTX_BLOB_AEAD_KEY: &str = "keel.sync.v1.blob-aead";

/// Maximum decompressed batch payload size (32 MiB) to guard against decompression bombs.
const MAX_DECOMPRESSED_BATCH_BYTES: usize = 32 * 1024 * 1024;

/// 32-byte symmetric `DataEpochKey` used for XChaCha20-Poly1305 E2EE envelopes.
///
/// The raw secret key bytes are redacted in `Debug` output and overwritten on `Drop`.
#[derive(Clone)]
pub struct DataEpochKey {
    key_id: [u8; 16],
    key_bytes: [u8; 32],
}

impl DataEpochKey {
    /// Generates a fresh 256-bit `DataEpochKey` using OS CSPRNG.
    pub fn generate() -> Self {
        let mut key_bytes = [0u8; 32];
        OsRng.fill_bytes(&mut key_bytes);
        Self::from_bytes(key_bytes)
    }

    /// Constructs a `DataEpochKey` from raw 32-byte key material, computing its canonical
    /// 16-byte `key_id = blake3("keel.mesh.v2.dkid" || key_bytes)[..16]`.
    pub fn from_bytes(key_bytes: [u8; 32]) -> Self {
        let key_id = derive_key_id(&key_bytes);
        Self { key_id, key_bytes }
    }

    /// Constructs a `DataEpochKey` with an explicit 16-byte `key_id`.
    pub fn from_bytes_with_id(key_id: [u8; 16], key_bytes: [u8; 32]) -> Self {
        Self { key_id, key_bytes }
    }

    pub fn key_id(&self) -> [u8; 16] {
        self.key_id
    }

    pub fn key_id_hex(&self) -> String {
        hex::encode(self.key_id)
    }

    pub fn key_bytes(&self) -> &[u8; 32] {
        &self.key_bytes
    }

    fn derive_blob_key(&self, blob_hash: &BlobHash) -> [u8; 32] {
        let mut material = [0u8; 64];
        material[..32].copy_from_slice(&self.key_bytes);
        material[32..].copy_from_slice(blob_hash.as_bytes());
        blake3::derive_key(CTX_BLOB_AEAD_KEY, &material)
    }
}

impl fmt::Debug for DataEpochKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataEpochKey")
            .field("key_id", &self.key_id_hex())
            .field("key_bytes", &"<redacted>")
            .finish()
    }
}

impl Drop for DataEpochKey {
    fn drop(&mut self) {
        for byte in &mut self.key_bytes {
            // Best-effort volatile scrub of secret key material on drop.
            unsafe {
                std::ptr::write_volatile(byte, 0);
            }
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

fn derive_key_id(key_bytes: &[u8; 32]) -> [u8; 16] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(DOMAIN_DATA_KEY_ID);
    hasher.update(key_bytes);
    let digest = hasher.finalize();
    let mut id = [0u8; 16];
    id.copy_from_slice(&digest.as_bytes()[..16]);
    id
}

/// Collection of epoch keys indexed by `key_id` for seamless decryption across key rotations.
#[derive(Debug, Clone)]
pub struct KeyRing {
    active_key_id: [u8; 16],
    keys: HashMap<[u8; 16], DataEpochKey>,
}

impl KeyRing {
    pub fn new(active_key: DataEpochKey) -> Self {
        let active_key_id = active_key.key_id();
        let mut keys = HashMap::new();
        keys.insert(active_key_id, active_key);
        Self {
            active_key_id,
            keys,
        }
    }

    pub fn insert(&mut self, key: DataEpochKey) {
        self.keys.insert(key.key_id(), key);
    }

    pub fn rotate_to(&mut self, new_active_key: DataEpochKey) {
        let id = new_active_key.key_id();
        self.keys.insert(id, new_active_key);
        self.active_key_id = id;
    }

    pub fn active(&self) -> &DataEpochKey {
        &self.keys[&self.active_key_id]
    }

    pub fn get(&self, key_id: &[u8; 16]) -> Option<&DataEpochKey> {
        self.keys.get(key_id)
    }

    pub fn encrypt_event_batch(
        &self,
        mesh_id: &MeshId,
        batch_id: impl Into<String>,
        origin_node_id: &NodeId,
        events: &[SyncEvent],
    ) -> Result<EncryptedEventBatch, SyncError> {
        encrypt_event_batch(self.active(), mesh_id, batch_id, origin_node_id, events)
    }

    pub fn decrypt_event_batch(
        &self,
        batch: &EncryptedEventBatch,
    ) -> Result<Vec<SyncEvent>, SyncError> {
        let key = self.get(&batch.key_id).ok_or_else(|| {
            SyncError::Crypto(format!(
                "no DataEpochKey in KeyRing for key_id {}",
                hex::encode(batch.key_id)
            ))
        })?;
        decrypt_event_batch(key, batch)
    }

    pub fn encrypt_blob(
        &self,
        mesh_id: &MeshId,
        plaintext: &[u8],
    ) -> Result<EncryptedBlob, SyncError> {
        encrypt_blob(self.active(), mesh_id, plaintext)
    }

    pub fn decrypt_blob(&self, blob: &EncryptedBlob) -> Result<Vec<u8>, SyncError> {
        let key = self.get(&blob.key_id).ok_or_else(|| {
            SyncError::Crypto(format!(
                "no DataEpochKey in KeyRing for key_id {}",
                hex::encode(blob.key_id)
            ))
        })?;
        decrypt_blob(key, blob)
    }
}

/// Zero-knowledge `XChaCha20-Poly1305` encrypted batch of `SyncEvent`s.
///
/// The AEAD Additional Authenticated Data (AAD) cryptographically binds `mesh_id`,
/// `batch_id`, `key_id`, `origin_node_id`, `seq_start`, `seq_end`, and compression flag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncryptedEventBatch {
    pub mesh_id: MeshId,
    pub batch_id: String,
    pub origin_node_id: NodeId,
    pub seq_start: u64,
    pub seq_end: u64,
    #[serde(with = "hex_array_16")]
    pub key_id: [u8; 16],
    #[serde(with = "hex_array_24")]
    pub nonce: [u8; 24],
    pub compressed: bool,
    #[serde(with = "base64_bytes")]
    pub ciphertext: Vec<u8>,
    pub batch_blake3: Blake3Hash,
}

impl EncryptedEventBatch {
    /// Computes the canonical integrity BLAKE3 hash over batch metadata, nonce, and ciphertext.
    pub fn compute_batch_blake3(&self) -> Blake3Hash {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"keel.sync.v1.encrypted-batch\0");
        update_len_prefixed(&mut hasher, self.mesh_id.as_str().as_bytes());
        update_len_prefixed(&mut hasher, self.batch_id.as_bytes());
        update_len_prefixed(&mut hasher, self.origin_node_id.as_str().as_bytes());
        hasher.update(&self.seq_start.to_le_bytes());
        hasher.update(&self.seq_end.to_le_bytes());
        hasher.update(&self.key_id);
        hasher.update(&self.nonce);
        hasher.update(&[u8::from(self.compressed)]);
        update_len_prefixed(&mut hasher, &self.ciphertext);
        Blake3Hash(*hasher.finalize().as_bytes())
    }

    pub fn verify_integrity(&self) -> Result<(), SyncError> {
        let computed = self.compute_batch_blake3();
        if computed != self.batch_blake3 {
            return Err(SyncError::Crypto(format!(
                "encrypted batch integrity mismatch: expected {}, computed {}",
                self.batch_blake3, computed
            )));
        }
        Ok(())
    }
}

/// Zero-knowledge `XChaCha20-Poly1305` encrypted content-addressed blob.
///
/// Uses a per-blob derived key `K_blob = blake3::derive_key("keel.sync.v1.blob-aead", key || blob_hash)`
/// and random 192-bit nonce, with AAD binding `mesh_id`, `key_id`, `blob_hash`, and `size_bytes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncryptedBlob {
    pub mesh_id: MeshId,
    pub blob_hash: BlobHash,
    pub size_bytes: u64,
    #[serde(with = "hex_array_16")]
    pub key_id: [u8; 16],
    #[serde(with = "hex_array_24")]
    pub nonce: [u8; 24],
    #[serde(with = "base64_bytes")]
    pub ciphertext: Vec<u8>,
}

/// Encrypts a slice of `SyncEvent`s into an `EncryptedEventBatch` using `XChaCha20-Poly1305`
/// with AAD binding (`mesh_id` + `batch_id` + header metadata).
pub fn encrypt_event_batch(
    key: &DataEpochKey,
    mesh_id: &MeshId,
    batch_id: impl Into<String>,
    origin_node_id: &NodeId,
    events: &[SyncEvent],
) -> Result<EncryptedEventBatch, SyncError> {
    if events.is_empty() {
        return Err(SyncError::Crypto(
            "cannot encrypt an empty SyncEvent batch".to_string(),
        ));
    }
    let batch_id = batch_id.into();
    if batch_id.is_empty() {
        return Err(SyncError::Crypto("batch_id cannot be empty".to_string()));
    }

    let mut seq_start = u64::MAX;
    let mut seq_end = 0u64;
    for ev in events {
        ev.verify_id()?;
        if ev.mesh_id != *mesh_id {
            return Err(SyncError::Crypto(format!(
                "event {} mesh_id `{}` does not match batch mesh_id `{}`",
                ev.event_id, ev.mesh_id, mesh_id
            )));
        }
        seq_start = seq_start.min(ev.origin_seq);
        seq_end = seq_end.max(ev.origin_seq);
    }

    let raw_json = serde_json::to_vec(events)?;
    let deflated = miniz_oxide::deflate::compress_to_vec(&raw_json, 6);
    let (plaintext, compressed) = if deflated.len() < raw_json.len() {
        (deflated, true)
    } else {
        (raw_json, false)
    };

    let aad = build_batch_aad(
        mesh_id,
        &batch_id,
        &key.key_id(),
        origin_node_id,
        seq_start,
        seq_end,
        compressed,
    );

    let mut nonce_bytes = [0u8; 24];
    OsRng.fill_bytes(&mut nonce_bytes);

    let cipher = XChaCha20Poly1305::new(key.key_bytes().into());
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce_bytes),
            Payload {
                msg: &plaintext,
                aad: &aad,
            },
        )
        .map_err(|e| SyncError::Crypto(format!("XChaCha20-Poly1305 encrypt failed: {e}")))?;

    let mut batch = EncryptedEventBatch {
        mesh_id: mesh_id.clone(),
        batch_id,
        origin_node_id: origin_node_id.clone(),
        seq_start,
        seq_end,
        key_id: key.key_id(),
        nonce: nonce_bytes,
        compressed,
        ciphertext,
        batch_blake3: Blake3Hash([0u8; 32]),
    };
    batch.batch_blake3 = batch.compute_batch_blake3();
    Ok(batch)
}

/// Decrypts and verifies an `EncryptedEventBatch`, enforcing `key_id`, integrity hash,
/// AEAD AAD binding (`mesh_id` + `batch_id` + header), bounded inflation, and per-event BLAKE3 IDs.
pub fn decrypt_event_batch(
    key: &DataEpochKey,
    batch: &EncryptedEventBatch,
) -> Result<Vec<SyncEvent>, SyncError> {
    if batch.key_id != key.key_id() {
        return Err(SyncError::KeyMismatch {
            expected: hex::encode(batch.key_id),
            actual: key.key_id_hex(),
        });
    }
    batch.verify_integrity()?;

    let aad = build_batch_aad(
        &batch.mesh_id,
        &batch.batch_id,
        &batch.key_id,
        &batch.origin_node_id,
        batch.seq_start,
        batch.seq_end,
        batch.compressed,
    );

    let cipher = XChaCha20Poly1305::new(key.key_bytes().into());
    let plaintext = cipher
        .decrypt(
            XNonce::from_slice(&batch.nonce),
            Payload {
                msg: &batch.ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| {
            SyncError::Crypto(
                "XChaCha20-Poly1305 authentication failed (invalid key, tampered ciphertext, or AAD mismatch)"
                    .to_string(),
            )
        })?;

    let json_bytes = if batch.compressed {
        miniz_oxide::inflate::decompress_to_vec_with_limit(&plaintext, MAX_DECOMPRESSED_BATCH_BYTES)
            .map_err(|e| SyncError::Crypto(format!("batch decompression failed: {e:?}")))?
    } else {
        plaintext
    };

    let events: Vec<SyncEvent> = serde_json::from_slice(&json_bytes)?;
    for ev in &events {
        ev.verify_id()?;
        if ev.mesh_id != batch.mesh_id {
            return Err(SyncError::Crypto(format!(
                "decrypted event {} mesh_id `{}` mismatches batch mesh_id `{}`",
                ev.event_id, ev.mesh_id, batch.mesh_id
            )));
        }
    }
    Ok(events)
}

/// Encrypts raw blob bytes into an `EncryptedBlob` using a per-blob derived `XChaCha20-Poly1305` key.
pub fn encrypt_blob(
    key: &DataEpochKey,
    mesh_id: &MeshId,
    plaintext: &[u8],
) -> Result<EncryptedBlob, SyncError> {
    let blob_hash = Blake3Hash::hash(plaintext);
    let size_bytes = plaintext.len() as u64;
    let derived_key = key.derive_blob_key(&blob_hash);
    let aad = build_blob_aad(mesh_id, &key.key_id(), &blob_hash, size_bytes);

    let mut nonce_bytes = [0u8; 24];
    OsRng.fill_bytes(&mut nonce_bytes);

    let cipher = XChaCha20Poly1305::new((&derived_key).into());
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|e| SyncError::Crypto(format!("blob XChaCha20-Poly1305 encrypt failed: {e}")))?;

    Ok(EncryptedBlob {
        mesh_id: mesh_id.clone(),
        blob_hash,
        size_bytes,
        key_id: key.key_id(),
        nonce: nonce_bytes,
        ciphertext,
    })
}

/// Decrypts an `EncryptedBlob`, enforcing `key_id`, AEAD AAD binding, exact byte size, and BLAKE3 hash.
pub fn decrypt_blob(key: &DataEpochKey, blob: &EncryptedBlob) -> Result<Vec<u8>, SyncError> {
    if blob.key_id != key.key_id() {
        return Err(SyncError::KeyMismatch {
            expected: hex::encode(blob.key_id),
            actual: key.key_id_hex(),
        });
    }

    let derived_key = key.derive_blob_key(&blob.blob_hash);
    let aad = build_blob_aad(&blob.mesh_id, &blob.key_id, &blob.blob_hash, blob.size_bytes);

    let cipher = XChaCha20Poly1305::new((&derived_key).into());
    let plaintext = cipher
        .decrypt(
            XNonce::from_slice(&blob.nonce),
            Payload {
                msg: &blob.ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| {
            SyncError::Crypto(
                "blob XChaCha20-Poly1305 authentication failed (invalid key, tampered ciphertext, or AAD mismatch)"
                    .to_string(),
            )
        })?;

    if plaintext.len() as u64 != blob.size_bytes {
        return Err(SyncError::Crypto(format!(
            "decrypted blob size {} != declared size {}",
            plaintext.len(),
            blob.size_bytes
        )));
    }
    let computed_hash = Blake3Hash::hash(&plaintext);
    if computed_hash != blob.blob_hash {
        return Err(SyncError::BlobIntegrityMismatch {
            expected: blob.blob_hash.to_hex(),
            actual: computed_hash.to_hex(),
        });
    }
    Ok(plaintext)
}

fn build_batch_aad(
    mesh_id: &MeshId,
    batch_id: &str,
    key_id: &[u8; 16],
    origin_node_id: &NodeId,
    seq_start: u64,
    seq_end: u64,
    compressed: bool,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(
        64 + mesh_id.as_str().len() + batch_id.len() + origin_node_id.as_str().len(),
    );
    aad.extend_from_slice(b"keel.sync.v1.event-batch-aad\0");
    push_len_prefixed(&mut aad, mesh_id.as_str().as_bytes());
    push_len_prefixed(&mut aad, batch_id.as_bytes());
    aad.extend_from_slice(key_id);
    push_len_prefixed(&mut aad, origin_node_id.as_str().as_bytes());
    aad.extend_from_slice(&seq_start.to_le_bytes());
    aad.extend_from_slice(&seq_end.to_le_bytes());
    aad.push(u8::from(compressed));
    aad
}

fn build_blob_aad(
    mesh_id: &MeshId,
    key_id: &[u8; 16],
    blob_hash: &BlobHash,
    size_bytes: u64,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(80 + mesh_id.as_str().len());
    aad.extend_from_slice(b"keel.sync.v1.blob-aad\0");
    push_len_prefixed(&mut aad, mesh_id.as_str().as_bytes());
    aad.extend_from_slice(key_id);
    aad.extend_from_slice(blob_hash.as_bytes());
    aad.extend_from_slice(&size_bytes.to_le_bytes());
    aad
}

fn push_len_prefixed(buf: &mut Vec<u8>, slice: &[u8]) {
    buf.extend_from_slice(&(slice.len() as u64).to_le_bytes());
    buf.extend_from_slice(slice);
}

fn update_len_prefixed(hasher: &mut blake3::Hasher, slice: &[u8]) {
    hasher.update(&(slice.len() as u64).to_le_bytes());
    hasher.update(slice);
}

mod hex_array_16 {
    use super::*;

    pub fn serialize<S: Serializer>(bytes: &[u8; 16], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 16], D::Error> {
        let hex_str = String::deserialize(d)?;
        let decoded = hex::decode(hex_str).map_err(serde::de::Error::custom)?;
        if decoded.len() != 16 {
            return Err(serde::de::Error::custom(format!(
                "expected 16 bytes, got {}",
                decoded.len()
            )));
        }
        let mut arr = [0u8; 16];
        arr.copy_from_slice(&decoded);
        Ok(arr)
    }
}

mod hex_array_24 {
    use super::*;

    pub fn serialize<S: Serializer>(bytes: &[u8; 24], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 24], D::Error> {
        let hex_str = String::deserialize(d)?;
        let decoded = hex::decode(hex_str).map_err(serde::de::Error::custom)?;
        if decoded.len() != 24 {
            return Err(serde::de::Error::custom(format!(
                "expected 24 bytes, got {}",
                decoded.len()
            )));
        }
        let mut arr = [0u8; 24];
        arr.copy_from_slice(&decoded);
        Ok(arr)
    }
}

mod base64_bytes {
    use super::*;

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&BASE64.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let encoded = String::deserialize(d)?;
        BASE64.decode(encoded).map_err(serde::de::Error::custom)
    }
}
