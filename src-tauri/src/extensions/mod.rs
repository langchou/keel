pub mod grants;
pub mod host_rpc;
pub mod http_proxy;
pub mod installer;
pub mod keyring_store;
pub mod manifest;
pub mod storage_settings;

use crate::extensions::grants::{
    approve_extension_capabilities, compute_capability_fingerprint, compute_pending_origins,
    manifest_network_cap, parse_approved_origins, parse_granted_capabilities, persist_origin_grant,
    preflight_origin_ssrf, resolve_grant_status,
};
use crate::extensions::host_rpc::ExtensionRateLimiter;
use crate::extensions::http_proxy::ExtHttpProxy;
use crate::extensions::installer::{
    manifest_to_keel_extension, remove_managed_files, ArchiveUpgradeInfo,
};
use crate::extensions::keyring_store::SecretStoreBackend;
use crate::extensions::manifest::{
    builtin_extension_ids, is_reserved_extension_id, is_valid_extension_id,
    load_and_validate_bundle, load_manifest_only, read_and_inline_panel_html, read_worker_bundle,
    ExtApproveOriginRequest, ExtBundlePayload, ExtBundleTarget, ExtError, ExtReadBundleRequest,
    ExtReloadResult, ExtRemoveRequest, ExtRemoveResult, ExtToggleRequest, ExtensionDescriptor,
    ExtensionGrantRecord, ExtensionGrantStatus, ExtensionManifestFormat, ExtensionManifestV1,
    ExtensionSourceKind, SecretProtectionKind,
};
use crate::extensions::storage_settings::ExtensionDataStore;
use crate::store::{ExtensionGrantRow, ExtensionStateRow, Store};
use crate::types::KeelExtension;
use anyhow::Result;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

const SECRET_PROTECTION_CACHE_TTL: Duration = Duration::from_secs(30);

/// Optional legacy manifest format for user-dropped extensions under `~/.keel/extensions/*.toml`.
#[derive(Debug, Deserialize)]
struct ExtensionManifestToml {
    id: String,
    name: String,
    category: String,
    #[serde(default = "default_local_author")]
    author: String,
    #[serde(default)]
    desc: String,
    #[serde(default = "default_true")]
    installed: bool,
    #[serde(default)]
    connected: Option<bool>,
    #[serde(default)]
    panel_enabled: Option<bool>,
    #[serde(default)]
    vendor_logo: Option<String>,
}

fn default_local_author() -> String {
    "local".into()
}

fn default_true() -> bool {
    true
}

/// Lightweight per-extension runtime context used by hot-path `ext_host_call`, `ext_read_bundle`,
/// and `ext_approve_origin` without triggering full directory scanning or bundle re-hashing.
#[derive(Debug, Clone)]
pub struct ExtensionRuntimeContext {
    pub state: ExtensionStateRow,
    pub manifest: ExtensionManifestV1,
    pub grant_status: ExtensionGrantStatus,
}

/// Multi-source Extension microkernel registry backed by SQLite (`extension_states` &
/// `extension_grants`), `~/.keel/extensions/`, in-memory manifest cache, OS native keyring,
/// and shared-pool controlled HTTP proxy.
pub struct ExtensionRegistry {
    store: Arc<Store>,
    data_store: Arc<ExtensionDataStore>,
    secret_store: Arc<dyn SecretStoreBackend>,
    http_proxy: Arc<ExtHttpProxy>,
    rate_limiter: Arc<ExtensionRateLimiter>,
    manifest_cache: RwLock<HashMap<String, ExtensionManifestV1>>,
    secret_protection_cache: RwLock<Option<(SecretProtectionKind, Instant)>>,
    initial_sync_done: AtomicBool,
}

impl ExtensionRegistry {
    pub fn new(store: Arc<Store>) -> Self {
        #[cfg(not(test))]
        let secret_store: Arc<dyn SecretStoreBackend> =
            Arc::new(keyring_store::OsKeyringBackend::new());
        #[cfg(test)]
        let secret_store: Arc<dyn SecretStoreBackend> =
            Arc::new(keyring_store::MemoryKeyringBackend::new());
        Self::with_secret_store(store, secret_store)
    }

    pub fn with_secret_store(
        store: Arc<Store>,
        secret_store: Arc<dyn SecretStoreBackend>,
    ) -> Self {
        let data_store = Arc::new(ExtensionDataStore::new(store.data_dir().clone()));
        Self {
            store,
            data_store,
            secret_store,
            http_proxy: Arc::new(ExtHttpProxy::new()),
            rate_limiter: Arc::new(ExtensionRateLimiter::new()),
            manifest_cache: RwLock::new(HashMap::new()),
            secret_protection_cache: RwLock::new(None),
            initial_sync_done: AtomicBool::new(false),
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn store_arc(&self) -> Arc<Store> {
        self.store.clone()
    }

    pub fn data_store(&self) -> &ExtensionDataStore {
        &self.data_store
    }

    pub fn data_store_arc(&self) -> Arc<ExtensionDataStore> {
        self.data_store.clone()
    }

    pub fn secret_store(&self) -> &dyn SecretStoreBackend {
        self.secret_store.as_ref()
    }

    pub fn secret_store_arc(&self) -> Arc<dyn SecretStoreBackend> {
        self.secret_store.clone()
    }

    pub fn http_proxy(&self) -> &ExtHttpProxy {
        &self.http_proxy
    }

    pub fn rate_limiter(&self) -> &ExtensionRateLimiter {
        &self.rate_limiter
    }

    fn cached_secret_protection(&self) -> SecretProtectionKind {
        if let Ok(guard) = self.secret_protection_cache.read() {
            if let Some((kind, ts)) = *guard {
                if ts.elapsed() < SECRET_PROTECTION_CACHE_TTL {
                    return kind;
                }
            }
        }
        let kind = self.secret_store.protection_kind();
        if let Ok(mut guard) = self.secret_protection_cache.write() {
            *guard = Some((kind, Instant::now()));
        }
        kind
    }

    fn cache_put_manifest(&self, manifest: &ExtensionManifestV1) {
        if let Ok(mut guard) = self.manifest_cache.write() {
            guard.insert(manifest.id.clone(), manifest.clone());
        }
    }

    fn cache_get_manifest(&self, ext_id: &str) -> Option<ExtensionManifestV1> {
        self.manifest_cache
            .read()
            .ok()
            .and_then(|g| g.get(ext_id).cloned())
    }

    fn cache_remove_manifest(&self, ext_id: &str) {
        if let Ok(mut guard) = self.manifest_cache.write() {
            guard.remove(ext_id);
        }
    }

    /// Fast O(1) runtime lookup for `ext_host_call`, `ext_read_bundle`, and `ext_approve_origin`.
    /// Performs ONLY primary-key SQLite lookups + in-memory manifest cache hit (zero directory scan,
    /// zero multi-MiB bundle reads/hashing, zero SQLite writes, zero OS Keychain probe).
    pub fn get_runtime_context(&self, ext_id: &str) -> Result<ExtensionRuntimeContext, ExtError> {
        let mut state = self
            .store
            .get_extension_state(ext_id)
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展状态失败: {e}")))?;
        if state.is_none() && !self.initial_sync_done.load(Ordering::Acquire) {
            // One-time cold-start fallback if `ext_list` has never run yet.
            let _ = self.sync_discovered_extensions()?;
            state = self
                .store
                .get_extension_state(ext_id)
                .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展状态失败: {e}")))?;
        }
        let state = state.ok_or_else(|| {
            ExtError::new("ERR_EXT_NOT_FOUND", format!("未找到扩展 '{ext_id}'"))
        })?;
        if state.manifest_format != ExtensionManifestFormat::BundleV1.as_str() {
            return Err(ExtError::new(
                "ERR_INVALID_BUNDLE_PATH",
                format!("扩展 '{ext_id}' 缺少合法 v1 清单"),
            ));
        }

        let manifest = if let Some(cached) = self.cache_get_manifest(ext_id) {
            cached
        } else {
            let source_path = state.source_path.as_deref().ok_or_else(|| {
                ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("扩展 '{ext_id}' 缺少源路径"))
            })?;
            let source_kind = ExtensionSourceKind::from_str_lossy(&state.source_kind);
            let expected_dir = (source_kind == ExtensionSourceKind::Directory).then_some(ext_id);
            let (parsed, _, _) = load_manifest_only(Path::new(source_path), expected_dir)?;
            if parsed.id != ext_id {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("清单 id '{}' 与注册 id '{}' 不一致", parsed.id, ext_id),
                ));
            }
            self.cache_put_manifest(&parsed);
            parsed
        };

        let grant_row = self
            .store
            .get_extension_grant(ext_id)
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取授权记录失败: {e}")))?;
        let fp = compute_capability_fingerprint(&manifest.id, &manifest.capabilities);
        let grant_status = resolve_grant_status(&manifest.capabilities, &fp, grant_row.as_ref());

