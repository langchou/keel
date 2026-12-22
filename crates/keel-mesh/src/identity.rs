use crate::error::{MeshError, MeshResult};
use base64::Engine as _;
use bip39::{Language, Mnemonic};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use iroh::{EndpointId, SecretKey as IrohSecretKey};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::RwLock;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::{Zeroize, Zeroizing};

pub const CTX_ROOT_ED25519: &str = "keel.mesh.v2.root-ed25519";
pub const CTX_ROOT_RECOVERY_X25519: &str = "keel.mesh.v2.root-recovery-x25519";
pub const CTX_GOSSIP_TOPIC: &str = "keel.mesh.v2.gossip-topic";
pub const CTX_DISCOVERY_TAG: &str = "keel.mesh.v2.discovery-tag";
pub const CTX_DATA_KEY_WRAP: &str = "keel.mesh.v2.data-key-wrap";

/// Generates `N` cryptographically secure random bytes using the OS-seeded CSPRNG.
pub fn csprng_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    rand::rng().fill_bytes(&mut buf);
    buf
}

/// Self-certifying Personal Mesh root identifier (`== MeshRootKey` Ed25519 public key bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MeshId(pub [u8; 32]);

impl MeshId {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn verifying_key(&self) -> MeshResult<VerifyingKey> {
        VerifyingKey::from_bytes(&self.0).map_err(|_| MeshError::InvalidPublicKey)
    }

    pub fn discovery_tag(&self) -> [u8; 16] {
        let full = blake3::derive_key(CTX_DISCOVERY_TAG, &self.0);
        let mut out = [0u8; 16];
        out.copy_from_slice(&full[..16]);
        out
    }

    pub fn short_fingerprint(&self) -> String {
        let h = blake3::hash(&self.0);
        format!("kmesh#{}", hex::encode(&h.as_bytes()[..4]))
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> MeshResult<Self> {
        let raw = hex::decode(s.trim()).map_err(|_| MeshError::InvalidPublicKey)?;
        if raw.len() != 32 {
            return Err(MeshError::InvalidPublicKey);
        }
        let mut out = [0u8; 32];
        out.copy_from_slice(&raw);
        Ok(Self(out))
    }
}

impl fmt::Display for MeshId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl FromStr for MeshId {
    type Err = MeshError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_hex(s)
    }
}

/// Single-device transport identity (`== iroh::EndpointId` Ed25519 public key bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NodeId(pub [u8; 32]);

impl NodeId {
    pub const ZERO: Self = Self([0u8; 32]);

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn verifying_key(&self) -> MeshResult<VerifyingKey> {
        VerifyingKey::from_bytes(&self.0).map_err(|_| MeshError::InvalidPublicKey)
    }

    pub fn to_endpoint_id(&self) -> MeshResult<EndpointId> {
        EndpointId::from_bytes(&self.0).map_err(|_| MeshError::InvalidPublicKey)
    }

    pub fn short_id(&self) -> String {
        hex::encode(&self.0[..4])
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> MeshResult<Self> {
        let raw = hex::decode(s.trim()).map_err(|_| MeshError::InvalidPublicKey)?;
        if raw.len() != 32 {
            return Err(MeshError::InvalidPublicKey);
        }
        let mut out = [0u8; 32];
        out.copy_from_slice(&raw);
        Ok(Self(out))
    }
}

impl From<EndpointId> for NodeId {
    fn from(id: EndpointId) -> Self {
        Self(*id.as_bytes())
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl FromStr for NodeId {
    type Err = MeshError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_hex(s)
    }
}

/// 32-byte BLAKE3 content hash (used for revocation records, key rotations, blobs, and digests).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub struct Blake3Hash(pub [u8; 32]);

impl Blake3Hash {
    pub const ZERO: Self = Self([0u8; 32]);

