use crate::extensions::manifest::{ExtError, SecretProtectionKind};
use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

pub const MAX_SECRET_KEY_LEN: usize = 128;
pub const MAX_SECRET_VALUE_BYTES: usize = 16 * 1024;
pub const MAX_SECRETS_PER_EXTENSION: usize = 16;

const KEYRING_INDEX_USER: &str = "__keel_ext_key_index__";
const RESERVED_KEY_PREFIX: &str = "__keel_ext_";

pub trait SecretStoreBackend: Send + Sync {
    fn protection_kind(&self) -> SecretProtectionKind;
    fn get_secret(&self, ext_id: &str, key: &str) -> Result<Option<String>, ExtError>;
    fn set_secret(&self, ext_id: &str, key: &str, value: &str) -> Result<(), ExtError>;
    fn delete_secret(&self, ext_id: &str, key: &str) -> Result<(), ExtError>;
    fn purge_extension_secrets(&self, ext_id: &str) -> Result<bool, ExtError>;
}

pub fn validate_secret_key(key: &str) -> Result<&str, ExtError> {
    let trimmed = key.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_SECRET_KEY_LEN {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            format!("密钥 key 长度必须在 1..={MAX_SECRET_KEY_LEN} 字节之间"),
        ));
    }
    if trimmed.starts_with(RESERVED_KEY_PREFIX) {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            "密钥 key 不能使用内部保留前缀",
        ));
    }
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            "密钥 key 不允许包含控制字符",
        ));
    }
    Ok(trimmed)
}

pub fn validate_secret_value(value: &str) -> Result<(), ExtError> {
    if value.len() > MAX_SECRET_VALUE_BYTES {
        return Err(ExtError::new(
            "ERR_QUOTA_EXCEEDED",
            format!("单个密钥体积超出 {} 字节上限", MAX_SECRET_VALUE_BYTES),
        ));
    }
    Ok(())
}

fn keyring_service_name(ext_id: &str) -> String {
    format!("dev.keel.ade.ext.{ext_id}")
}

/// Production backend backed by OS native Keychain / Credential Manager / Secret Service.
/// Never falls back to plaintext files on disk; reports `SecretProtectionKind::Unavailable`
/// and `ERR_KEYRING_UNAVAILABLE` whenever OS credential storage cannot be accessed.
pub struct OsKeyringBackend {
    index_lock: Mutex<()>,
}

impl OsKeyringBackend {
    pub fn new() -> Self {
        Self {
            index_lock: Mutex::new(()),
        }
    }

    fn load_key_index(&self, service: &str) -> Result<BTreeSet<String>, ExtError> {
        let entry = keyring::Entry::new(service, KEYRING_INDEX_USER).map_err(|_| {
            ExtError::new("ERR_KEYRING_UNAVAILABLE", "系统原生钥匙串当前不可用")
        })?;
        match entry.get_password() {
            Ok(raw) => Ok(serde_json::from_str::<BTreeSet<String>>(&raw).unwrap_or_default()),
            Err(keyring::Error::NoEntry) => Ok(BTreeSet::new()),
            Err(err) => Err(map_keyring_err(err)),
        }
    }

    fn save_key_index(&self, service: &str, keys: &BTreeSet<String>) -> Result<(), ExtError> {
        let entry = keyring::Entry::new(service, KEYRING_INDEX_USER).map_err(|_| {
            ExtError::new("ERR_KEYRING_UNAVAILABLE", "系统原生钥匙串当前不可用")
        })?;
        if keys.is_empty() {
            match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(err) => Err(map_keyring_err(err)),
            }
        } else {
            let serialized = serde_json::to_string(keys).unwrap_or_else(|_| "[]".to_string());
            entry.set_password(&serialized).map_err(map_keyring_err)
        }
    }
}

impl Default for OsKeyringBackend {
    fn default() -> Self {
        Self::new()
    }
}

fn map_keyring_err(err: keyring::Error) -> ExtError {
    match err {
        keyring::Error::NoStorageAccess(_)
        | keyring::Error::PlatformFailure(_)
        | keyring::Error::BadEncoding(_) => ExtError::new(
            "ERR_KEYRING_UNAVAILABLE",
            "系统原生钥匙串不可读写，已拒绝明文落盘",
        ),
        keyring::Error::TooLong(_, _) => ExtError::new(
            "ERR_QUOTA_EXCEEDED",
            "密钥内容超出系统钥匙串条目长度限制",
        ),
        keyring::Error::Invalid(_, _) => {
            ExtError::new("ERR_INVALID_PARAMS", "密钥标识不符合系统钥匙串规范")
        }
        _ => ExtError::new("ERR_KEYRING_UNAVAILABLE", "系统原生钥匙串访问失败"),
    }
}