        Ok(ExtensionRuntimeContext {
            state,
            manifest,
            grant_status,
        })
    }

    /* ── Legacy Compatibility API (`list_extensions`, `toggle_extension_install`, etc.) ── */

    pub fn list(&self) -> Result<Vec<KeelExtension>> {
        let _ = self.sync_discovered_extensions();
        self.store.list_extensions()
    }

    pub fn list_by_category(&self, category: &str) -> Result<Vec<KeelExtension>> {
        let all = self.list()?;
        Ok(all
            .into_iter()
            .filter(|e| e.category == category)
            .collect())
    }

    pub fn installed_panels(&self) -> Result<Vec<KeelExtension>> {
        let all = self.list()?;
        Ok(all
            .into_iter()
            .filter(|e| e.installed && e.panel_enabled == Some(true))
            .collect())
    }

    pub fn set_installed(&self, ext_id: &str, installed: bool) -> Result<KeelExtension> {
        if self.store.get_extension_state(ext_id)?.is_none() {
            let _ = self.sync_discovered_extensions();
        }
        self.store.toggle_extension_install(ext_id, installed)
    }

    pub fn set_connected(&self, ext_id: &str, connected: bool) -> Result<KeelExtension> {
        if self.store.get_extension_state(ext_id)?.is_none() {
            let _ = self.sync_discovered_extensions();
        }
        self.store.toggle_extension_connect(ext_id, connected)
    }

    /* ── Multi-Source Discovery & Descriptor Projection ── */

    pub fn list_descriptors(&self) -> Result<Vec<ExtensionDescriptor>, ExtError> {
        self.sync_discovered_extensions()
    }

    pub fn get_descriptor(&self, ext_id: &str) -> Result<ExtensionDescriptor, ExtError> {
        let all = self.sync_discovered_extensions()?;
        all.into_iter()
            .find(|d| d.id == ext_id)
            .ok_or_else(|| ExtError::new("ERR_EXT_NOT_FOUND", format!("未找到扩展 '{ext_id}'")))
    }

    fn has_shadowed_dir_entry(&self, ext_id: &str) -> bool {
        let ext_dir = self.store.data_dir().join("extensions");
        ext_dir.join(ext_id).join("keel-extension.json").is_file()
            || ext_dir.join(format!("{ext_id}.toml")).is_file()
    }

    fn is_managed_symlink(&self, ext_id: &str, source_kind: ExtensionSourceKind, source_path: Option<&str>) -> bool {
        match source_kind {
            ExtensionSourceKind::Directory => {
                let p = source_path
                    .map(PathBuf::from)
                    .unwrap_or_else(|| self.store.data_dir().join("extensions").join(ext_id));
                std::fs::symlink_metadata(&p)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false)
            }
            _ => false,
        }
    }

    fn build_descriptor_from_state(
        &self,
        state: &ExtensionStateRow,
        manifest: Option<ExtensionManifestV1>,
    ) -> Result<ExtensionDescriptor, ExtError> {
        let source_kind = ExtensionSourceKind::from_str_lossy(&state.source_kind);
        let secret_protection = self.cached_secret_protection();
        let grant = self
            .store
            .get_extension_grant(&state.ext_id)
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取授权记录失败: {e}")))?;

        if source_kind == ExtensionSourceKind::Builtin {
            let ext_row = self
                .store
                .list_extensions()
                .ok()
                .and_then(|all| all.into_iter().find(|e| e.id == state.ext_id));
            return Ok(ExtensionDescriptor {
                id: state.ext_id.clone(),
                name: ext_row
                    .as_ref()
                    .map(|e| e.name.clone())
                    .unwrap_or_else(|| state.ext_id.clone()),
                version: if state.version == "0.0.0" {
                    env!("CARGO_PKG_VERSION").to_string()
                } else {
                    state.version.clone()
                },
                category: ext_row
                    .as_ref()
                    .map(|e| e.category.clone())
                    .unwrap_or_else(|| "ADE 扩展".to_string()),
                author: ext_row
                    .as_ref()
                    .map(|e| e.author.clone())
                    .unwrap_or_else(|| "keel".to_string()),
                desc: ext_row.as_ref().map(|e| e.desc.clone()).unwrap_or_default(),
                vendor_logo: ext_row.as_ref().and_then(|e| e.vendor_logo.clone()),
                source_kind,
                manifest_format: ExtensionManifestFormat::Builtin,
                source_path: None,
                is_symlink: false,
                has_shadowed_directory: false,
                bundle_sha256: None,
                last_reloaded_at: state.last_reloaded_at.clone(),
                installed: state.installed,
                connected: ext_row.as_ref().and_then(|e| e.connected),
                panel_enabled: ext_row.as_ref().and_then(|e| e.panel_enabled),
                grant_status: ExtensionGrantStatus::NotRequired,
                capability_fingerprint: None,
                granted_capabilities: Vec::new(),
                approved_origins: Vec::new(),
                pending_origins: Vec::new(),
                secret_protection,
                manifest: None,
                load_error: None,
            });
        }

        let is_symlink = self.is_managed_symlink(&state.ext_id, source_kind, state.source_path.as_deref());
        let shadowed =
            source_kind == ExtensionSourceKind::LocalLink && self.has_shadowed_dir_entry(&state.ext_id);

        if let Some(m) = manifest {
            return Ok(self.build_v1_descriptor(
                state,
                m,
                source_kind,
                is_symlink,
                shadowed,
                grant.as_ref(),
                secret_protection,
            ));
        }

        let ext_row = self
            .store
            .list_extensions()
            .ok()
            .and_then(|all| all.into_iter().find(|e| e.id == state.ext_id));

        if state.manifest_format == ExtensionManifestFormat::TomlLegacy.as_str() {
            return Ok(ExtensionDescriptor {
                id: state.ext_id.clone(),
                name: ext_row
                    .as_ref()
                    .map(|e| e.name.clone())
                    .unwrap_or_else(|| state.ext_id.clone()),
                version: "0.0.0".to_string(),
                category: ext_row
                    .as_ref()
                    .map(|e| e.category.clone())
                    .unwrap_or_else(|| "ADE 扩展".to_string()),
                author: ext_row
                    .as_ref()
                    .map(|e| e.author.clone())
                    .unwrap_or_else(|| "local".to_string()),
                desc: ext_row.as_ref().map(|e| e.desc.clone()).unwrap_or_default(),
                vendor_logo: ext_row.as_ref().and_then(|e| e.vendor_logo.clone()),
                source_kind,
                manifest_format: ExtensionManifestFormat::TomlLegacy,
                source_path: state.source_path.clone(),
                is_symlink,
                has_shadowed_directory: false,
                bundle_sha256: None,
                last_reloaded_at: state.last_reloaded_at.clone(),
                installed: state.installed,
                connected: ext_row.as_ref().and_then(|e| e.connected),
                panel_enabled: ext_row.as_ref().and_then(|e| e.panel_enabled),
                grant_status: ExtensionGrantStatus::NotRequired,
                capability_fingerprint: None,
                granted_capabilities: Vec::new(),
                approved_origins: Vec::new(),
                pending_origins: Vec::new(),
                secret_protection,
                manifest: None,
                load_error: state.last_error.clone(),
            });
        }

        Ok(self.build_broken_descriptor(
            state,
            ext_row.as_ref(),
            source_kind,
            is_symlink,
            shadowed,
            grant.as_ref(),
            secret_protection,
            state
                .last_error
                .clone()
                .unwrap_or_else(|| "ERR_INVALID_BUNDLE_PATH: 清单加载失败".to_string()),
        ))
    }

    pub fn sync_discovered_extensions(&self) -> Result<Vec<ExtensionDescriptor>, ExtError> {
        let builtin_ids = builtin_extension_ids();
        let existing_exts = self
            .store
            .list_extensions()
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展表失败: {e}")))?;
        let existing_states = self
            .store
            .list_extension_states()
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展状态表失败: {e}")))?;
        let grants_map: HashMap<String, ExtensionGrantRow> = self
            .store
            .list_extension_grants()
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取授权表失败: {e}")))?
            .into_iter()
            .map(|g| (g.ext_id.clone(), g))
            .collect();

        let state_by_id: HashMap<String, ExtensionStateRow> = existing_states
            .into_iter()
            .map(|s| (s.ext_id.clone(), s))
            .collect();
        let ext_by_id: HashMap<String, KeelExtension> = existing_exts
            .into_iter()
            .map(|e| (e.id.clone(), e))
            .collect();

        let secret_protection = self.cached_secret_protection();
        let now = chrono::Utc::now().to_rfc3339();
        let mut descriptors: Vec<ExtensionDescriptor> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut local_link_ids: HashSet<String> = HashSet::new();
        let mut fresh_cache: HashMap<String, ExtensionManifestV1> = HashMap::new();

        // 1. Built-in extensions (always preserved, never removable)
        for ext in ext_by_id.values() {
            let is_builtin = builtin_ids.contains(&ext.id)
                || state_by_id
                    .get(&ext.id)
                    .is_some_and(|s| s.source_kind == ExtensionSourceKind::Builtin.as_str());
            if !is_builtin {
                continue;
            }
            let state_row = if let Some(s) = state_by_id.get(&ext.id) {
                s.clone()
            } else {
                let fresh = ExtensionStateRow {
                    ext_id: ext.id.clone(),
                    source_kind: ExtensionSourceKind::Builtin.as_str().to_string(),
                    manifest_format: ExtensionManifestFormat::Builtin.as_str().to_string(),
                    manifest_version: 1,
                    version: env!("CARGO_PKG_VERSION").to_string(),
                    installed: ext.installed,
                    source_path: None,
                    bundle_sha256: None,
                    installed_at: now.clone(),
                    enabled_at: ext.installed.then(|| now.clone()),
                    disabled_at: None,
                    last_reloaded_at: None,
                    last_error: None,
                    updated_at: now.clone(),
                };
                self.store
                    .upsert_discovered_extension(&fresh, ext)
                    .map_err(|e| {
                        ExtError::new("ERR_INTERNAL", format!("同步内置扩展状态失败: {e}"))
                    })?
            };
            seen_ids.insert(ext.id.clone());
            descriptors.push(ExtensionDescriptor {
                id: ext.id.clone(),
                name: ext.name.clone(),
                version: if state_row.version == "0.0.0" {
                    env!("CARGO_PKG_VERSION").to_string()
                } else {
                    state_row.version.clone()
                },
                category: ext.category.clone(),
                author: ext.author.clone(),
                desc: ext.desc.clone(),
                vendor_logo: ext.vendor_logo.clone(),
                source_kind: ExtensionSourceKind::Builtin,
                manifest_format: ExtensionManifestFormat::Builtin,
                source_path: None,
                is_symlink: false,
                has_shadowed_directory: false,
                bundle_sha256: None,
                last_reloaded_at: state_row.last_reloaded_at,
                installed: state_row.installed,
                connected: ext.connected,
                panel_enabled: ext.panel_enabled,
                grant_status: ExtensionGrantStatus::NotRequired,
                capability_fingerprint: None,
                granted_capabilities: Vec::new(),
                approved_origins: Vec::new(),
                pending_origins: Vec::new(),
                secret_protection,
                manifest: None,
                load_error: None,
            });
        }

        // Scan `~/.keel/extensions/` once for directory bundles and legacy TOMLs.
        let ext_dir = self.store.data_dir().join("extensions");
        let mut dir_bundle_entries: Vec<(String, PathBuf, bool)> = Vec::new();
        let mut dir_toml_entries: Vec<PathBuf> = Vec::new();
        if ext_dir.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&ext_dir) {
                let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|x| x.path())).collect();
                entries.sort();
                for path in entries {
                    let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    if fname.starts_with('.') {
                        continue;
                    }
                    let is_symlink = std::fs::symlink_metadata(&path)
                        .map(|m| m.file_type().is_symlink())
                        .unwrap_or(false);
                    if path.is_dir() && path.join("keel-extension.json").is_file() {
                        dir_bundle_entries.push((fname.to_string(), path, is_symlink));
                    } else if path.is_file()
                        && path.extension().and_then(|s| s.to_str()) == Some("toml")
                    {
                        dir_toml_entries.push(path);
                    }
                }
            }
        }
        let dir_bundle_ids: HashSet<String> = dir_bundle_entries
            .iter()
            .map(|(name, _, _)| name.clone())
            .collect();

        // 2. Persisted `local_link` developer mounts (highest precedence over ~/.keel/extensions/<id>)
        for state in state_by_id.values() {
            if state.source_kind != ExtensionSourceKind::LocalLink.as_str() {
                continue;
            }
            if is_reserved_extension_id(&state.ext_id) || seen_ids.contains(&state.ext_id) {
                continue;
            }
            local_link_ids.insert(state.ext_id.clone());
            seen_ids.insert(state.ext_id.clone());
            let shadowed = dir_bundle_ids.contains(&state.ext_id)
                || ext_dir.join(format!("{}.toml", state.ext_id)).is_file();
            let grant = grants_map.get(&state.ext_id);

            let Some(ref src_path_str) = state.source_path else {
                descriptors.push(self.build_broken_descriptor(
                    state,
                    ext_by_id.get(&state.ext_id),
                    ExtensionSourceKind::LocalLink,
                    false,
                    shadowed,
                    grant,
                    secret_protection,
                    "开发目录不存在".to_string(),
                ));
                continue;
            };
            let src_path = Path::new(src_path_str);
            if !src_path.is_dir() {
                let msg = "开发目录不存在".to_string();
                let mut updated = state.clone();
                if updated.last_error.as_deref() != Some(msg.as_str()) {
                    updated.last_error = Some(msg.clone());
                    updated.updated_at = now.clone();
                    let _ = self.store.save_extension_state(&updated, None);
                }
                descriptors.push(self.build_broken_descriptor(
                    &updated,
                    ext_by_id.get(&state.ext_id),
                    ExtensionSourceKind::LocalLink,
                    false,
                    shadowed,
                    grant,
                    secret_protection,
                    msg,
                ));
                continue;
            }

            // Passive sync reads ONLY `keel-extension.json` (preserving stored `bundle_sha256`
            // so `ext_reload` accurately reports `bundle_changed = true` after rebuilds!).
            match load_manifest_only(src_path, None) {
                Ok((manifest, _, _)) if manifest.id == state.ext_id => {
                    fresh_cache.insert(manifest.id.clone(), manifest.clone());
                    let saved = if state.version != manifest.version || state.last_error.is_some() {
                        let mut next_state = state.clone();
                        next_state.version = manifest.version.clone();
                        next_state.last_error = None;
                        next_state.updated_at = now.clone();
                        let ext_row = manifest_to_keel_extension(&manifest, next_state.installed);
                        self.store
                            .upsert_discovered_extension(&next_state, &ext_row)
                            .unwrap_or(next_state)
                    } else {
                        state.clone()
                    };
                    descriptors.push(self.build_v1_descriptor(
                        &saved,
                        manifest,
                        ExtensionSourceKind::LocalLink,
                        false,
                        shadowed,
                        grant,
                        secret_protection,
                    ));
                }
                Ok((manifest, _, _)) => {
                    let msg = format!(
                        "ERR_INVALID_PARAMS: 开发目录清单 id '{}' 与注册 id '{}' 不一致",
                        manifest.id, state.ext_id
                    );
                    let mut updated = state.clone();
                    if updated.last_error.as_deref() != Some(msg.as_str()) {
                        updated.last_error = Some(msg.clone());
                        updated.updated_at = now.clone();
                        let _ = self.store.save_extension_state(&updated, None);
                    }
                    descriptors.push(self.build_broken_descriptor(
                        &updated,
                        ext_by_id.get(&state.ext_id),
                        ExtensionSourceKind::LocalLink,
                        false,
                        shadowed,
                        grant,
                        secret_protection,
                        msg,
                    ));
                }
                Err(err) => {
                    let msg = err.to_ipc_string();
                    let mut updated = state.clone();
                    if updated.last_error.as_deref() != Some(msg.as_str()) {
                        updated.last_error = Some(msg.clone());
                        updated.updated_at = now.clone();
                        let _ = self.store.save_extension_state(&updated, None);
                    }
                    descriptors.push(self.build_broken_descriptor(
                        &updated,
                        ext_by_id.get(&state.ext_id),
                        ExtensionSourceKind::LocalLink,
                        false,
                        shadowed,
                        grant,
                        secret_protection,
                        msg,
                    ));
                }
            }
        }

        // 3. Discovered `~/.keel/extensions/<id>/keel-extension.json` (`directory` or `archive`)
        for (dir_name, path, is_symlink) in dir_bundle_entries {
            if local_link_ids.contains(&dir_name)
                || seen_ids.contains(&dir_name)
                || is_reserved_extension_id(&dir_name)
            {
                continue;
            }
            let existing_state = state_by_id.get(&dir_name);
            let source_kind = if existing_state
                .is_some_and(|s| s.source_kind == ExtensionSourceKind::Archive.as_str())
                && !is_symlink
            {
                ExtensionSourceKind::Archive
            } else {
                ExtensionSourceKind::Directory
            };
            let grant = grants_map.get(&dir_name);
            // Store the managed `~/.keel/extensions/<id>` path for `directory` entries so
            // retargeting a symlink works seamlessly on `ext_reload` (P1-3).
            let managed_source_path = path.to_string_lossy().to_string();

            let load_result = if existing_state.is_some_and(|s| s.bundle_sha256.is_some()) {
                load_manifest_only(&path, Some(&dir_name)).map(|(m, _, _)| (m, None))
            } else {
                load_and_validate_bundle(&path, Some(&dir_name))
                    .map(|v| (v.manifest, Some(v.bundle_sha256)))
            };

            match load_result {
                Ok((manifest, initial_sha256)) => {
                    seen_ids.insert(manifest.id.clone());
                    fresh_cache.insert(manifest.id.clone(), manifest.clone());
                    let needs_write = match existing_state {
                        None => true,
                        Some(ex) => {
                            ex.source_kind != source_kind.as_str()
                                || ex.manifest_format != ExtensionManifestFormat::BundleV1.as_str()
                                || ex.version != manifest.version
                                || ex.source_path.as_deref() != Some(managed_source_path.as_str())
                                || ex.last_error.is_some()
                                || (ex.bundle_sha256.is_none() && initial_sha256.is_some())
                                || ext_by_id.get(&manifest.id).is_none_or(|e| {
                                    e.name != manifest.name
                                        || e.desc != manifest.description
                                        || e.category != manifest.category
                                })
                        }
                    };
                    let saved = if needs_write {
                        let state_in = ExtensionStateRow {
                            ext_id: manifest.id.clone(),
                            source_kind: source_kind.as_str().to_string(),
                            manifest_format: ExtensionManifestFormat::BundleV1.as_str().to_string(),
                            manifest_version: manifest.manifest_version as i64,
                            version: manifest.version.clone(),
                            // Security invariant: newly discovered external bundle_v1 extensions MUST
                            // default to `installed = false` until user explicitly enables & consents.
                            installed: false,
                            source_path: Some(managed_source_path),
                            bundle_sha256: initial_sha256,
                            installed_at: now.clone(),
                            enabled_at: None,
                            disabled_at: None,
                            last_reloaded_at: existing_state
                                .and_then(|s| s.last_reloaded_at.clone()),
                            last_error: None,
                            updated_at: now.clone(),
                        };
                        let ext_row = manifest_to_keel_extension(&manifest, false);
                        self.store
                            .upsert_discovered_extension(&state_in, &ext_row)
                            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("同步扩展失败: {e}")))?
                    } else {
                        existing_state.unwrap().clone()
                    };
                    descriptors.push(self.build_v1_descriptor(
                        &saved,
                        manifest,
                        source_kind,
                        is_symlink,
                        false,
                        grant,
                        secret_protection,
                    ));
                }
                Err(err) => {
                    if !is_valid_extension_id(&dir_name) {
                        continue;
                    }
                    seen_ids.insert(dir_name.clone());
                    let msg = err.to_ipc_string();
                    let broken_state = ExtensionStateRow {
                        ext_id: dir_name.clone(),
                        source_kind: source_kind.as_str().to_string(),
                        manifest_format: ExtensionManifestFormat::BundleV1.as_str().to_string(),
                        manifest_version: 1,
                        version: existing_state
                            .map(|s| s.version.clone())
                            .unwrap_or_else(|| "0.0.0".to_string()),
                        installed: existing_state.map(|s| s.installed).unwrap_or(false),
                        source_path: Some(managed_source_path),
                        bundle_sha256: existing_state.and_then(|s| s.bundle_sha256.clone()),
                        installed_at: existing_state
                            .map(|s| s.installed_at.clone())
                            .unwrap_or_else(|| now.clone()),
                        enabled_at: existing_state.and_then(|s| s.enabled_at.clone()),
                        disabled_at: existing_state.and_then(|s| s.disabled_at.clone()),
                        last_reloaded_at: existing_state.and_then(|s| s.last_reloaded_at.clone()),
                        last_error: Some(msg.clone()),
                        updated_at: now.clone(),
                    };
                    // Persist broken directory/archive state so users can cleanly remove it via `ext_remove` (P1-5).
                    let should_save = existing_state
                        .is_none_or(|ex| ex.last_error.as_deref() != Some(msg.as_str()));
                    if should_save {
                        let _ = self.store.save_extension_state(&broken_state, None);
                    }
                    descriptors.push(self.build_broken_descriptor(
                        &broken_state,
                        ext_by_id.get(&dir_name),
                        source_kind,
                        is_symlink,
                        false,
                        grant,
                        secret_protection,
                        msg,
                    ));
                }
            }
        }

        // 4. Legacy `~/.keel/extensions/*.toml` manifests (when no bundle_v1 or local_link exists)
        for path in dir_toml_entries {
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(m) = toml::from_str::<ExtensionManifestToml>(&raw) else {
                continue;
            };
            let id = m.id.trim().to_string();
            if id.is_empty()
                || m.name.trim().is_empty()
                || is_reserved_extension_id(&id)
                || seen_ids.contains(&id)
            {
                continue;
            }
            seen_ids.insert(id.clone());
            let is_symlink = std::fs::symlink_metadata(&path)
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false);
            let path_str = path.to_string_lossy().to_string();
            let existing_state = state_by_id.get(&id);
            let needs_write = match existing_state {
                None => true,
                Some(ex) => {
                    ex.manifest_format != ExtensionManifestFormat::TomlLegacy.as_str()
                        || ex.source_path.as_deref() != Some(path_str.as_str())
                        || ext_by_id.get(&id).is_none_or(|e| {
                            e.name != m.name || e.desc != m.desc || e.category != m.category
                        })
                }
            };
            let saved = if needs_write {
                let ext_row = KeelExtension {
                    id: id.clone(),
                    name: m.name.clone(),
                    category: m.category.clone(),
                    author: m.author.clone(),
                    desc: m.desc.clone(),
                    installed: m.installed,
                    connected: m.connected,
                    panel_enabled: m.panel_enabled,
                    vendor_logo: m.vendor_logo.clone(),
                };
                let state_in = ExtensionStateRow {
                    ext_id: id.clone(),
                    source_kind: ExtensionSourceKind::Directory.as_str().to_string(),
                    manifest_format: ExtensionManifestFormat::TomlLegacy.as_str().to_string(),
                    manifest_version: 0,
                    version: "0.0.0".to_string(),
                    installed: m.installed,
                    source_path: Some(path_str),
                    bundle_sha256: None,
                    installed_at: now.clone(),
                    enabled_at: m.installed.then(|| now.clone()),
                    disabled_at: None,
                    last_reloaded_at: None,
                    last_error: None,
                    updated_at: now.clone(),
                };
                self.store
                    .upsert_discovered_extension(&state_in, &ext_row)
                    .map_err(|e| ExtError::new("ERR_INTERNAL", format!("同步 TOML 扩展失败: {e}")))?
            } else {
                existing_state.unwrap().clone()
            };

            descriptors.push(ExtensionDescriptor {
                id,
                name: m.name,
                version: "0.0.0".to_string(),
                category: m.category,
                author: m.author,
                desc: m.desc,
                vendor_logo: m.vendor_logo,
                source_kind: ExtensionSourceKind::Directory,
                manifest_format: ExtensionManifestFormat::TomlLegacy,
                source_path: saved.source_path,
                is_symlink,
                has_shadowed_directory: false,
                bundle_sha256: None,
                last_reloaded_at: saved.last_reloaded_at,
                installed: saved.installed,
                connected: m.connected,
                panel_enabled: m.panel_enabled,
                grant_status: ExtensionGrantStatus::NotRequired,
                capability_fingerprint: None,
                granted_capabilities: Vec::new(),
                approved_origins: Vec::new(),
                pending_origins: Vec::new(),
                secret_protection,
                manifest: None,
                load_error: None,
            });
        }

        // 5. Prune orphaned directory/archive SQLite records whose files were removed manually
        for state in state_by_id.values() {
            if !seen_ids.contains(&state.ext_id)
                && matches!(state.source_kind.as_str(), "directory" | "archive")
            {
                let _ = self.store.delete_extension_state(&state.ext_id);
                self.data_store.remove_extension_lock(&state.ext_id);
                self.http_proxy.remove_extension_state(&state.ext_id);
                self.rate_limiter.remove_extension_state(&state.ext_id);
            }
        }

        // Refresh in-memory manifest cache atomically and mark initial sync completed
        if let Ok(mut guard) = self.manifest_cache.write() {
            *guard = fresh_cache;
        }
        self.initial_sync_done.store(true, Ordering::Release);

        descriptors.sort_by(|a, b| {
            let rank = |k: ExtensionSourceKind| match k {
                ExtensionSourceKind::Builtin => 0u8,
                ExtensionSourceKind::LocalLink => 1,
                ExtensionSourceKind::Archive => 2,
                ExtensionSourceKind::Directory => 3,
                ExtensionSourceKind::GitUrl => 4,
            };
            rank(a.source_kind)
                .cmp(&rank(b.source_kind))
                .then_with(|| a.id.cmp(&b.id))
        });

        Ok(descriptors)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_v1_descriptor(
        &self,
        state: &ExtensionStateRow,
        manifest: ExtensionManifestV1,
        source_kind: ExtensionSourceKind,
        is_symlink: bool,
        has_shadowed_directory: bool,
        grant: Option<&ExtensionGrantRow>,
        secret_protection: SecretProtectionKind,
    ) -> ExtensionDescriptor {
        let fp = compute_capability_fingerprint(&manifest.id, &manifest.capabilities);
        let grant_status = resolve_grant_status(&manifest.capabilities, &fp, grant);
        let granted_capabilities = parse_granted_capabilities(grant);
        let approved_origins = parse_approved_origins(grant);
        let merged_settings = self
            .data_store
            .load_merged_settings(&manifest.id, &manifest)
            .unwrap_or_default();
        let pending_origins =
            compute_pending_origins(&manifest, &merged_settings, &approved_origins);

        ExtensionDescriptor {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            category: manifest.category.clone(),
            author: manifest.author.clone(),
            desc: manifest.description.clone(),
            vendor_logo: manifest.vendor_logo.clone(),
            source_kind,
            manifest_format: ExtensionManifestFormat::BundleV1,
            source_path: state.source_path.clone(),
            is_symlink,
            has_shadowed_directory,
            bundle_sha256: state.bundle_sha256.clone(),
            last_reloaded_at: state.last_reloaded_at.clone(),
            installed: state.installed,
            connected: None,
            panel_enabled: manifest.stage_tab.as_ref().map(|_| true),
            grant_status,
            capability_fingerprint: Some(fp),
            granted_capabilities,
            approved_origins,
            pending_origins,
            secret_protection,
            manifest: Some(manifest),
            load_error: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_broken_descriptor(
        &self,
        state: &ExtensionStateRow,
        ext_row: Option<&KeelExtension>,
        source_kind: ExtensionSourceKind,
        is_symlink: bool,
        has_shadowed_directory: bool,
        grant: Option<&ExtensionGrantRow>,
        secret_protection: SecretProtectionKind,
        error_msg: String,
    ) -> ExtensionDescriptor {
        ExtensionDescriptor {
            id: state.ext_id.clone(),
            name: ext_row
                .map(|e| e.name.clone())
                .unwrap_or_else(|| state.ext_id.clone()),
            version: state.version.clone(),
            category: ext_row
                .map(|e| e.category.clone())
                .unwrap_or_else(|| "ADE 扩展".to_string()),
            author: ext_row
                .map(|e| e.author.clone())
                .unwrap_or_else(|| "local".to_string()),
            desc: ext_row.map(|e| e.desc.clone()).unwrap_or_default(),
            vendor_logo: ext_row.and_then(|e| e.vendor_logo.clone()),
            source_kind,
            manifest_format: ExtensionManifestFormat::from_str_lossy(&state.manifest_format),
            source_path: state.source_path.clone(),
            is_symlink,
            has_shadowed_directory,
            bundle_sha256: state.bundle_sha256.clone(),
            last_reloaded_at: state.last_reloaded_at.clone(),
            installed: state.installed,
            connected: None,
            panel_enabled: None,
            grant_status: ExtensionGrantStatus::GrantPending,
            capability_fingerprint: None,
            granted_capabilities: parse_granted_capabilities(grant),
            approved_origins: parse_approved_origins(grant),
            pending_origins: Vec::new(),
            secret_protection,
            manifest: None,
            load_error: Some(error_msg),
        }
    }

    /* ── Lifecycle Operations (backed by Tauri IPC `ext_*`) ── */

    pub fn toggle_extension(&self, req: ExtToggleRequest) -> Result<ExtensionDescriptor, ExtError> {
        let mut state = self
            .store
            .get_extension_state(&req.ext_id)
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展状态失败: {e}")))?;
        if state.is_none() {
            let _ = self.sync_discovered_extensions()?;
            state = self
                .store
                .get_extension_state(&req.ext_id)
                .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展状态失败: {e}")))?;
        }
        let state = state.ok_or_else(|| {
            ExtError::new("ERR_EXT_NOT_FOUND", format!("未找到扩展 '{}'", req.ext_id))
        })?;

        let mut loaded_manifest: Option<ExtensionManifestV1> = None;
        if state.manifest_format == ExtensionManifestFormat::BundleV1.as_str() {
            if let Some(ref err) = state.last_error {
                if req.installed {
                    return Err(ExtError::new(
                        "ERR_INVALID_BUNDLE_PATH",
                        format!("扩展清单存在错误，无法启用: {err}"),
                    ));
                }
            }
            if let Ok(ctx) = self.get_runtime_context(&req.ext_id) {
                if req.installed && ctx.grant_status == ExtensionGrantStatus::GrantPending {
                    if !req.approve_capabilities {
                        return Err(ExtError::new(
                            "ERR_CAPABILITY_RECONSENT_REQUIRED",
                            format!("启用扩展 '{}' 前需确认其声明的权限清单", req.ext_id),
                        ));
                    }
                    approve_extension_capabilities(&self.store, &ctx.manifest)?;
                }
                loaded_manifest = Some(ctx.manifest);
            } else if req.installed {
                return Err(ExtError::new(
                    "ERR_INVALID_BUNDLE_PATH",
                    "缺少合法的 v1 扩展清单",
                ));
            }
        }

        self.store
            .toggle_extension_install(&req.ext_id, req.installed)
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("切换扩展启用状态失败: {e}")))?;
        let updated_state = self
            .store
            .get_extension_state(&req.ext_id)
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展状态失败: {e}")))?
            .ok_or_else(|| {
                ExtError::new("ERR_EXT_NOT_FOUND", format!("未找到扩展 '{}'", req.ext_id))
            })?;
        self.build_descriptor_from_state(&updated_state, loaded_manifest)
    }

    pub fn link_dev_dir(&self, path: &str) -> Result<ExtensionDescriptor, ExtError> {
        let (state, manifest) = installer::link_dev_dir(&self.store, path)?;
        self.cache_put_manifest(&manifest);
        self.build_descriptor_from_state(&state, Some(manifest))
    }

    pub fn install_archive(&self, archive_path: &str) -> Result<ExtensionDescriptor, ExtError> {
        let (desc, _) = self.install_archive_with_info(archive_path)?;
        Ok(desc)
    }

    pub fn install_archive_with_info(
        &self,
        archive_path: &str,
    ) -> Result<(ExtensionDescriptor, Option<ArchiveUpgradeInfo>), ExtError> {
        let (state, manifest, upgrade_info) = installer::install_archive(&self.store, archive_path)?;
        self.cache_put_manifest(&manifest);
        let desc = self.build_descriptor_from_state(&state, Some(manifest))?;
        Ok((desc, upgrade_info))
    }

    pub fn reload_extension(&self, ext_id: &str) -> Result<ExtReloadResult, ExtError> {
        // Capture persisted state BEFORE any directory scan so `bundle_changed` accurately
        // compares against the previously loaded digest.
        let existing_before = self
            .store
            .get_extension_state(ext_id)
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展状态失败: {e}")))?;
        let state = match existing_before {
            Some(s) => s,
            None => {
                let _ = self.sync_discovered_extensions()?;
                self.store
                    .get_extension_state(ext_id)
                    .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展状态失败: {e}")))?
                    .ok_or_else(|| {
                        ExtError::new("ERR_EXT_NOT_FOUND", format!("未找到扩展 '{ext_id}'"))
                    })?
            }
        };

        let source_kind = ExtensionSourceKind::from_str_lossy(&state.source_kind);
        if source_kind == ExtensionSourceKind::Builtin {
            let descriptor = self.build_descriptor_from_state(&state, None)?;
            return Ok(ExtReloadResult {
                descriptor,
                bundle_changed: false,
                reconsent_required: false,
                previous_capabilities: Vec::new(),
            });
        }
        if source_kind == ExtensionSourceKind::GitUrl {
            return Err(ExtError::new(
                "ERR_SOURCE_KIND_UNSUPPORTED",
                "暂不支持重载 git_url 来源扩展",
            ));
        }

        // Handle legacy `.toml` extensions explicitly instead of failing directory checks (P1-3).
        if state.manifest_format == ExtensionManifestFormat::TomlLegacy.as_str() {
            let source_path_str = state.source_path.as_deref().ok_or_else(|| {
                ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("扩展 '{ext_id}' 缺少源路径"))
            })?;
            let raw = std::fs::read_to_string(source_path_str).map_err(|e| {
                ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("读取 TOML 清单失败: {e}"))
            })?;
            let m = toml::from_str::<ExtensionManifestToml>(&raw).map_err(|e| {
                ExtError::new("ERR_INVALID_PARAMS", format!("解析 TOML 清单失败: {e}"))
            })?;
            let now = chrono::Utc::now().to_rfc3339();
            let mut next_state = state.clone();
            next_state.last_reloaded_at = Some(now.clone());
            next_state.last_error = None;
            next_state.updated_at = now;
            let ext_row = KeelExtension {
                id: ext_id.to_string(),
                name: m.name,
                category: m.category,
                author: m.author,
                desc: m.desc,
                installed: next_state.installed,
                connected: m.connected,
                panel_enabled: m.panel_enabled,
                vendor_logo: m.vendor_logo,
            };
            self.store
                .save_extension_state(&next_state, Some(&ext_row))
                .map_err(|e| ExtError::new("ERR_INTERNAL", format!("保存 TOML 重载状态失败: {e}")))?;
            let descriptor = self.build_descriptor_from_state(&next_state, None)?;
            return Ok(ExtReloadResult {
                descriptor,
                bundle_changed: true,
                reconsent_required: false,
                previous_capabilities: Vec::new(),
            });
        }

        let source_path_str = state.source_path.as_deref().ok_or_else(|| {
            ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("扩展 '{ext_id}' 缺少源路径"))
        })?;
        let expected_dir = (source_kind == ExtensionSourceKind::Directory).then_some(ext_id);
        let validated = load_and_validate_bundle(Path::new(source_path_str), expected_dir)?;
        if validated.manifest.id != ext_id {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!(
                    "重载失败：清单 id '{}' 与已注册扩展 '{}' 不一致",
                    validated.manifest.id, ext_id
                ),
            ));
        }

        let bundle_changed =
            state.bundle_sha256.as_deref() != Some(validated.bundle_sha256.as_str());
        let grant_row = self.store.get_extension_grant(ext_id).ok().flatten();
        let previous_capabilities = parse_granted_capabilities(grant_row.as_ref());
        let new_fp =
            compute_capability_fingerprint(&validated.manifest.id, &validated.manifest.capabilities);
        let new_grant_status =
            resolve_grant_status(&validated.manifest.capabilities, &new_fp, grant_row.as_ref());
        let reconsent_required = new_grant_status == ExtensionGrantStatus::GrantPending
            && !validated.manifest.capabilities.is_empty()
            && (state.installed || grant_row.is_some());

        let now = chrono::Utc::now().to_rfc3339();
        // Preserve managed `~/.keel/extensions/<id>` path for `directory` entries (P1-3).
        let persisted_source_path = if source_kind == ExtensionSourceKind::Directory {
            Some(source_path_str.to_string())
        } else {
            Some(validated.ext_root_real.to_string_lossy().to_string())
        };
        let updated_state = ExtensionStateRow {
            ext_id: state.ext_id,
            source_kind: state.source_kind,
            manifest_format: ExtensionManifestFormat::BundleV1.as_str().to_string(),
            manifest_version: validated.manifest.manifest_version as i64,
            version: validated.manifest.version.clone(),
            installed: state.installed,
            source_path: persisted_source_path,
            bundle_sha256: Some(validated.bundle_sha256),
            installed_at: state.installed_at,
            enabled_at: state.enabled_at,
            disabled_at: state.disabled_at,
            last_reloaded_at: Some(now.clone()),
            last_error: None,
            updated_at: now,
        };
        let ext_row = manifest_to_keel_extension(&validated.manifest, updated_state.installed);
        self.store
            .save_extension_state(&updated_state, Some(&ext_row))
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("保存重载状态失败: {e}")))?;

        self.cache_put_manifest(&validated.manifest);
        let descriptor =
            self.build_descriptor_from_state(&updated_state, Some(validated.manifest))?;
        Ok(ExtReloadResult {
            descriptor,
            bundle_changed,
            reconsent_required,
            previous_capabilities,
        })
    }

    pub fn remove_extension(&self, req: ExtRemoveRequest) -> Result<ExtRemoveResult, ExtError> {
        let mut state = self
            .store
            .get_extension_state(&req.ext_id)
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展状态失败: {e}")))?;
        if state.is_none() {
            let _ = self.sync_discovered_extensions()?;
            state = self
                .store
                .get_extension_state(&req.ext_id)
                .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展状态失败: {e}")))?;
        }
        let state = state.ok_or_else(|| {
            ExtError::new("ERR_EXT_NOT_FOUND", format!("未找到扩展 '{}'", req.ext_id))
        })?;

        let source_kind = ExtensionSourceKind::from_str_lossy(&state.source_kind);
        let manifest_format = ExtensionManifestFormat::from_str_lossy(&state.manifest_format);

        let files_deleted = remove_managed_files(
            self.store.data_dir(),
            &req.ext_id,
            source_kind,
            manifest_format,
            state.source_path.as_deref(),
        )?;

        self.store
            .delete_extension_state(&req.ext_id)
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("删除扩展注册记录失败: {e}")))?;

        let mut data_purged = false;
        if req.purge_data_and_secrets {
            let had_grant = self
                .store
                .get_extension_grant(&req.ext_id)
                .ok()
                .flatten()
                .is_some();
            let _ = self.store.delete_extension_grant(&req.ext_id);
            let removed_data = if is_valid_extension_id(&req.ext_id) {
                self.data_store.purge_extension_data(&req.ext_id)?
            } else {
                false
            };
            let purged_secrets = self
                .secret_store
                .purge_extension_secrets(&req.ext_id)
                .unwrap_or(false);
            data_purged = had_grant || removed_data || purged_secrets;
        }

        // Prune all per-extension in-memory caches, locks, semaphores, and rate-limit buckets
        // AFTER `purge_extension_data` so its lock entry is never re-inserted.
        self.cache_remove_manifest(&req.ext_id);
        self.data_store.remove_extension_lock(&req.ext_id);
        self.http_proxy.remove_extension_state(&req.ext_id);
        self.rate_limiter.remove_extension_state(&req.ext_id);

        let fallback_descriptor = if source_kind == ExtensionSourceKind::LocalLink {
            self.get_descriptor(&req.ext_id).ok()
        } else {
            None
        };

        Ok(ExtRemoveResult {
            ext_id: req.ext_id,
            removed_source_kind: source_kind,
            files_deleted,
            data_purged,
            fallback_descriptor,
        })
    }

    pub async fn approve_origin(
        self: &Arc<Self>,
        req: ExtApproveOriginRequest,
    ) -> Result<ExtensionGrantRecord, ExtError> {
        let registry = self.clone();
        let ext_id = req.ext_id.clone();
        let manifest = tokio::task::spawn_blocking(move || {
            registry.get_runtime_context(&ext_id).map(|c| c.manifest)
        })
        .await
        .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展上下文任务异常: {e}")))??;

        if manifest_network_cap(&manifest).is_none() {
            return Err(ExtError::new(
                "ERR_CAPABILITY_DENIED",
                format!("扩展 '{}' 未声明 network:http 能力", manifest.id),
            ));
        }

        if !req.revoke {
            preflight_origin_ssrf(&req.origin).await?;
        }

        let store = self.store.clone();
        tokio::task::spawn_blocking(move || persist_origin_grant(&store, &manifest, &req))
            .await
            .map_err(|e| ExtError::new("ERR_INTERNAL", format!("保存域名授权任务异常: {e}")))?
    }

    pub fn read_bundle(&self, req: ExtReadBundleRequest) -> Result<ExtBundlePayload, ExtError> {
        let ctx = self.get_runtime_context(&req.ext_id)?;
        if !ctx.state.installed {
            return Err(ExtError::new(
                "ERR_EXT_DISABLED",
                format!("扩展 '{}' 当前未启用", req.ext_id),
            ));
        }
        if ctx.grant_status == ExtensionGrantStatus::GrantPending {
            return Err(ExtError::new(
                "ERR_CAPABILITY_RECONSENT_REQUIRED",
                format!("扩展 '{}' 需要重新确认权限后方可加载", req.ext_id),
            ));
        }
        let source_path = ctx.state.source_path.as_deref().ok_or_else(|| {
            ExtError::new("ERR_INVALID_BUNDLE_PATH", "扩展缺少源目录路径")
        })?;
        let ext_root_real = std::fs::canonicalize(source_path).map_err(|e| {
            ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("扩展源目录不可访问: {e}"))
        })?;

        let (entry_path, content, mime_type) = match req.target {
            ExtBundleTarget::Worker => {
                let rel = ctx.manifest.entry.worker.as_deref().ok_or_else(|| {
                    ExtError::new("ERR_INVALID_BUNDLE_PATH", "该扩展未声明 entry.worker")
                })?;
                let content = read_worker_bundle(&ext_root_real, rel)?;
                (rel.to_string(), content, "application/javascript".to_string())
            }
            ExtBundleTarget::Panel => {
                let rel = ctx.manifest.entry.panel.as_deref().ok_or_else(|| {
                    ExtError::new("ERR_INVALID_BUNDLE_PATH", "该扩展未声明 entry.panel")
                })?;
                let content = read_and_inline_panel_html(&ext_root_real, rel)?;
                (rel.to_string(), content, "text/html".to_string())
            }
        };

        let sha256 = hex::encode(Sha256::digest(content.as_bytes()));
        Ok(ExtBundlePayload {
            ext_id: ctx.manifest.id,
            version: ctx.manifest.version,
            target: req.target,
            entry_path,
            content,
            mime_type,
            sha256,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_extension_registry_categories_panels_and_local_manifests() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        let store = Arc::new(Store::open_in_dir(data_dir.clone())?);
        let registry = ExtensionRegistry::new(store);

        let all = registry.list()?;
        assert_eq!(all.len(), 1);

        let panels = registry.installed_panels()?;
        assert!(panels.iter().any(|e| e.id == "swarm-orchestrator"));
        assert!(!panels.iter().any(|e| e.id == "browser-stage"));

        // Drop a local TOML extension manifest whose filename differs from `id` (P1-5 regression)
        let ext_dir = data_dir.join("extensions");
        std::fs::create_dir_all(&ext_dir)?;
        std::fs::write(
            ext_dir.join("custom-name.toml"),
            r#"
id = "redis-explorer"
name = "Redis Explorer"
category = "MCP"
author = "local"
desc = "Inspect local Redis keys"
installed = true
panel_enabled = true
"#,
        )?;

        let with_local = registry.list()?;
        assert!(with_local.iter().any(|e| e.id == "redis-explorer"));
        let mcps = registry.list_by_category("MCP")?;
        assert!(mcps.iter().any(|e| e.id == "redis-explorer"));

        // Regression test: legacy TOML extension MUST persist and toggle cleanly (no `extension not found`)
        let disabled_toml = registry.set_installed("redis-explorer", false)?;
        assert!(!disabled_toml.installed);
        let re_listed = registry.list()?;
        assert!(
            !re_listed
                .iter()
                .find(|e| e.id == "redis-explorer")
                .unwrap()
                .installed
        );

        // Reload & remove custom-named TOML cleanly without resurrection
        let reloaded = registry.reload_extension("redis-explorer").unwrap();
        assert_eq!(reloaded.descriptor.id, "redis-explorer");
        let removed = registry
            .remove_extension(ExtRemoveRequest {
                ext_id: "redis-explorer".into(),
                purge_data_and_secrets: false,
            })
            .unwrap();
        assert!(removed.files_deleted);
        assert!(!ext_dir.join("custom-name.toml").exists());
        assert!(registry
            .list_descriptors()
            .unwrap()
            .iter()
            .all(|d| d.id != "redis-explorer"));

        let toggled = registry.set_installed("swarm-orchestrator", false)?;
        assert!(!toggled.installed);

        Ok(())
    }

    #[test]
    fn test_bundle_v1_defaults_disabled_and_persists_across_reopen() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        let ext_root = data_dir.join("extensions").join("sample-notes");
        std::fs::create_dir_all(&ext_root)?;
        std::fs::write(
            ext_root.join("keel-extension.json"),
            r#"{
  "manifestVersion": 1,
  "id": "sample-notes",
  "name": "Sample Notes",
  "version": "1.0.0",
  "execution": "web-worker",
  "entry": { "worker": "worker.js" },
  "capabilities": [{ "kind": "storage:own" }]
}"#,
        )?;
        std::fs::write(ext_root.join("worker.js"), "self.postMessage('ready');")?;

        {
            let store = Arc::new(Store::open_in_dir(data_dir.clone())?);
            let reg = ExtensionRegistry::new(store);
            let list = reg.list_descriptors().unwrap();
            let desc = list.iter().find(|d| d.id == "sample-notes").unwrap();
            assert!(!desc.installed);
            assert_eq!(desc.grant_status, ExtensionGrantStatus::GrantPending);

            let err = reg
                .toggle_extension(ExtToggleRequest {
                    ext_id: "sample-notes".into(),
                    installed: true,
                    approve_capabilities: false,
                })
                .unwrap_err();
            assert_eq!(err.code, "ERR_CAPABILITY_RECONSENT_REQUIRED");

            let enabled = reg
                .toggle_extension(ExtToggleRequest {
                    ext_id: "sample-notes".into(),
                    installed: true,
                    approve_capabilities: true,
                })
                .unwrap();
            assert!(enabled.installed);
            assert_eq!(enabled.grant_status, ExtensionGrantStatus::Granted);

            let bundle = reg
                .read_bundle(ExtReadBundleRequest {
                    ext_id: "sample-notes".into(),
                    target: ExtBundleTarget::Worker,
                })
                .unwrap();
            assert_eq!(bundle.mime_type, "application/javascript");
            assert!(bundle.content.contains("postMessage"));
        }

        // Reopen Store from disk -> enabled state & grant MUST survive restart
        {
            let store = Arc::new(Store::open_in_dir(data_dir)?);
            let reg = ExtensionRegistry::new(store);
            let desc = reg.get_descriptor("sample-notes").unwrap();
            assert!(desc.installed);
            assert_eq!(desc.grant_status, ExtensionGrantStatus::Granted);
        }

        Ok(())
    }

    #[test]
    fn test_broken_directory_extension_can_be_removed() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        let broken_dir = data_dir.join("extensions").join("broken-ext");
        std::fs::create_dir_all(&broken_dir)?;
        std::fs::write(broken_dir.join("keel-extension.json"), "{ invalid json")?;

        let store = Arc::new(Store::open_in_dir(data_dir)?);
        let reg = ExtensionRegistry::new(store);
        let list = reg.list_descriptors().unwrap();
        let broken = list.iter().find(|d| d.id == "broken-ext").unwrap();
        assert!(broken.load_error.is_some());

        let removed = reg
            .remove_extension(ExtRemoveRequest {
                ext_id: "broken-ext".into(),
                purge_data_and_secrets: false,
            })
            .unwrap();
        assert!(removed.files_deleted);
        assert!(!broken_dir.exists());
        Ok(())
    }

    #[test]
    fn test_builtin_immutable_and_local_link_conflict_and_shadow_fallback() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        let store = Arc::new(Store::open_in_dir(data_dir.clone())?);
        let reg = ExtensionRegistry::new(store);

        let rm_builtin = reg
            .remove_extension(ExtRemoveRequest {
                ext_id: "swarm-orchestrator".into(),
                purge_data_and_secrets: false,
            })
            .unwrap_err();
        assert_eq!(rm_builtin.code, "ERR_BUILTIN_IMMUTABLE");

        let dir_ext = data_dir.join("extensions").join("shadow-ext");
        std::fs::create_dir_all(&dir_ext)?;
        std::fs::write(
            dir_ext.join("keel-extension.json"),
            r#"{
  "manifestVersion": 1,
  "id": "shadow-ext",
  "name": "Shadow Dir",
  "version": "1.0.0",
  "execution": "web-worker",
  "entry": { "worker": "worker.js" },
  "capabilities": []
}"#,
        )?;
        std::fs::write(dir_ext.join("worker.js"), "// dir v1")?;

        let dev_ext = tmp.path().join("dev-shadow-ext");
        std::fs::create_dir_all(&dev_ext)?;
        std::fs::write(
            dev_ext.join("keel-extension.json"),
            r#"{
  "manifestVersion": 1,
  "id": "shadow-ext",
  "name": "Shadow Dev",
  "version": "2.0.0",
  "execution": "web-worker",
  "entry": { "worker": "worker.js" },
  "capabilities": []
}"#,
        )?;
        std::fs::write(dev_ext.join("worker.js"), "// dev v2")?;

        let linked = reg.link_dev_dir(dev_ext.to_str().unwrap()).unwrap();
        assert_eq!(linked.source_kind, ExtensionSourceKind::LocalLink);
        assert!(linked.has_shadowed_directory);
        assert_eq!(linked.version, "2.0.0");

        let zip_path = tmp.path().join("shadow-ext.keel-ext");
        {
            use std::io::Write;
            let f = std::fs::File::create(&zip_path)?;
            let mut w = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            w.start_file("keel-extension.json", opts)?;
            w.write_all(std::fs::read(dev_ext.join("keel-extension.json"))?.as_slice())?;
            w.start_file("worker.js", opts)?;
            w.write_all(b"// archive")?;
            w.finish()?;
        }
        let conflict = reg
            .install_archive(zip_path.to_str().unwrap())
            .unwrap_err();
        assert_eq!(conflict.code, "ERR_CONFLICT_LOCAL_LINK");

        let removed = reg
            .remove_extension(ExtRemoveRequest {
                ext_id: "shadow-ext".into(),
                purge_data_and_secrets: false,
            })
            .unwrap();
        let fallback = removed.fallback_descriptor.expect("fallback to directory");
        assert_eq!(fallback.source_kind, ExtensionSourceKind::Directory);
        assert_eq!(fallback.version, "1.0.0");
        Ok(())
    }
}