    pub fn of(bytes: &[u8]) -> Self {
        Self(*blake3::hash(bytes).as_bytes())
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> MeshResult<Self> {
        let raw = hex::decode(s.trim())
            .map_err(|e| MeshError::Serialization(format!("invalid blake3 hex: {e}")))?;
        if raw.len() != 32 {
            return Err(MeshError::Serialization(format!(
                "expected 32-byte hash, got {}",
                raw.len()
            )));
        }
        let mut out = [0u8; 32];
        out.copy_from_slice(&raw);
        Ok(Self(out))
    }
}

impl fmt::Display for Blake3Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// Offline personal root CA key derived deterministically from a 12-word BIP-39 mnemonic.
///
/// Separates:
/// - Ed25519 root signing key (`CTX_ROOT_ED25519`) -> `MeshId`
/// - X25519 disaster-recovery key (`CTX_ROOT_RECOVERY_X25519`) -> `RootRecoveryEncPubKey`
/// - Gossip topic key (`CTX_GOSSIP_TOPIC`)
pub struct MeshRootKey {
    entropy: Zeroizing<[u8; 16]>,
    root_secret_bytes: Zeroizing<[u8; 32]>,
    signing_key: SigningKey,
    recovery_secret_bytes: Zeroizing<[u8; 32]>,
    recovery_pubkey: [u8; 32],
    gossip_topic_key: [u8; 32],
}

impl Drop for MeshRootKey {
    fn drop(&mut self) {
        self.gossip_topic_key.zeroize();
    }
}

impl fmt::Debug for MeshRootKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MeshRootKey")
            .field("mesh_id", &self.mesh_id().short_fingerprint())
            .field("recovery_pubkey", &hex::encode(&self.recovery_pubkey[..4]))
            .finish_non_exhaustive()
    }
}

impl MeshRootKey {
    /// Generates a fresh 128-bit entropy root key and returns `(MeshRootKey, 12-word BIP-39 phrase)`.
    pub fn generate(passphrase: &str) -> MeshResult<(Self, Zeroizing<String>)> {
        let entropy = Zeroizing::new(csprng_bytes::<16>());
        let mnemonic = Mnemonic::from_entropy_in(Language::English, &*entropy)
            .map_err(|e| MeshError::InvalidMnemonic(e.to_string()))?;
        let phrase = Zeroizing::new(mnemonic.to_string());
        let key = Self::from_mnemonic_inner(&mnemonic, *entropy, passphrase);
        Ok((key, phrase))
    }

    /// Reconstructs `MeshRootKey` from raw 16-byte entropy (e.g., from sealed `KeyVault` or seed QR).
    pub fn from_entropy(entropy: [u8; 16], passphrase: &str) -> MeshResult<(Self, Zeroizing<String>)> {
        let mnemonic = Mnemonic::from_entropy_in(Language::English, &entropy)
            .map_err(|e| MeshError::InvalidMnemonic(e.to_string()))?;
        let phrase = Zeroizing::new(mnemonic.to_string());
        let key = Self::from_mnemonic_inner(&mnemonic, entropy, passphrase);
        Ok((key, phrase))
    }

    /// Recovers `MeshRootKey` deterministically from a 12-word BIP-39 English phrase and optional passphrase.
    pub fn from_mnemonic(phrase: &str, passphrase: &str) -> MeshResult<Self> {
        let mnemonic = Mnemonic::parse_in_normalized(Language::English, phrase.trim())
            .map_err(|e| MeshError::InvalidMnemonic(e.to_string()))?;
        let raw_entropy = mnemonic.to_entropy();
        if raw_entropy.len() != 16 {
            return Err(MeshError::InvalidMnemonic(format!(
                "expected 12-word (16-byte entropy) mnemonic, got {} bytes",
                raw_entropy.len()
            )));
        }
        let mut entropy = [0u8; 16];
        entropy.copy_from_slice(&raw_entropy);
        Ok(Self::from_mnemonic_inner(&mnemonic, entropy, passphrase))
    }