impl SecretStoreBackend for OsKeyringBackend {
    fn protection_kind(&self) -> SecretProtectionKind {
        let Ok(entry) = keyring::Entry::new("dev.keel.ade.ext.__probe__", "__availability__")
        else {
            return SecretProtectionKind::Unavailable;
        };
        match entry.get_password() {
            Ok(_) | Err(keyring::Error::NoEntry) => SecretProtectionKind::OsKeyring,
            Err(_) => SecretProtectionKind::Unavailable,
        }
    }

    fn get_secret(&self, ext_id: &str, key: &str) -> Result<Option<String>, ExtError> {
        let clean_key = validate_secret_key(key)?;
        let service = keyring_service_name(ext_id);
        let entry = keyring::Entry::new(&service, clean_key).map_err(map_keyring_err)?;
        match entry.get_password() {
            Ok(val) => Ok(Some(val)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(map_keyring_err(err)),
        }
    }

    fn set_secret(&self, ext_id: &str, key: &str, value: &str) -> Result<(), ExtError> {
        let clean_key = validate_secret_key(key)?;
        validate_secret_value(value)?;
        let service = keyring_service_name(ext_id);
        let _guard = self.index_lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut keys = self.load_key_index(&service)?;
        if !keys.contains(clean_key) && keys.len() >= MAX_SECRETS_PER_EXTENSION {
            return Err(ExtError::new(
                "ERR_QUOTA_EXCEEDED",
                format!("单个扩展最多允许保存 {MAX_SECRETS_PER_EXTENSION} 个密钥"),
            ));
        }
        let entry = keyring::Entry::new(&service, clean_key).map_err(map_keyring_err)?;
        entry.set_password(value).map_err(map_keyring_err)?;
        if keys.insert(clean_key.to_string()) {
            self.save_key_index(&service, &keys)?;
        }
        Ok(())
    }

    fn delete_secret(&self, ext_id: &str, key: &str) -> Result<(), ExtError> {
        let clean_key = validate_secret_key(key)?;
        let service = keyring_service_name(ext_id);
        let _guard = self.index_lock.lock().unwrap_or_else(|p| p.into_inner());
        let entry = keyring::Entry::new(&service, clean_key).map_err(map_keyring_err)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {}
            Err(err) => return Err(map_keyring_err(err)),
        }
        if let Ok(mut keys) = self.load_key_index(&service) {
            if keys.remove(clean_key) {
                let _ = self.save_key_index(&service, &keys);
            }
        }
        Ok(())
    }

    fn purge_extension_secrets(&self, ext_id: &str) -> Result<bool, ExtError> {
        let service = keyring_service_name(ext_id);
        let _guard = self.index_lock.lock().unwrap_or_else(|p| p.into_inner());
        let keys = match self.load_key_index(&service) {
            Ok(k) => k,
            Err(_) => return Ok(false),
        };
        let had_keys = !keys.is_empty();
        for key in &keys {
            if let Ok(entry) = keyring::Entry::new(&service, key) {
                let _ = entry.delete_credential();
            }
        }
        if had_keys {
            let _ = self.save_key_index(&service, &BTreeSet::new());
        }
        Ok(had_keys)
    }
}

/// In-memory keyring backend for unit tests (never touches OS Keychain or triggers prompts).
pub struct MemoryKeyringBackend {
    inner: Mutex<HashMap<String, HashMap<String, String>>>,
}

impl MemoryKeyringBackend {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }
}

impl Default for MemoryKeyringBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretStoreBackend for MemoryKeyringBackend {
    fn protection_kind(&self) -> SecretProtectionKind {
        SecretProtectionKind::OsKeyring
    }

    fn get_secret(&self, ext_id: &str, key: &str) -> Result<Option<String>, ExtError> {
        let clean_key = validate_secret_key(key)?;
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        Ok(guard
            .get(ext_id)
            .and_then(|m| m.get(clean_key))
            .cloned())
    }