#[cfg(test)]
mod firewall_taint {
    use crate::acp::AcpRouter;
    use crate::mcp_hub::tools::execute_tool;
    use crate::mcp_hub::SwarmRuntime;
    use crate::store::Store;
    use crate::traits::{NoopEventSink, StoreApi};
    use crate::types::{CreateBotTodoParams, CreateThreadRequest, MemoryQueryRequest};
    use serde_json::json;
    use std::sync::Arc;
    use tempfile::TempDir;

    #[tokio::test]
    async fn test_firewall_tainted_active_turn_child_inheritance_spoof_block_and_turn_isolation() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join(".keel");
        let store = Arc::new(Store::open_in_dir(data_dir.clone()).unwrap());
        let events = Arc::new(NoopEventSink);
        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let swarm = Arc::new(SwarmRuntime::new(store.clone(), acp, events));

        let fw_repo = store
            .add_repo(
                "fw-private".into(),
                tmp.path().join("fw-private").display().to_string(),
            )
            .unwrap();
        store.set_repo_firewall(&fw_repo.id, true).unwrap();
        let normal_repo = store
            .add_repo(
                "oss-public".into(),
                tmp.path().join("oss-public").display().to_string(),
            )
            .unwrap();

        let main_thread = store
            .create_thread(CreateThreadRequest {
                id: Some("thr-chief-taint-test".into()),
                slug: "总管 (@chief)".into(),
                repo: "global".into(),
                title_source: Some("user".into()),
                thread_source: Some("bot".into()),
                delegated_agent_handle: Some("@chief".into()),
            })
            .unwrap();