    fn from_mnemonic_inner(mnemonic: &Mnemonic, entropy: [u8; 16], passphrase: &str) -> Self {
        let master_seed = Zeroizing::new(mnemonic.to_seed(passphrase));
        let root_secret_bytes = Zeroizing::new(blake3::derive_key(CTX_ROOT_ED25519, &*master_seed));
        let signing_key = SigningKey::from_bytes(&root_secret_bytes);

        let recovery_secret_bytes =
            Zeroizing::new(blake3::derive_key(CTX_ROOT_RECOVERY_X25519, &*master_seed));
        let recovery_static = X25519StaticSecret::from(*recovery_secret_bytes);
        let recovery_pubkey = X25519PublicKey::from(&recovery_static).to_bytes();

        let gossip_topic_key = blake3::derive_key(CTX_GOSSIP_TOPIC, &*master_seed);

        Self {
            entropy: Zeroizing::new(entropy),
            root_secret_bytes,
            signing_key,
            recovery_secret_bytes,
            recovery_pubkey,
            gossip_topic_key,
        }
    }

    pub fn mesh_id(&self) -> MeshId {
        MeshId(self.signing_key.verifying_key().to_bytes())
    }

    pub fn signing_key(&self) -> &SigningKey {
        &self.signing_key
    }

    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.signing_key.sign(message).to_bytes()
    }

    /// Public X25519 disaster-recovery key embedded in every `NodeCertPayload` and `KeyRotationBundle`.
    pub fn recovery_pubkey(&self) -> [u8; 32] {
        self.recovery_pubkey
    }

    /// Private X25519 disaster-recovery key used to unwrap historical `DataEpochKey` envelopes.
    pub fn recovery_secret(&self) -> X25519StaticSecret {
        X25519StaticSecret::from(*self.recovery_secret_bytes)
    }

    pub fn gossip_topic_key(&self) -> [u8; 32] {
        self.gossip_topic_key
    }

    pub fn entropy(&self) -> Zeroizing<[u8; 16]> {
        self.entropy.clone()
    }

    /// Formats the offline seed QR URI (`keel://mesh-seed?v=2&e=<base64url>`).
    /// Per spec §2.1, custom passphrases are NEVER embedded in the QR URI.
    pub fn to_seed_qr_uri(&self) -> Zeroizing<String> {
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(*self.entropy);
        Zeroizing::new(format!("keel://mesh-seed?v=2&e={encoded}"))
    }

    pub fn from_seed_qr_uri(uri: &str, passphrase: &str) -> MeshResult<(Self, Zeroizing<String>)> {
        const PREFIX: &str = "keel://mesh-seed?v=2&e=";
        let rest = uri
            .trim()
            .strip_prefix(PREFIX)
            .ok_or_else(|| MeshError::InvalidMnemonic("invalid seed QR prefix".to_string()))?;
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(rest)
            .map_err(|e| MeshError::InvalidMnemonic(format!("invalid seed QR base64: {e}")))?;
        if raw.len() != 16 {
            return Err(MeshError::InvalidMnemonic(format!(
                "expected 16-byte entropy in seed QR, got {}",
                raw.len()
            )));
        }
        let mut entropy = [0u8; 16];
        entropy.copy_from_slice(&raw);
        Self::from_entropy(entropy, passphrase)
    }

    #[allow(dead_code)]
    pub(crate) fn root_secret_bytes(&self) -> &Zeroizing<[u8; 32]> {
        &self.root_secret_bytes
    }
}

/// Per-device keypair: independent Ed25519 transport/signing key (`iroh::SecretKey`) and
/// independent X25519 encryption key (`enc_secret` / `enc_pubkey`).
pub struct DeviceKeypair {
    pub transport_key: IrohSecretKey,
    pub enc_secret: Zeroizing<[u8; 32]>,
    pub enc_pubkey: [u8; 32],
}

