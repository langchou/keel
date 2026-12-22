use crate::extensions::grants::{manifest_network_cap, parse_approved_origins};
use crate::extensions::manifest::{
    is_valid_extension_id, normalize_http_origin, validate_setting_value, ExtError,
    ExtensionManifestV1, PendingOriginPrompt,
};
use crate::store::Store;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const MAX_STORAGE_BYTES: usize = 512 * 1024;
pub const MAX_STORAGE_KEYS: usize = 128;
pub const MAX_STORAGE_KEY_LEN: usize = 128;
pub const MAX_SETTINGS_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct SettingsUpdateOutcome {
    pub merged_settings: Map<String, Value>,
    pub pending_origin: Option<PendingOriginPrompt>,
}

/// Manages per-extension isolated `storage.json` (`<= 512 KiB`) and `settings.json` (`<= 64 KiB`)
/// under `<data_dir>/extensions-data/<ext_id>/` with per-extension serialization locks and atomic
/// tmp + rename writes.
pub struct ExtensionDataStore {
    data_dir: PathBuf,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl ExtensionDataStore {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn remove_extension_lock(&self, ext_id: &str) {
        let mut guard = self.locks.lock().unwrap_or_else(|p| p.into_inner());
        guard.remove(ext_id);
    }

    fn ext_lock(&self, ext_id: &str) -> Arc<Mutex<()>> {
        let mut guard = self.locks.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .entry(ext_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    fn ext_data_dir(&self, ext_id: &str) -> Result<PathBuf, ExtError> {
        if !is_valid_extension_id(ext_id) {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!("非法扩展 ID '{ext_id}'"),
            ));
        }
        Ok(self.data_dir.join("extensions-data").join(ext_id))
    }

    fn storage_path(&self, ext_id: &str) -> Result<PathBuf, ExtError> {
        Ok(self.ext_data_dir(ext_id)?.join("storage.json"))
    }

    fn settings_path(&self, ext_id: &str) -> Result<PathBuf, ExtError> {
        Ok(self.ext_data_dir(ext_id)?.join("settings.json"))
    }

    pub fn storage_get(&self, ext_id: &str, key: &str) -> Result<Value, ExtError> {
        validate_storage_key(key)?;
        let lock = self.ext_lock(ext_id);
        let _g = lock.lock().unwrap_or_else(|p| p.into_inner());
        let map = read_json_object(&self.storage_path(ext_id)?)?;
        Ok(map.get(key).cloned().unwrap_or(Value::Null))
    }

    pub fn storage_set(&self, ext_id: &str, key: &str, value: Value) -> Result<usize, ExtError> {
        validate_storage_key(key)?;
        let lock = self.ext_lock(ext_id);
        let _g = lock.lock().unwrap_or_else(|p| p.into_inner());
        let path = self.storage_path(ext_id)?;
        let mut map = read_json_object(&path)?;
        if !map.contains_key(key) && map.len() >= MAX_STORAGE_KEYS {
            return Err(ExtError::new(
                "ERR_QUOTA_EXCEEDED",
                format!("扩展 storage 键数量超出 {MAX_STORAGE_KEYS} 上限"),
            ));
        }
        map.insert(key.to_string(), value);
        let bytes = serde_json::to_vec(&Value::Object(map))
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("序列化 storage 失败: {e}")))?;
        if bytes.len() > MAX_STORAGE_BYTES {
            return Err(ExtError::new(
                "ERR_QUOTA_EXCEEDED",
                format!("扩展 storage 总大小超出 {MAX_STORAGE_BYTES} 字节上限"),
            ));
        }
        write_bytes_atomic(&path, &bytes)?;
        Ok(bytes.len())
    }

    pub fn storage_delete(&self, ext_id: &str, key: &str) -> Result<(), ExtError> {
        validate_storage_key(key)?;
        let lock = self.ext_lock(ext_id);
        let _g = lock.lock().unwrap_or_else(|p| p.into_inner());
        let path = self.storage_path(ext_id)?;
        if !path.exists() {
            return Ok(());
        }
        let mut map = read_json_object(&path)?;
        if map.remove(key).is_some() {
            let bytes = serde_json::to_vec(&Value::Object(map))
                .map_err(|e| ExtError::new("ERR_INTERNAL", format!("序列化 storage 失败: {e}")))?;
            write_bytes_atomic(&path, &bytes)?;
        }
        Ok(())
    }

    pub fn load_merged_settings(
        &self,
        ext_id: &str,
        manifest: &ExtensionManifestV1,
    ) -> Result<Map<String, Value>, ExtError> {
        let lock = self.ext_lock(ext_id);
        let _g = lock.lock().unwrap_or_else(|p| p.into_inner());
        let persisted = read_json_object(&self.settings_path(ext_id)?)?;
        Ok(merge_settings_with_defaults(manifest, &persisted))
    }

    pub fn settings_get(
        &self,
        ext_id: &str,
        manifest: &ExtensionManifestV1,
        key: Option<&str>,
    ) -> Result<Value, ExtError> {
        let merged = self.load_merged_settings(ext_id, manifest)?;
        if let Some(k) = key {
            if k.trim().is_empty() {
                return Err(ExtError::new("ERR_INVALID_PARAMS", "设置键名不能为空"));
            }
            Ok(serde_json::json!({
                "value": merged.get(k).cloned().unwrap_or(Value::Null)
            }))
        } else {
            Ok(Value::Object(merged))
        }
    }

    pub fn settings_set(
        &self,
        store: &Store,
        ext_id: &str,
        manifest: &ExtensionManifestV1,
        key: &str,
        value: Value,
    ) -> Result<SettingsUpdateOutcome, ExtError> {
        let field = manifest
            .settings
            .iter()
            .find(|f| f.key == key)
            .ok_or_else(|| {
                ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("扩展 '{}' 未声明设置项 '{key}'", manifest.id),
                )
            })?;
        validate_setting_value(field, &value)?;

        let merged_settings = {
            let lock = self.ext_lock(ext_id);
            let _g = lock.lock().unwrap_or_else(|p| p.into_inner());
            let path = self.settings_path(ext_id)?;
            let mut persisted = read_json_object(&path)?;
            persisted.insert(key.to_string(), value.clone());
            let bytes = serde_json::to_vec_pretty(&persisted)
                .map_err(|e| ExtError::new("ERR_INTERNAL", format!("序列化 settings 失败: {e}")))?;
            if bytes.len() > MAX_SETTINGS_BYTES {
                return Err(ExtError::new(
                    "ERR_QUOTA_EXCEEDED",
                    format!("扩展 settings 总大小超出 {MAX_SETTINGS_BYTES} 字节上限"),
                ));
            }
            write_bytes_atomic(&path, &bytes)?;
            merge_settings_with_defaults(manifest, &persisted)
        };

        let mut pending_origin = None;
        if field.format.as_deref() == Some("http-origin") {
            if let Some((allow_setting_origins, _, methods)) = manifest_network_cap(manifest) {
                if allow_setting_origins.iter().any(|k| k == key) {
                    if let Some(raw_origin) = value
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if let Ok(origin) = normalize_http_origin(raw_origin) {
                            let req_methods: Vec<String> = methods
                                .iter()
                                .map(|m| m.trim().to_ascii_uppercase())
                                .collect();
                            let grant_row = store.get_extension_grant(ext_id).ok().flatten();
                            let approved = parse_approved_origins(grant_row.as_ref());
                            let covered = approved.iter().any(|e| {
                                e.origin == origin
                                    && req_methods.iter().all(|m| {
                                        e.methods.iter().any(|em| em.eq_ignore_ascii_case(m))
                                    })
                            });
                            if !covered {
                                pending_origin = Some(PendingOriginPrompt {
                                    setting_key: key.to_string(),
                                    origin,
                                    methods: req_methods,
                                });
                            }
                        }
                    }
                }
            }
        }

        Ok(SettingsUpdateOutcome {
            merged_settings,
            pending_origin,
        })
    }

    pub fn purge_extension_data(&self, ext_id: &str) -> Result<bool, ExtError> {
        let dir = self.ext_data_dir(ext_id)?;
        let lock = self.ext_lock(ext_id);
        let _g = lock.lock().unwrap_or_else(|p| p.into_inner());
        if !dir.exists() {
            return Ok(false);
        }
        std::fs::remove_dir_all(&dir)
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("清理扩展数据目录失败: {e}")))?;
        Ok(true)
    }

    #[cfg(test)]
    pub fn active_lock_count(&self) -> usize {
        self.locks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }
}