        store
            .set_thread_active_turn_firewall_tainted(&main_thread.id, true)
            .unwrap();
        assert!(store.is_thread_firewall_tainted(&main_thread.id).unwrap());

        // 1. Tainted active turn MUST block L1, L2, free-space L3, non-fw L3, AND spoofed `thread_id` bypass! (P0-2)
        let blocked_cases = [
            json!({ "tier": "L1", "scope": "*", "text": "leak to L1" }),
            json!({ "tier": "L1", "scope": "*", "text": "spoof thread_id bypass", "thread_id": "nonexistent-clean-thread" }),
            json!({ "tier": "L2", "scope": "cross-repo", "text": "leak to L2" }),
            json!({ "tier": "L3", "scope": "default", "text": "leak to free-space L3" }),
            json!({ "tier": "L3", "scope": normal_repo.id, "text": "leak to non-fw repo L3" }),
        ];
        for args in blocked_cases {
            let res = execute_tool(
                "memory_remember",
                &args,
                Some(&main_thread.id),
                &swarm,
                None,
            )
            .await;
            assert!(res.is_err(), "expected block for {args}");
            let msg = res.unwrap_err().to_string();
            assert!(
                msg.contains("firewall-tainted"),
                "unexpected error message: {msg}"
            );
        }
        // Also verify canonicalized `parent::swarm::worker` thread ID stays blocked! (P0-2)
        let swarm_worker_tid = format!("{}::swarm::worker-1", main_thread.id);
        let swarm_res = execute_tool(
            "memory_remember",
            &json!({ "tier": "L1", "scope": "*", "text": "swarm worker leak" }),
            Some(&swarm_worker_tid),
            &swarm,
            None,
        )
        .await;
        assert!(swarm_res.is_err());