    fn set_secret(&self, ext_id: &str, key: &str, value: &str) -> Result<(), ExtError> {
        let clean_key = validate_secret_key(key)?;
        validate_secret_value(value)?;
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let map = guard.entry(ext_id.to_string()).or_default();
        if !map.contains_key(clean_key) && map.len() >= MAX_SECRETS_PER_EXTENSION {
            return Err(ExtError::new(
                "ERR_QUOTA_EXCEEDED",
                format!("单个扩展最多允许保存 {MAX_SECRETS_PER_EXTENSION} 个密钥"),
            ));
        }
        map.insert(clean_key.to_string(), value.to_string());
        Ok(())
    }

    fn delete_secret(&self, ext_id: &str, key: &str) -> Result<(), ExtError> {
        let clean_key = validate_secret_key(key)?;
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(map) = guard.get_mut(ext_id) {
            map.remove(clean_key);
        }
        Ok(())
    }

    fn purge_extension_secrets(&self, ext_id: &str) -> Result<bool, ExtError> {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        Ok(guard.remove(ext_id).is_some_and(|m| !m.is_empty()))
    }
}

/// Mock unavailable backend for testing fail-closed behavior (zero plaintext fallback).
pub struct UnavailableKeyringBackend;

impl SecretStoreBackend for UnavailableKeyringBackend {
    fn protection_kind(&self) -> SecretProtectionKind {
        SecretProtectionKind::Unavailable
    }

    fn get_secret(&self, _ext_id: &str, key: &str) -> Result<Option<String>, ExtError> {
        let _ = validate_secret_key(key)?;
        Err(ExtError::new(
            "ERR_KEYRING_UNAVAILABLE",
            "系统原生钥匙串不可读写，已拒绝明文落盘",
        ))
    }

    fn set_secret(&self, _ext_id: &str, key: &str, value: &str) -> Result<(), ExtError> {
        let _ = validate_secret_key(key)?;
        validate_secret_value(value)?;
        Err(ExtError::new(
            "ERR_KEYRING_UNAVAILABLE",
            "系统原生钥匙串不可读写，已拒绝明文落盘",
        ))
    }

    fn delete_secret(&self, _ext_id: &str, key: &str) -> Result<(), ExtError> {
        let _ = validate_secret_key(key)?;
        Err(ExtError::new(
            "ERR_KEYRING_UNAVAILABLE",
            "系统原生钥匙串不可读写，已拒绝明文落盘",
        ))
    }

    fn purge_extension_secrets(&self, _ext_id: &str) -> Result<bool, ExtError> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_memory_keyring_crud_and_quotas() {
        let backend = MemoryKeyringBackend::new();
        assert_eq!(backend.protection_kind(), SecretProtectionKind::OsKeyring);
        assert_eq!(backend.get_secret("ext-a", "token").unwrap(), None);

        backend.set_secret("ext-a", "token", "secret-val").unwrap();
        assert_eq!(
            backend.get_secret("ext-a", "token").unwrap().as_deref(),
            Some("secret-val")
        );
        // Isolated by extension ID
        assert_eq!(backend.get_secret("ext-b", "token").unwrap(), None);

        // Oversized secret rejected
        let big = "x".repeat(MAX_SECRET_VALUE_BYTES + 1);
        assert_eq!(
            backend.set_secret("ext-a", "big", &big).unwrap_err().code,
            "ERR_QUOTA_EXCEEDED"
        );

        // Max 16 keys per extension
        for i in 1..MAX_SECRETS_PER_EXTENSION {
            backend
                .set_secret("ext-a", &format!("k{i}"), "v")
                .unwrap();
        }
        assert_eq!(
            backend
                .set_secret("ext-a", "k-overflow", "v")
                .unwrap_err()
                .code,
            "ERR_QUOTA_EXCEEDED"
        );

        // Delete is idempotent
        backend.delete_secret("ext-a", "token").unwrap();
        backend.delete_secret("ext-a", "token").unwrap();
        assert_eq!(backend.get_secret("ext-a", "token").unwrap(), None);

        backend.purge_extension_secrets("ext-a").unwrap();
        assert_eq!(backend.get_secret("ext-a", "k1").unwrap(), None);
    }

    #[test]
    fn test_unavailable_keyring_fails_closed() {
        let backend = UnavailableKeyringBackend;
        assert_eq!(backend.protection_kind(), SecretProtectionKind::Unavailable);
        assert_eq!(
            backend.set_secret("ext-a", "pat", "abc").unwrap_err().code,
            "ERR_KEYRING_UNAVAILABLE"
        );
        assert_eq!(
            backend.get_secret("ext-a", "pat").unwrap_err().code,
            "ERR_KEYRING_UNAVAILABLE"
        );
    }
}