/// Alias matching the spec's `DeviceKeyPair` spelling.
pub type DeviceKeyPair = DeviceKeypair;

impl Clone for DeviceKeypair {
    fn clone(&self) -> Self {
        let raw_transport = Zeroizing::new(self.transport_key.to_bytes());
        Self {
            transport_key: IrohSecretKey::from_bytes(&raw_transport),
            enc_secret: self.enc_secret.clone(),
            enc_pubkey: self.enc_pubkey,
        }
    }
}

impl fmt::Debug for DeviceKeypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceKeypair")
            .field("node_id", &self.node_id().short_id())
            .field("enc_pubkey", &hex::encode(&self.enc_pubkey[..4]))
            .finish_non_exhaustive()
    }
}

impl DeviceKeypair {
    /// Generates a fresh device keypair with full 256-bit OS CSPRNG entropy for both keys.
    pub fn generate() -> Self {
        let transport_raw = Zeroizing::new(csprng_bytes::<32>());
        let enc_raw = Zeroizing::new(csprng_bytes::<32>());
        Self::from_raw(*transport_raw, *enc_raw)
    }

    pub fn from_raw(transport_bytes: [u8; 32], enc_bytes: [u8; 32]) -> Self {
        let transport_key = IrohSecretKey::from_bytes(&transport_bytes);
        let enc_secret = Zeroizing::new(enc_bytes);
        let static_secret = X25519StaticSecret::from(*enc_secret);
        let enc_pubkey = X25519PublicKey::from(&static_secret).to_bytes();
        Self {
            transport_key,
            enc_secret,
            enc_pubkey,
        }
    }

    pub fn endpoint_id(&self) -> EndpointId {
        self.transport_key.public()
    }

    pub fn node_id(&self) -> NodeId {
        NodeId::from(self.transport_key.public())
    }

    pub fn signing_key(&self) -> SigningKey {
        let raw = Zeroizing::new(self.transport_key.to_bytes());
        SigningKey::from_bytes(&raw)
    }

    pub fn x25519_secret(&self) -> X25519StaticSecret {
        X25519StaticSecret::from(*self.enc_secret)
    }

    pub fn enc_pubkey(&self) -> [u8; 32] {
        self.enc_pubkey
    }

    /// Detects legacy v1 keys constructed by concatenating two RFC 4122 UUIDv4 values
    /// (which leak 12 fixed version/variant bits on bytes 6, 8, 22, 24).
    pub fn is_legacy_uuidv4_weak_key(raw: &[u8; 32]) -> bool {
        let v1 = (raw[6] & 0xF0) == 0x40 && (raw[8] & 0xC0) == 0x80;
        let v2 = (raw[22] & 0xF0) == 0x40 && (raw[24] & 0xC0) == 0x80;
        v1 && v2
    }
}

/// Platform-native key storage abstraction (Keychain, DPAPI, 0o600 files, or memory for tests).
pub trait KeyVault: Send + Sync {
    fn load_or_create_device_keys(&self) -> MeshResult<DeviceKeypair>;
    fn store_sealed_root_entropy(&self, mesh_id: &MeshId, entropy: &[u8; 16]) -> MeshResult<()>;
    fn load_sealed_root_entropy(&self, mesh_id: &MeshId) -> MeshResult<Option<Zeroizing<[u8; 16]>>>;
    fn purge_sealed_root_entropy(&self, mesh_id: &MeshId) -> MeshResult<()>;
    fn store_data_epoch_key(&self, key_id: &[u8; 16], key: &[u8; 32]) -> MeshResult<()>;
    fn load_data_epoch_key(&self, key_id: &[u8; 16]) -> MeshResult<Option<Zeroizing<[u8; 32]>>>;
}