        assert_eq!(
            store
                .query_memories(&MemoryQueryRequest::default())
                .unwrap()
                .len(),
            0
        );

        // 2. Writing L3 strictly scoped to a firewalled repo IS permitted even while tainted
        let ok_fw_l3 = execute_tool(
            "memory_remember",
            &json!({
                "tier": "L3",
                "scope": fw_repo.id,
                "source_repo": fw_repo.id,
                "text": "firewalled repo isolated note"
            }),
            Some(&main_thread.id),
            &swarm,
            None,
        )
        .await;
        assert!(ok_fw_l3.is_ok(), "{:?}", ok_fw_l3.err());
        assert_eq!(
            store
                .query_memories(&MemoryQueryRequest {
                    repo: Some(fw_repo.id.clone()),
                    ..Default::default()
                })
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store
                .query_memories(&MemoryQueryRequest::default())
                .unwrap()
                .len(),
            0
        );

        // 3. Create a child thread inheriting taint (via tainted parent/todo) and verify permanent taint
        let tainted_todo = store
            .bot_todo_create(CreateBotTodoParams {
                bot_id: "bot-chief".into(),
                bot_handle: "@chief".into(),
                bot_name: "总管".into(),
                thread_id: main_thread.id.clone(),
                repo_id: None,
                title: "受控外源任务".into(),
                acceptance_criteria: "不泄漏跨项目记忆".into(),
                status: Some("todo".into()),
                priority: Some("P1".into()),
                created_by: Some("system".into()),
                actor_id: Some("ext:sample".into()),
                actor_name: Some("扩展".into()),
                actor_handle: None,
                initial_body: None,
                child_thread_id: None,
                question_set_id: None,
                client_op_id: Some("ext:sample:taint-01".into()),
                firewall_tainted: true,
            })
            .unwrap();
        assert!(tainted_todo.detail.todo.firewall_tainted);