fn validate_storage_key(key: &str) -> Result<(), ExtError> {
    if key.is_empty() || key.len() > MAX_STORAGE_KEY_LEN {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            format!("storage key 长度必须在 1..={MAX_STORAGE_KEY_LEN} 字节之间"),
        ));
    }
    Ok(())
}

fn merge_settings_with_defaults(
    manifest: &ExtensionManifestV1,
    persisted: &Map<String, Value>,
) -> Map<String, Value> {
    let mut merged = Map::new();
    for field in &manifest.settings {
        let val = persisted
            .get(&field.key)
            .filter(|v| validate_setting_value(field, v).is_ok())
            .cloned()
            .unwrap_or_else(|| field.default.clone());
        merged.insert(field.key.clone(), val);
    }
    merged
}

fn read_json_object(path: &Path) -> Result<Map<String, Value>, ExtError> {
    if !path.exists() {
        return Ok(Map::new());
    }
    let bytes = std::fs::read(path)
        .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展数据文件失败: {e}")))?;
    if bytes.is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Ok(Map::new()),
    }
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), ExtError> {
    let parent = path
        .parent()
        .ok_or_else(|| ExtError::new("ERR_INTERNAL", "无效数据路径"))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| ExtError::new("ERR_INTERNAL", format!("创建扩展数据目录失败: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }

    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("data.json");
    let tmp_path = parent.join(format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4()));
    {
        #[cfg(unix)]
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp_path)
                .map_err(|e| {
                    ExtError::new("ERR_INTERNAL", format!("创建临时数据文件失败: {e}"))
                })?
        };
        #[cfg(not(unix))]
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("创建临时数据文件失败: {e}")))?;
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp_path);
                ExtError::new("ERR_INTERNAL", format!("写入临时数据文件失败: {e}"))
            })?;
    }
    std::fs::rename(&tmp_path, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        ExtError::new("ERR_INTERNAL", format!("原子落盘扩展数据失败: {e}"))
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::manifest::parse_and_validate_manifest_bytes;
    use tempfile::TempDir;

    fn sample_manifest() -> ExtensionManifestV1 {
        let raw = r#"{
            "manifestVersion": 1,
            "id": "storage-sample",
            "name": "Storage Sample",
            "version": "1.0.0",
            "execution": "web-worker",
            "entry": { "worker": "worker.js" },
            "settings": [
                { "key": "baseUrl", "title": "Base URL", "type": "string", "format": "http-origin", "default": "" },
                { "key": "interval", "title": "Interval", "type": "integer", "minimum": 5, "maximum": 60, "default": 15 }
            ],
            "capabilities": [
                { "kind": "storage:own" },
                { "kind": "settings:own" },
                { "kind": "network:http", "allowSettingOrigins": ["baseUrl"], "methods": ["GET"] }
            ]
        }"#;
        parse_and_validate_manifest_bytes(raw.as_bytes(), None).unwrap()
    }

    #[test]
    fn test_storage_quota_and_settings_validation() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join(".keel");
        let store = Store::open_in_dir(data_dir.clone()).unwrap();
        let ds = ExtensionDataStore::new(data_dir);
        let manifest = sample_manifest();

        // Storage CRUD + 512 KiB quota
        let sz = ds
            .storage_set("storage-sample", "k1", Value::String("hello".into()))
            .unwrap();
        assert!(sz > 0);
        assert_eq!(
            ds.storage_get("storage-sample", "k1").unwrap(),
            Value::String("hello".into())
        );

        let huge = "a".repeat(MAX_STORAGE_BYTES + 10);
        assert_eq!(
            ds.storage_set("storage-sample", "big", Value::String(huge))
                .unwrap_err()
                .code,
            "ERR_QUOTA_EXCEEDED"
        );
        ds.storage_delete("storage-sample", "k1").unwrap();
        assert_eq!(ds.storage_get("storage-sample", "k1").unwrap(), Value::Null);

        // Settings defaults + range check + pending origin prompt
        let all = ds.settings_get("storage-sample", &manifest, None).unwrap();
        assert_eq!(all["interval"], 15);
        assert_eq!(all["baseUrl"], "");

        assert_eq!(
            ds.settings_set(
                &store,
                "storage-sample",
                &manifest,
                "interval",
                Value::from(999)
            )
            .unwrap_err()
            .code,
            "ERR_INVALID_PARAMS"
        );

        let out = ds
            .settings_set(
                &store,
                "storage-sample",
                &manifest,
                "baseUrl",
                Value::String("https://wiki.example.test".into()),
            )
            .unwrap();
        let pending = out.pending_origin.expect("pending origin emitted");
        assert_eq!(pending.setting_key, "baseUrl");
        assert_eq!(pending.origin, "https://wiki.example.test");
    }
}