/// Ephemeral in-memory `KeyVault` suitable for tests and transient sessions.
#[derive(Default)]
pub struct MemoryKeyVault {
    device_keys: RwLock<Option<DeviceKeypair>>,
    root_entropies: RwLock<HashMap<MeshId, Zeroizing<[u8; 16]>>>,
    data_epoch_keys: RwLock<HashMap<[u8; 16], Zeroizing<[u8; 32]>>>,
}

impl MemoryKeyVault {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_device_keys(keys: DeviceKeypair) -> Self {
        Self {
            device_keys: RwLock::new(Some(keys)),
            root_entropies: RwLock::new(HashMap::new()),
            data_epoch_keys: RwLock::new(HashMap::new()),
        }
    }
}

impl KeyVault for MemoryKeyVault {
    fn load_or_create_device_keys(&self) -> MeshResult<DeviceKeypair> {
        let mut guard = self
            .device_keys
            .write()
            .map_err(|_| MeshError::Vault("device_keys lock poisoned".to_string()))?;
        if let Some(ref existing) = *guard {
            return Ok(existing.clone());
        }
        let created = DeviceKeypair::generate();
        *guard = Some(created.clone());
        Ok(created)
    }

    fn store_sealed_root_entropy(&self, mesh_id: &MeshId, entropy: &[u8; 16]) -> MeshResult<()> {
        let mut guard = self
            .root_entropies
            .write()
            .map_err(|_| MeshError::Vault("root_entropies lock poisoned".to_string()))?;
        guard.insert(*mesh_id, Zeroizing::new(*entropy));
        Ok(())
    }

    fn load_sealed_root_entropy(&self, mesh_id: &MeshId) -> MeshResult<Option<Zeroizing<[u8; 16]>>> {
        let guard = self
            .root_entropies
            .read()
            .map_err(|_| MeshError::Vault("root_entropies lock poisoned".to_string()))?;
        Ok(guard.get(mesh_id).cloned())
    }

    fn purge_sealed_root_entropy(&self, mesh_id: &MeshId) -> MeshResult<()> {
        let mut guard = self
            .root_entropies
            .write()
            .map_err(|_| MeshError::Vault("root_entropies lock poisoned".to_string()))?;
        guard.remove(mesh_id);
        Ok(())
    }

    fn store_data_epoch_key(&self, key_id: &[u8; 16], key: &[u8; 32]) -> MeshResult<()> {
        let mut guard = self
            .data_epoch_keys
            .write()
            .map_err(|_| MeshError::Vault("data_epoch_keys lock poisoned".to_string()))?;
        guard.insert(*key_id, Zeroizing::new(*key));
        Ok(())
    }

    fn load_data_epoch_key(&self, key_id: &[u8; 16]) -> MeshResult<Option<Zeroizing<[u8; 32]>>> {
        let guard = self
            .data_epoch_keys
            .read()
            .map_err(|_| MeshError::Vault("data_epoch_keys lock poisoned".to_string()))?;
        Ok(guard.get(key_id).cloned())
    }
}

/// Filesystem-backed `KeyVault` writing atomic `0o600` key files inside a dedicated directory.
#[derive(Debug, Clone)]
pub struct FileKeyVault {
    dir: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct StoredDeviceKeys {
    version: u8,
    transport_secret_b64: String,
    enc_secret_b64: String,
}

impl FileKeyVault {
    pub fn new(dir: impl AsRef<Path>) -> MeshResult<Self> {
        let dir = dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir).map_err(|e| MeshError::Vault(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn write_secret_file(&self, path: &Path, contents: &[u8]) -> MeshResult<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| MeshError::Vault(e.to_string()))?;
        }
        let tmp_name = format!(
            ".{}.{}.tmp",
            path.file_name().and_then(|s| s.to_str()).unwrap_or("key"),
            hex::encode(csprng_bytes::<8>())
        );
        let tmp_path = path.with_file_name(tmp_name);
        std::fs::write(&tmp_path, contents).map_err(|e| MeshError::Vault(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| MeshError::Vault(e.to_string()))?;
        }
        std::fs::rename(&tmp_path, path).map_err(|e| MeshError::Vault(e.to_string()))?;
        Ok(())
    }