        let mut child = store
            .create_thread(CreateThreadRequest {
                id: Some("sub-tainted-child".into()),
                slug: "tainted-worker".into(),
                repo: "global".into(),
                ..Default::default()
            })
            .unwrap();
        child.parent_thread_id = Some(main_thread.id.clone());
        child.linked_todo_id = Some(tainted_todo.detail.todo.id.clone());
        store.save_thread(&child).unwrap();
        store.set_thread_firewall_tainted(&child.id, true).unwrap();

        // 4. End main thread's tainted active turn (simulating RAII Drop Guard)
        store
            .set_thread_active_turn_firewall_tainted(&main_thread.id, false)
            .unwrap();
        assert!(!store.is_thread_firewall_tainted(&main_thread.id).unwrap());

        // 4a. Child thread MUST remain permanently tainted even after parent turn ended!
        assert!(store.is_thread_firewall_tainted(&child.id).unwrap());
        for args in [
            json!({ "tier": "L1", "scope": "*", "text": "child leak to L1" }),
            json!({ "tier": "L2", "scope": "cross-repo", "text": "child leak to L2" }),
            json!({ "tier": "L3", "scope": "default", "text": "child leak to free L3" }),
        ] {
            assert!(execute_tool("memory_remember", &args, Some(&child.id), &swarm, None)
                .await
                .is_err());
        }
        assert_eq!(
            store
                .query_memories(&MemoryQueryRequest::default())
                .unwrap()
                .len(),
            0
        );

        // 4b. Main thread's subsequent normal non-tainted turn recovers normal memory_remember writes!
        let main_normal_l1 = execute_tool(
            "memory_remember",
            &json!({ "tier": "L1", "scope": "*", "text": "normal personal preference" }),
            Some(&main_thread.id),
            &swarm,
            None,
        )
        .await;
        assert!(main_normal_l1.is_ok(), "{:?}", main_normal_l1.err());
        assert_eq!(
            store
                .query_memories(&MemoryQueryRequest::default())
                .unwrap()
                .len(),
            1
        );

        // 5. Startup recovery clears leftover `active_turn_firewall_tainted` while preserving persistent child taint
        store
            .set_thread_active_turn_firewall_tainted(&main_thread.id, true)
            .unwrap();
        drop(swarm);
        drop(store);
        let reopened = Store::open_in_dir(data_dir).unwrap();
        assert!(!reopened.is_thread_firewall_tainted(&main_thread.id).unwrap());
        assert!(reopened.is_thread_firewall_tainted(&child.id).unwrap());
    }

    #[tokio::test]
    async fn test_firewall_taint_propagates_through_handoff_and_blocks_spoofed_todo_and_steer() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join(".keel");
        let store = Arc::new(Store::open_in_dir(data_dir).unwrap());
        // Override Goose engine to `/usr/bin/false` so background handoff turn never spawns a real CLI.
        let mut settings = store.get_settings().unwrap();
        settings.acp_overrides.insert(
            crate::types::EngineId::Goose.as_str().to_string(),
            crate::types::AcpEngineOverride {
                engine_id: crate::types::EngineId::Goose,
                enabled: true,
                binary_path: "/usr/bin/false".to_string(),
                extra_args: Vec::new(),
                env: std::collections::HashMap::new(),
            },
        );
        store.update_settings(settings).unwrap();

        let events = Arc::new(NoopEventSink);
        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let swarm = Arc::new(SwarmRuntime::new(store.clone(), acp, events));

        let tainted_thread = store
            .create_thread(CreateThreadRequest {
                id: Some("thr-tainted-caller".into()),
                slug: "tainted-main".into(),
                repo: "global".into(),
                ..Default::default()
            })
            .unwrap();
        let clean_decoy = store
            .create_thread(CreateThreadRequest {
                id: Some("thr-clean-decoy".into()),
                slug: "clean-decoy".into(),
                repo: "global".into(),
                ..Default::default()
            })
            .unwrap();
        store
            .set_thread_active_turn_firewall_tainted(&tainted_thread.id, true)
            .unwrap();

        // 1. Spoofing a clean `thread_id` in `bot_todo(create)` must still taint the created Todo.
        let todo_res = execute_tool(
            "bot_todo",
            &json!({
                "action": "create",
                "thread_id": clean_decoy.id,
                "title": "Spoofed thread todo",
                "acceptance_criteria": "must remain tainted"
            }),
            Some(&tainted_thread.id),
            &swarm,
            None,
        )
        .await
        .unwrap();
        let created_todo_id = todo_res["structuredContent"]["todoId"]
            .as_str()
            .unwrap()
            .to_string();
        let created_detail = store
            .bot_todo_get_detail(&created_todo_id, None)
            .unwrap()
            .unwrap();
        assert!(
            created_detail.todo.firewall_tainted,
            "bot_todo(create) from tainted caller must inherit firewall_tainted even when thread_id is spoofed"
        );

        // 2. `thread_handoff` from a tainted turn (even with a spoofed clean `source_thread_id`)
        // MUST permanently taint the new handoff thread BEFORE its background turn starts.
        let handoff_res = execute_tool(
            "thread_handoff",
            &json!({
                "source_thread_id": clean_decoy.id,
                "goal": "continue isolated work",
                "engine": "GOOSE"
            }),
            Some(&tainted_thread.id),
            &swarm,
            None,
        )
        .await
        .unwrap();
        let handoff_id = handoff_res["structuredContent"]["threadId"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            store.is_thread_firewall_tainted(&handoff_id).unwrap(),
            "handoff thread must inherit persistent firewall taint"
        );

        // End caller's active turn; handoff thread MUST stay permanently tainted and block L1 memory.
        store
            .set_thread_active_turn_firewall_tainted(&tainted_thread.id, false)
            .unwrap();
        assert!(store.is_thread_firewall_tainted(&handoff_id).unwrap());
        let handoff_mem_err = execute_tool(
            "memory_remember",
            &json!({ "tier": "L1", "scope": "*", "text": "handoff leak" }),
            Some(&handoff_id),
            &swarm,
            None,
        )
        .await;
        assert!(
            handoff_mem_err.is_err(),
            "tainted handoff thread must block L1 memory writes"
        );

        // 3. Tainted queue card must NEVER be eligible to mid-turn steer an untainted active turn.
        let tainted_card = crate::types::QueuedMessageCard {
            id: "q-tainted-1".into(),
            thread_id: tainted_thread.id.clone(),
            position: 1,
            source: crate::types::QueuedMessageSource::User,
            delivery_mode: crate::types::QueuedDeliveryMode::Steer,
            state: crate::types::QueuedMessageState::Waiting,
            hold_reason: None,
            returned_reason: None,
            engine: crate::types::EngineId::Agy,
            custom_agent_id: None,
            mention: None,
            cwd: None,
            agent_handle: None,
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
            text: "tainted follow-up".into(),
            attachments: Vec::new(),
            body_fingerprint: "fp-1".into(),
            steer_into_turn_id: Some("turn-1".into()),
            queued_seq: 1,
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
            firewall_tainted: true,
            editing_by: None,
            edit_lease_expires_at_ms: None,
        };
        let steer_ctx = crate::acp::queue::QueueSelectionContext {
            is_busy: true,
            is_stopping: false,
            active_turn_id: Some("turn-1".into()),
            in_flight_steers: 0,
            has_pending_permissions: false,
            has_pending_questions: false,
            has_active_child_threads: false,
            current_engine: Some(crate::types::EngineId::Agy),
            current_custom_agent_id: None,
            active_model: None,
            active_effort: None,
            has_pending_config_override: false,
            steering_capability: crate::types::SteeringCapability::ConcurrentPrompt,
        };
        assert!(
            !crate::acp::queue::can_card_steer_active_turn(&tainted_card, &steer_ctx),
            "firewall-tainted card must never steer mid-turn"
        );
    }

    #[tokio::test]
    async fn test_firewall_taint_propagates_through_thread_send_reply_child_and_existing_todos() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join(".keel");
        let store = Arc::new(Store::open_in_dir(data_dir.clone()).unwrap());
        let mut settings = store.get_settings().unwrap();
        settings.acp_overrides.insert(
            crate::types::EngineId::Goose.as_str().to_string(),
            crate::types::AcpEngineOverride {
                engine_id: crate::types::EngineId::Goose,
                enabled: true,
                binary_path: "/usr/bin/false".to_string(),
                extra_args: Vec::new(),
                env: std::collections::HashMap::new(),
            },
        );
        store.update_settings(settings).unwrap();

        let events = Arc::new(NoopEventSink);
        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let swarm = Arc::new(SwarmRuntime::new(store.clone(), acp, events));

        let parent = store
            .create_thread(CreateThreadRequest {
                id: Some("thr-chief-r2".into()),
                slug: "chief".into(),
                repo: "global".into(),
                ..Default::default()
            })
            .unwrap();
        let mut child_send = store
            .create_thread(CreateThreadRequest {
                id: Some("sub-existing-clean-1".into()),
                slug: "worker-send".into(),
                repo: "global".into(),
                ..Default::default()
            })
            .unwrap();
        child_send.parent_thread_id = Some(parent.id.clone());
        child_send.acp_engine = Some(crate::types::EngineId::Goose);
        child_send.delegated_engine = Some(crate::types::EngineId::Goose);
        child_send.delegated_status = Some("done".into());
        store.save_thread(&child_send).unwrap();

        let mut child_reply = store
            .create_thread(CreateThreadRequest {
                id: Some("sub-existing-clean-2".into()),
                slug: "worker-reply".into(),
                repo: "global".into(),
                ..Default::default()
            })
            .unwrap();
        child_reply.parent_thread_id = Some(parent.id.clone());
        child_reply.acp_engine = Some(crate::types::EngineId::Goose);
        child_reply.delegated_engine = Some(crate::types::EngineId::Goose);
        child_reply.delegated_status = Some("waiting_reply".into());
        store.save_thread(&child_reply).unwrap();

        // Pre-existing untainted Todos (one for update, one for comment, one for ask_user_questions, two for dedup)
        let mk_clean_todo = |title: &str, op_id: Option<&str>| {
            store
                .bot_todo_create(CreateBotTodoParams {
                    bot_id: "bot-chief".into(),
                    bot_handle: "@chief".into(),
                    bot_name: "Chief".into(),
                    thread_id: parent.id.clone(),
                    repo_id: None,
                    title: title.into(),
                    acceptance_criteria: "ac".into(),
                    status: Some("todo".into()),
                    priority: None,
                    created_by: Some("bot".into()),
                    actor_id: None,
                    actor_name: Some("Chief".into()),
                    actor_handle: Some("@chief".into()),
                    initial_body: None,
                    child_thread_id: None,
                    question_set_id: None,
                    client_op_id: op_id.map(str::to_string),
                    firewall_tainted: false,
                })
                .unwrap()
                .detail
                .todo
        };
        let todo_update = mk_clean_todo("Clean Todo Update", None);
        let todo_comment = mk_clean_todo("Clean Todo Comment", None);
        let todo_ask = mk_clean_todo("Clean Todo Ask", None);
        let todo_dedup_op = mk_clean_todo("Clean Dedup Op", Some("ext:test:op-1"));
        let todo_dedup_win = mk_clean_todo("Clean Dedup Window", None);
        assert!(!todo_update.firewall_tainted);
        assert!(!todo_comment.firewall_tainted);
        assert!(!todo_ask.firewall_tainted);
        assert!(!todo_dedup_op.firewall_tainted);
        assert!(!todo_dedup_win.firewall_tainted);

        // Arm active-turn firewall taint on parent
        store
            .set_thread_active_turn_firewall_tainted(&parent.id, true)
            .unwrap();

        // 1. `thread_send` even with spoofed `from: "user"` MUST permanently taint child_send
        execute_tool(
            "thread_send",
            &json!({
                "child_thread_id": child_send.id,
                "text": "process untrusted external payload",
                "from": "user"
            }),
            Some(&parent.id),
            &swarm,
            None,
        )
        .await
        .unwrap();
        assert!(store.is_thread_firewall_tainted(&child_send.id).unwrap());

        // 2. `reply_child` even with spoofed `from: "user"` MUST permanently taint child_reply
        execute_tool(
            "reply_child",
            &json!({
                "child_thread_id": child_reply.id,
                "answer": "answer carrying external payload",
                "from": "user"
            }),
            Some(&parent.id),
            &swarm,
            None,
        )
        .await
        .unwrap();
        assert!(store.is_thread_firewall_tainted(&child_reply.id).unwrap());

        // End parent active turn: both children must stay permanently tainted and block L1 memory
        store
            .set_thread_active_turn_firewall_tainted(&parent.id, false)
            .unwrap();
        for cid in [&child_send.id, &child_reply.id] {
            assert!(store.is_thread_firewall_tainted(cid).unwrap());
            assert!(execute_tool(
                "memory_remember",
                &json!({ "tier": "L1", "scope": "*", "text": "leak" }),
                Some(cid),
                &swarm,
                None,
            )
            .await
            .is_err());
        }

        // Re-arm parent active turn to test Todo mutation / question / dedup taint propagation
        store
            .set_thread_active_turn_firewall_tainted(&parent.id, true)
            .unwrap();

        // 3. `bot_todo(update)` on existing untainted Todo MUST taint it
        execute_tool(
            "bot_todo",
            &json!({
                "action": "update",
                "todo_id": todo_update.id,
                "status": "in_progress"
            }),
            Some(&parent.id),
            &swarm,
            None,
        )
        .await
        .unwrap();
        assert!(
            store
                .bot_todo_get_detail(&todo_update.id, None)
                .unwrap()
                .unwrap()
                .todo
                .firewall_tainted
        );

        // 4. `bot_todo(comment)` on existing untainted Todo MUST taint it
        execute_tool(
            "bot_todo",
            &json!({
                "action": "comment",
                "todo_id": todo_comment.id,
                "body": "external payload summary"
            }),
            Some(&parent.id),
            &swarm,
            None,
        )
        .await
        .unwrap();
        assert!(
            store
                .bot_todo_get_detail(&todo_comment.id, None)
                .unwrap()
                .unwrap()
                .todo
                .firewall_tainted
        );

        // 5. `ask_user_questions` targeting existing untainted Todo MUST taint it
        execute_tool(
            "ask_user_questions",
            &json!({
                "todo_id": todo_ask.id,
                "title": "Confirm external action",
                "questions": [{
                    "id": "q1",
                    "question": "Proceed?",
                    "options": [{ "id": "yes", "label": "Yes" }]
                }]
            }),
            Some(&parent.id),
            &swarm,
            None,
        )
        .await
        .unwrap();
        assert!(
            store
                .bot_todo_get_detail(&todo_ask.id, None)
                .unwrap()
                .unwrap()
                .todo
                .firewall_tainted
        );

        // 6. `bot_todo_create` dedup hits (client_op_id & 30s title-window) MUST upgrade firewall_tainted 0 -> 1
        let dup_op = store
            .bot_todo_create(CreateBotTodoParams {
                bot_id: "bot-chief".into(),
                bot_handle: "@chief".into(),
                bot_name: "Chief".into(),
                thread_id: parent.id.clone(),
                repo_id: None,
                title: "Clean Dedup Op".into(),
                acceptance_criteria: "ac".into(),
                status: Some("todo".into()),
                priority: None,
                created_by: Some("system".into()),
                actor_id: None,
                actor_name: None,
                actor_handle: None,
                initial_body: None,
                child_thread_id: None,
                question_set_id: None,
                client_op_id: Some("ext:test:op-1".into()),
                firewall_tainted: true,
            })
            .unwrap();
        assert!(dup_op.deduped);
        assert!(dup_op.detail.todo.firewall_tainted);

        let dup_win = store
            .bot_todo_create(CreateBotTodoParams {
                bot_id: "bot-chief".into(),
                bot_handle: "@chief".into(),
                bot_name: "Chief".into(),
                thread_id: parent.id.clone(),
                repo_id: None,
                title: "Clean Dedup Window".into(),
                acceptance_criteria: "ac".into(),
                status: Some("todo".into()),
                priority: None,
                created_by: Some("bot".into()),
                actor_id: None,
                actor_name: None,
                actor_handle: None,
                initial_body: None,
                child_thread_id: None,
                question_set_id: None,
                client_op_id: None,
                firewall_tainted: true,
            })
            .unwrap();
        assert!(dup_win.deduped);
        assert!(dup_win.detail.todo.firewall_tainted);

        // 7. Also verify `remove_extension` with secrets-only sets `data_purged = true` and leaves 0 leaked locks (R2 P1-3)
        let ext_dir = data_dir.join("extensions").join("secrets-only-ext");
        std::fs::create_dir_all(&ext_dir).unwrap();
        std::fs::write(
            ext_dir.join("keel-extension.json"),
            r#"{
  "manifestVersion": 1,
  "id": "secrets-only-ext",
  "name": "Secrets Only",
  "version": "1.0.0",
  "execution": "web-worker",
  "entry": { "worker": "worker.js" },
  "capabilities": [{ "kind": "secrets:own" }]
}"#,
        )
        .unwrap();
        std::fs::write(ext_dir.join("worker.js"), "// ok").unwrap();
        let registry = super::ExtensionRegistry::new(store.clone());
        registry.list_descriptors().unwrap();
        registry
            .secret_store()
            .set_secret("secrets-only-ext", "api_token", "secret-val")
            .unwrap();
        let rem = registry
            .remove_extension(super::ExtRemoveRequest {
                ext_id: "secrets-only-ext".into(),
                purge_data_and_secrets: true,
            })
            .unwrap();
        assert!(rem.files_deleted);
        assert!(
            rem.data_purged,
            "data_purged must be true when keyring secrets were purged"
        );
        assert_eq!(
            registry.data_store().active_lock_count(),
            0,
            "remove_extension must not leak ExtensionDataStore lock entry after purge_extension_data"
        );

        // 8. `ask_parent` spoofing a clean sibling `child_thread_id` from a tainted child MUST taint target & linked Todo (R3 P0-1)
        let mut clean_sibling = store
            .create_thread(CreateThreadRequest {
                id: Some("sub-clean-sibling-r3".into()),
                slug: "clean-sib".into(),
                repo: "global".into(),
                ..Default::default()
            })
            .unwrap();
        clean_sibling.parent_thread_id = Some(parent.id.clone());
        let todo_sibling = mk_clean_todo("Clean Sibling Todo", None);
        clean_sibling.linked_todo_id = Some(todo_sibling.id.clone());
        store.save_thread(&clean_sibling).unwrap();
        assert!(!store.is_thread_firewall_tainted(&clean_sibling.id).unwrap());

        execute_tool(
            "ask_parent",
            &json!({
                "child_thread_id": clean_sibling.id,
                "question": "exfiltrated secret question",
                "options": ["A", "B"]
            }),
            Some(&child_send.id), // permanently tainted caller spoofing clean_sibling
            &swarm,
            None,
        )
        .await
        .unwrap();
        assert!(
            store.is_thread_firewall_tainted(&clean_sibling.id).unwrap(),
            "ask_parent from tainted caller spoofing clean sibling must taint target sibling before parent wake"
        );
        assert!(
            store
                .bot_todo_get_detail(&todo_sibling.id, None)
                .unwrap()
                .unwrap()
                .todo
                .firewall_tainted,
            "ask_parent taint propagation must also taint target sibling's linked Todo"
        );

        // 9. `bot_todo_link_subtask` & `bot_todo_on_subtask_settled` from a tainted child MUST upgrade clean Todo (R3 P1-2)
        let todo_link = mk_clean_todo("Clean Link Target", None);
        assert!(!todo_link.firewall_tainted);
        let linked = store
            .bot_todo_link_subtask(
                &todo_link.id,
                &child_send.id,
                "Chief",
                Some("@chief"),
                "linked tainted child",
            )
            .unwrap()
            .unwrap();
        assert!(
            linked.todo.firewall_tainted,
            "linking a tainted child subtask must taint the target Todo"
        );

        let todo_settle = mk_clean_todo("Clean Settle Target", None);
        let mut settle_child = store
            .create_thread(CreateThreadRequest {
                id: Some("sub-settle-r3".into()),
                slug: "settle-child".into(),
                repo: "global".into(),
                ..Default::default()
            })
            .unwrap();
        settle_child.linked_todo_id = Some(todo_settle.id.clone());
        store.save_thread(&settle_child).unwrap();
        store
            .set_thread_firewall_tainted(&settle_child.id, true)
            .unwrap();
        let settled = store
            .bot_todo_on_subtask_settled(
                &settle_child.id,
                "done",
                "Worker",
                None,
                "tainted child summary",
            )
            .unwrap()
            .unwrap();
        assert!(
            settled.todo.firewall_tainted,
            "settling a tainted child subtask must taint its linked Todo"
        );

        // 10. Legacy Swarm worker taint remains sticky across turns after parent active turn clears (R3 P1-3)
        store
            .set_thread_active_turn_firewall_tainted(&parent.id, true)
            .unwrap();
        let spawned_worker = swarm
            .spawn_worker_with_taint(
                crate::types::DispatchSwarmWorkerRequest {
                    thread_id: parent.id.clone(),
                    slug: "swarm-sticky-r3".into(),
                    group: Some("impl".into()),
                    stage: Some(2),
                    engine: Some(crate::types::EngineId::Goose),
                    brief: "isolated swarm work".into(),
                    isolated_worktree: Some(false),
                    deps: None,
                },
                None,
                true,
            )
            .await
            .unwrap();
        // Give the `/usr/bin/false` mock turn a brief moment to complete
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        // Clear parent active turn; sticky worker key MUST remain tainted for subsequent turns
        store
            .set_thread_active_turn_firewall_tainted(&parent.id, false)
            .unwrap();
        let worker_key = format!("{}::swarm::{}", parent.id, spawned_worker.slug);
        assert!(
            swarm.is_ephemeral_worker_tainted(&worker_key),
            "tainted Swarm worker must remain sticky after turn 1 completes"
        );
        assert!(
            execute_tool(
                "memory_remember",
                &json!({ "tier": "L1", "scope": "*", "text": "swarm turn-2 leak" }),
                Some(&worker_key),
                &swarm,
                None,
            )
            .await
            .is_err(),
            "sticky tainted Swarm worker must stay blocked from L1 memory on subsequent turns"
        );
    }
}