    fn device_keys_path(&self) -> PathBuf {
        self.dir.join("device_keys.v2.json")
    }

    fn root_entropy_path(&self, mesh_id: &MeshId) -> PathBuf {
        self.dir
            .join("roots")
            .join(format!("{}.entropy", mesh_id.to_hex()))
    }

    fn data_epoch_key_path(&self, key_id: &[u8; 16]) -> PathBuf {
        self.dir
            .join("data_keys")
            .join(format!("{}.key", hex::encode(key_id)))
    }
}

impl KeyVault for FileKeyVault {
    fn load_or_create_device_keys(&self) -> MeshResult<DeviceKeypair> {
        let path = self.device_keys_path();
        if path.exists() {
            let text =
                std::fs::read_to_string(&path).map_err(|e| MeshError::Vault(e.to_string()))?;
            let stored: StoredDeviceKeys =
                serde_json::from_str(&text).map_err(|e| MeshError::Vault(e.to_string()))?;
            let transport_vec = base64::engine::general_purpose::STANDARD
                .decode(stored.transport_secret_b64.trim())
                .map_err(|e| MeshError::Vault(e.to_string()))?;
            let enc_vec = base64::engine::general_purpose::STANDARD
                .decode(stored.enc_secret_b64.trim())
                .map_err(|e| MeshError::Vault(e.to_string()))?;
            if transport_vec.len() != 32 || enc_vec.len() != 32 {
                return Err(MeshError::Vault("corrupt device key length".to_string()));
            }
            let mut transport_raw = Zeroizing::new([0u8; 32]);
            let mut enc_raw = Zeroizing::new([0u8; 32]);
            transport_raw.copy_from_slice(&transport_vec);
            enc_raw.copy_from_slice(&enc_vec);
            return Ok(DeviceKeypair::from_raw(*transport_raw, *enc_raw));
        }

        let created = DeviceKeypair::generate();
        let transport_raw = Zeroizing::new(created.transport_key.to_bytes());
        let stored = StoredDeviceKeys {
            version: 2,
            transport_secret_b64: base64::engine::general_purpose::STANDARD.encode(*transport_raw),
            enc_secret_b64: base64::engine::general_purpose::STANDARD.encode(*created.enc_secret),
        };
        let bytes = Zeroizing::new(
            serde_json::to_vec_pretty(&stored).map_err(|e| MeshError::Vault(e.to_string()))?,
        );
        self.write_secret_file(&path, &bytes)?;
        Ok(created)
    }

    fn store_sealed_root_entropy(&self, mesh_id: &MeshId, entropy: &[u8; 16]) -> MeshResult<()> {
        let path = self.root_entropy_path(mesh_id);
        let encoded =
            Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(entropy).into_bytes());
        self.write_secret_file(&path, &encoded)
    }

    fn load_sealed_root_entropy(&self, mesh_id: &MeshId) -> MeshResult<Option<Zeroizing<[u8; 16]>>> {
        let path = self.root_entropy_path(mesh_id);
        if !path.exists() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path).map_err(|e| MeshError::Vault(e.to_string()))?;
        let raw = base64::engine::general_purpose::STANDARD
            .decode(text.trim())
            .map_err(|e| MeshError::Vault(e.to_string()))?;
        if raw.len() != 16 {
            return Err(MeshError::Vault("corrupt root entropy length".to_string()));
        }
        let mut out = Zeroizing::new([0u8; 16]);
        out.copy_from_slice(&raw);
        Ok(Some(out))
    }

    fn purge_sealed_root_entropy(&self, mesh_id: &MeshId) -> MeshResult<()> {
        let path = self.root_entropy_path(mesh_id);
        if path.exists() {
            // Overwrite with zeros before removing
            let _ = std::fs::write(&path, [0u8; 32]);
            std::fs::remove_file(&path).map_err(|e| MeshError::Vault(e.to_string()))?;
        }
        Ok(())
    }

    fn store_data_epoch_key(&self, key_id: &[u8; 16], key: &[u8; 32]) -> MeshResult<()> {
        let path = self.data_epoch_key_path(key_id);
        let encoded =
            Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(key).into_bytes());
        self.write_secret_file(&path, &encoded)
    }

    fn load_data_epoch_key(&self, key_id: &[u8; 16]) -> MeshResult<Option<Zeroizing<[u8; 32]>>> {
        let path = self.data_epoch_key_path(key_id);
        if !path.exists() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path).map_err(|e| MeshError::Vault(e.to_string()))?;
        let raw = base64::engine::general_purpose::STANDARD
            .decode(text.trim())
            .map_err(|e| MeshError::Vault(e.to_string()))?;
        if raw.len() != 32 {
            return Err(MeshError::Vault("corrupt data epoch key length".to_string()));
        }
        let mut out = Zeroizing::new([0u8; 32]);
        out.copy_from_slice(&raw);
        Ok(Some(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_key_bip39_roundtrip_and_passphrase_separation() {
        let (root, phrase) = MeshRootKey::generate("").unwrap();
        assert_eq!(phrase.split_whitespace().count(), 12);

        let recovered = MeshRootKey::from_mnemonic(&phrase, "").unwrap();
        assert_eq!(root.mesh_id(), recovered.mesh_id());
        assert_eq!(root.recovery_pubkey(), recovered.recovery_pubkey());
        assert_eq!(root.gossip_topic_key(), recovered.gossip_topic_key());

        let with_pass = MeshRootKey::from_mnemonic(&phrase, "extra-secret").unwrap();
        assert_ne!(root.mesh_id(), with_pass.mesh_id());
        assert_ne!(root.recovery_pubkey(), with_pass.recovery_pubkey());

        let qr = root.to_seed_qr_uri();
        let (from_qr, phrase_from_qr) = MeshRootKey::from_seed_qr_uri(&qr, "").unwrap();
        assert_eq!(from_qr.mesh_id(), root.mesh_id());
        assert_eq!(*phrase_from_qr, *phrase);
    }

    #[test]
    fn file_key_vault_persists_keys_and_entropies() {
        let dir = tempfile::tempdir().unwrap();
        let vault = FileKeyVault::new(dir.path()).unwrap();

        let kp1 = vault.load_or_create_device_keys().unwrap();
        let kp2 = vault.load_or_create_device_keys().unwrap();
        assert_eq!(kp1.node_id(), kp2.node_id());
        assert_eq!(kp1.enc_pubkey(), kp2.enc_pubkey());

        let (root, _) = MeshRootKey::generate("").unwrap();
        let mesh_id = root.mesh_id();
        vault.store_sealed_root_entropy(&mesh_id, &root.entropy()).unwrap();
        assert_eq!(
            vault.load_sealed_root_entropy(&mesh_id).unwrap().map(|z| *z),
            Some(*root.entropy())
        );
        vault.purge_sealed_root_entropy(&mesh_id).unwrap();
        assert!(vault.load_sealed_root_entropy(&mesh_id).unwrap().is_none());

        let kid = [7u8; 16];
        let dkey = [42u8; 32];
        vault.store_data_epoch_key(&kid, &dkey).unwrap();
        assert_eq!(
            vault.load_data_epoch_key(&kid).unwrap().map(|z| *z),
            Some(dkey)
        );
    }

    #[test]
    fn detects_legacy_uuidv4_weak_key() {
        let mut fake = [0u8; 32];
        fake[6] = 0x4a;
        fake[8] = 0x9f;
        fake[22] = 0x41;
        fake[24] = 0xa2;
        assert!(DeviceKeypair::is_legacy_uuidv4_weak_key(&fake));
    }
}
