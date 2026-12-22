use crate::extensions::grants::{
    compute_capability_fingerprint, parse_granted_capabilities, resolve_grant_status,
};
use crate::extensions::manifest::{
    is_reserved_extension_id, load_and_validate_bundle, ExtError, ExtensionGrantStatus,
    ExtensionManifestFormat, ExtensionManifestV1, ExtensionSourceKind, ManifestCapability,
};
use crate::store::{ExtensionStateRow, Store};
use crate::types::KeelExtension;
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

pub const MAX_ARCHIVE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_ARCHIVE_ENTRIES: usize = 256;

#[derive(Debug, Clone)]
pub struct ArchiveUpgradeInfo {
    pub was_installed: bool,
    pub reconsent_required: bool,
    pub previous_capabilities: Vec<ManifestCapability>,
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// Probe a user-selected local developer directory for `keel-extension.json` in exact order:
/// 1. `<dir>/keel-extension.json`
/// 2. `<dir>/dist/keel/keel-extension.json`
/// 3. `<dir>/dist/keel-extension.json`
pub fn probe_dev_extension_dir(selected: &Path) -> Result<PathBuf, ExtError> {
    if !selected.is_dir() {
        return Err(ExtError::new(
            "ERR_INVALID_BUNDLE_PATH",
            format!("所选开发目录不存在或不是目录: {}", selected.display()),
        ));
    }
    let candidates = [
        selected.to_path_buf(),
        selected.join("dist").join("keel"),
        selected.join("dist"),
    ];
    for cand in candidates {
        if cand.join("keel-extension.json").is_file() {
            return std::fs::canonicalize(&cand).map_err(|e| {
                ExtError::new(
                    "ERR_INVALID_BUNDLE_PATH",
                    format!("无法规范化开发目录路径: {e}"),
                )
            });
        }
    }
    Err(ExtError::new(
        "ERR_INVALID_BUNDLE_PATH",
        format!(
            "在 {}（及其 dist/keel、dist 子目录）下未找到 keel-extension.json",
            selected.display()
        ),
    ))
}

pub fn manifest_to_keel_extension(
    manifest: &ExtensionManifestV1,
    installed: bool,
) -> KeelExtension {
    KeelExtension {
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        category: manifest.category.clone(),
        author: manifest.author.clone(),
        desc: manifest.description.clone(),
        installed,
        connected: None,
        panel_enabled: manifest.stage_tab.as_ref().map(|_| true),
        vendor_logo: manifest.vendor_logo.clone(),
    }
}

/// Zero-copy register a local developer directory (`source_kind = "local_link"`).
pub fn link_dev_dir(
    store: &Store,
    raw_path: &str,
) -> Result<(ExtensionStateRow, ExtensionManifestV1), ExtError> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(ExtError::new("ERR_INVALID_PARAMS", "开发目录路径不能为空"));
    }
    let root_real = probe_dev_extension_dir(Path::new(trimmed))?;
    let validated = load_and_validate_bundle(&root_real, None)?;
    let manifest = validated.manifest;

    if is_reserved_extension_id(&manifest.id) {
        return Err(ExtError::new(
            "ERR_RESERVED_EXTENSION_ID",
            format!("外部扩展禁止使用保留 ID '{}'", manifest.id),
        ));
    }

    if let Some(existing) = store
        .get_extension_state(&manifest.id)
        .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取扩展状态失败: {e}")))?
    {
        if existing.source_kind == ExtensionSourceKind::Builtin.as_str() {
            return Err(ExtError::new(
                "ERR_BUILTIN_IMMUTABLE",
                format!("官方内置扩展 '{}' 不允许被开发目录覆写", manifest.id),
            ));
        }
    }

    let now = chrono::Utc::now().to_rfc3339();
    let state = ExtensionStateRow {
        ext_id: manifest.id.clone(),
        source_kind: ExtensionSourceKind::LocalLink.as_str().to_string(),
        manifest_format: ExtensionManifestFormat::BundleV1.as_str().to_string(),
        manifest_version: manifest.manifest_version as i64,
        version: manifest.version.clone(),
        installed: false,
        source_path: Some(root_real.to_string_lossy().to_string()),
        bundle_sha256: Some(validated.bundle_sha256),
        installed_at: now.clone(),
        enabled_at: None,
        disabled_at: None,
        last_reloaded_at: None,
        last_error: None,
        updated_at: now,
    };
    let ext_row = manifest_to_keel_extension(&manifest, false);
    store
        .save_extension_state(&state, Some(&ext_row))
        .map_err(|e| ExtError::new("ERR_INTERNAL", format!("保存开发链接注册记录失败: {e}")))?;
    Ok((state, manifest))
}

fn validate_archive_entry_path(raw_name: &str) -> Result<PathBuf, ExtError> {
    if raw_name.is_empty() || raw_name.contains('\0') {
        return Err(ExtError::new(
            "ERR_ARCHIVE_INVALID",
            "离线包包含空路径或非法 NUL 字节条目",
        ));
    }
    if raw_name.starts_with('/') || raw_name.starts_with('\\') {
        return Err(ExtError::new(
            "ERR_ARCHIVE_INVALID",
            format!("离线包包含禁止的绝对路径条目: '{raw_name}'"),
        ));
    }
    if raw_name.contains('\\') || raw_name.as_bytes().get(1) == Some(&b':') {
        return Err(ExtError::new(
            "ERR_ARCHIVE_INVALID",
            format!("离线包包含非法的反斜杠或盘符路径: '{raw_name}'"),
        ));
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(raw_name).components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ExtError::new(
                    "ERR_ARCHIVE_INVALID",
                    format!("离线包命中 Zip-Slip 路径穿越保护: '{raw_name}'"),
                ));
            }
        }
    }
    Ok(clean)
}

fn is_macos_metadata_entry(rel: &Path) -> bool {
    rel.components()
        .next()
        .is_some_and(|c| matches!(c, Component::Normal(s) if s == "__MACOSX"))
}

/// Safely verify and atomically extract a `.keel-ext` / `.zip` offline archive into
/// `<data_dir>/extensions/<id>/` enforcing all five security defenses from Spec 3.2.
pub fn install_archive(
    store: &Store,
    archive_path_raw: &str,
) -> Result<(ExtensionStateRow, ExtensionManifestV1, Option<ArchiveUpgradeInfo>), ExtError> {
    let trimmed = archive_path_raw.trim();
    if trimmed.is_empty() {
        return Err(ExtError::new("ERR_INVALID_PARAMS", "离线包路径不能为空"));
    }
    let archive_path = Path::new(trimmed);
    let archive_meta = std::fs::metadata(archive_path).map_err(|e| {
        ExtError::new("ERR_ARCHIVE_INVALID", format!("无法读取离线扩展包: {e}"))
    })?;
    if !archive_meta.is_file() {
        return Err(ExtError::new("ERR_ARCHIVE_INVALID", "离线包路径不是普通文件"));
    }
    if archive_meta.len() > MAX_ARCHIVE_BYTES {
        return Err(ExtError::new(
            "ERR_ARCHIVE_INVALID",
            format!("离线包体积超出 {} 字节上限", MAX_ARCHIVE_BYTES),
        ));
    }

    let file = std::fs::File::open(archive_path).map_err(|e| {
        ExtError::new("ERR_ARCHIVE_INVALID", format!("打开离线扩展包失败: {e}"))
    })?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| {
        ExtError::new("ERR_ARCHIVE_INVALID", format!("离线包不是合法 ZIP 归档: {e}"))
    })?;

    if archive.is_empty() || archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(ExtError::new(
            "ERR_ARCHIVE_INVALID",
            format!(
                "离线包条目数非法（{}，允许 1..={}）",
                archive.len(),
                MAX_ARCHIVE_ENTRIES
            ),
        ));
    }

    // Pass 1: Validate every entry path, reject duplicates, symlinks, and special files.
    let mut cleaned_paths: Vec<(usize, PathBuf, bool)> = Vec::with_capacity(archive.len());
    let mut seen_entry_paths: HashSet<PathBuf> = HashSet::new();
    for idx in 0..archive.len() {
        let entry = archive.by_index(idx).map_err(|e| {
            ExtError::new("ERR_ARCHIVE_INVALID", format!("读取归档条目失败: {e}"))
        })?;
        let raw_name = entry.name().to_string();
        if entry.is_symlink() {
            return Err(ExtError::new(
                "ERR_ARCHIVE_INVALID",
                format!("离线包禁止包含符号链接条目: '{raw_name}'"),
            ));
        }
        if let Some(mode) = entry.unix_mode() {
            let file_type = mode & 0o170000;
            if file_type != 0 && file_type != 0o100000 && file_type != 0o040000 {
                return Err(ExtError::new(
                    "ERR_ARCHIVE_INVALID",
                    format!("离线包包含禁止的特殊文件或符号链接条目: '{raw_name}'"),
                ));
            }
        }
        if entry.enclosed_name().is_none() {
            return Err(ExtError::new(
                "ERR_ARCHIVE_INVALID",
                format!("离线包条目未通过 enclosed_name 校验: '{raw_name}'"),
            ));
        }
        let clean = validate_archive_entry_path(&raw_name)?;
        if clean.as_os_str().is_empty() || is_macos_metadata_entry(&clean) {
            continue;
        }
        if !seen_entry_paths.insert(clean.clone()) {
            return Err(ExtError::new(
                "ERR_ARCHIVE_INVALID",
                format!("离线包包含重复条目路径: '{raw_name}'"),
            ));
        }
        cleaned_paths.push((idx, clean, entry.is_dir()));
    }

    // Support both root `keel-extension.json` and single top-level `<ext-id>/keel-extension.json`.
    let has_root_manifest = cleaned_paths
        .iter()
        .any(|(_, p, is_dir)| !is_dir && p == Path::new("keel-extension.json"));
    let strip_prefix: Option<std::ffi::OsString> = if has_root_manifest {
        None
    } else {
        let mut top_dirs = HashSet::new();
        for (_, p, _) in &cleaned_paths {
            if let Some(first) = p.components().next() {
                if let Component::Normal(seg) = first {
                    top_dirs.insert(seg.to_os_string());
                }
            }
        }
        if top_dirs.len() == 1 {
            let only = top_dirs.into_iter().next().unwrap();
            let has_nested = cleaned_paths.iter().any(|(_, p, is_dir)| {
                !is_dir && p == &PathBuf::from(&only).join("keel-extension.json")
            });
            if has_nested {
                Some(only)
            } else {
                None
            }
        } else {
            None
        }
    };

    let ext_base_dir = store.data_dir().join("extensions");
    std::fs::create_dir_all(&ext_base_dir)
        .map_err(|e| ExtError::new("ERR_INTERNAL", format!("创建扩展目录失败: {e}")))?;

    let staging_dir = ext_base_dir.join(format!(".staging-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&staging_dir)
        .map_err(|e| ExtError::new("ERR_INTERNAL", format!("创建临时隔离目录失败: {e}")))?;
    let _staging_guard = TempDirGuard(staging_dir.clone());

    // Pass 2: Stream-extract with strict cumulative decompressed byte cap (anti zip-bomb).
    let mut total_uncompressed: u64 = 0;
    let mut buf = [0u8; 16 * 1024];

    for (idx, clean_rel, is_dir) in cleaned_paths {
        let rel = if let Some(ref prefix) = strip_prefix {
            match clean_rel.strip_prefix(prefix) {
                Ok(stripped) => stripped.to_path_buf(),
                Err(_) => continue,
            }
        } else {
            clean_rel
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let dest = staging_dir.join(&rel);
        if is_dir {
            std::fs::create_dir_all(&dest).map_err(|e| {
                ExtError::new("ERR_ARCHIVE_INVALID", format!("解压创建子目录失败: {e}"))
            })?;
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                ExtError::new("ERR_ARCHIVE_INVALID", format!("解压创建父目录失败: {e}"))
            })?;
        }
        let mut entry = archive.by_index(idx).map_err(|e| {
            ExtError::new("ERR_ARCHIVE_INVALID", format!("打开归档文件失败: {e}"))
        })?;
        let mut out_file = std::fs::File::create(&dest).map_err(|e| {
            ExtError::new("ERR_ARCHIVE_INVALID", format!("写出解压文件失败: {e}"))
        })?;
        loop {
            let n = entry.read(&mut buf).map_err(|e| {
                ExtError::new("ERR_ARCHIVE_INVALID", format!("解压流读取失败: {e}"))
            })?;
            if n == 0 {
                break;
            }
            total_uncompressed = total_uncompressed.saturating_add(n as u64);
            if total_uncompressed > MAX_ARCHIVE_BYTES {
                return Err(ExtError::new(
                    "ERR_ARCHIVE_INVALID",
                    format!(
                        "离线包解压后总体积超过 {} 字节上限（疑似压缩炸弹）",
                        MAX_ARCHIVE_BYTES
                    ),
                ));
            }
            out_file.write_all(&buf[..n]).map_err(|e| {
                ExtError::new("ERR_ARCHIVE_INVALID", format!("写出解压内容失败: {e}"))
            })?;
        }
    }

    // Pass 3: Validate extracted manifest and all bundle assets in staging dir.
    let validated = load_and_validate_bundle(&staging_dir, None).map_err(|err| {
        if err.code == "ERR_RESERVED_EXTENSION_ID" {
            err
        } else {
            ExtError::new(
                "ERR_ARCHIVE_INVALID",
                format!("离线包内容校验失败 ({}): {}", err.code, err.message),
            )
        }
    })?;
    let manifest = validated.manifest;

    // Pass 4: Reserved ID & local_link conflict guard.
    if is_reserved_extension_id(&manifest.id) {
        return Err(ExtError::new(
            "ERR_RESERVED_EXTENSION_ID",
            format!("外部扩展禁止使用保留 ID '{}'", manifest.id),
        ));
    }
    let existing_state = store
        .get_extension_state(&manifest.id)
        .map_err(|e| ExtError::new("ERR_INTERNAL", format!("查询扩展状态失败: {e}")))?;
    if let Some(ref ex) = existing_state {
        if ex.source_kind == ExtensionSourceKind::Builtin.as_str() {
            return Err(ExtError::new(
                "ERR_RESERVED_EXTENSION_ID",
                format!("扩展 '{}' 为官方内置模块，禁止覆盖", manifest.id),
            ));
        }
        if ex.source_kind == ExtensionSourceKind::LocalLink.as_str() {
            return Err(ExtError::new(
                "ERR_CONFLICT_LOCAL_LINK",
                format!(
                    "扩展 '{}' 当前正处于开发目录链接状态，请先解除开发链接再导入离线包",
                    manifest.id
                ),
            ));
        }
    }

    // Pass 5: Atomic swap into `~/.keel/extensions/<id>/` with full rollback if DB commit fails.
    let target_dir = ext_base_dir.join(&manifest.id);
    let backup_dir = ext_base_dir.join(format!(".backup-{}", uuid::Uuid::new_v4()));
    let had_existing = std::fs::symlink_metadata(&target_dir).is_ok();
    if had_existing {
        std::fs::rename(&target_dir, &backup_dir).map_err(|e| {
            ExtError::new("ERR_INTERNAL", format!("备份旧版扩展目录失败: {e}"))
        })?;
    }
    if let Err(err) = std::fs::rename(&staging_dir, &target_dir) {
        if had_existing {
            let _ = std::fs::rename(&backup_dir, &target_dir);
        }
        return Err(ExtError::new(
            "ERR_INTERNAL",
            format!("原子切换离线扩展包失败: {err}"),
        ));
    }

    let final_canonical = std::fs::canonicalize(&target_dir).unwrap_or_else(|_| target_dir.clone());
    let now = chrono::Utc::now().to_rfc3339();
    let existing_grant = store.get_extension_grant(&manifest.id).ok().flatten();
    let previous_capabilities = parse_granted_capabilities(existing_grant.as_ref());
    let new_fp = compute_capability_fingerprint(&manifest.id, &manifest.capabilities);
    let next_status =
        resolve_grant_status(&manifest.capabilities, &new_fp, existing_grant.as_ref());

    let upgrade_info = existing_state.as_ref().map(|ex| ArchiveUpgradeInfo {
        was_installed: ex.installed,
        reconsent_required: next_status == ExtensionGrantStatus::GrantPending
            && !manifest.capabilities.is_empty()
            && (ex.installed || existing_grant.is_some()),
        previous_capabilities,
    });

    let (installed, installed_at, enabled_at, disabled_at) = match existing_state {
        Some(ex) => (ex.installed, ex.installed_at, ex.enabled_at, ex.disabled_at),
        None => (false, now.clone(), None, None),
    };

    let state = ExtensionStateRow {
        ext_id: manifest.id.clone(),
        source_kind: ExtensionSourceKind::Archive.as_str().to_string(),
        manifest_format: ExtensionManifestFormat::BundleV1.as_str().to_string(),
        manifest_version: manifest.manifest_version as i64,
        version: manifest.version.clone(),
        installed,
        source_path: Some(final_canonical.to_string_lossy().to_string()),
        bundle_sha256: Some(validated.bundle_sha256),
        installed_at,
        enabled_at,
        disabled_at,
        last_reloaded_at: Some(now.clone()),
        last_error: None,
        updated_at: now,
    };
    let ext_row = manifest_to_keel_extension(&manifest, installed);
    if let Err(db_err) = store.save_extension_state(&state, Some(&ext_row)) {
        // Roll back filesystem swap so disk and SQLite never diverge.
        let _ = std::fs::remove_dir_all(&target_dir);
        if had_existing {
            let _ = std::fs::rename(&backup_dir, &target_dir);
        }
        return Err(ExtError::new(
            "ERR_INTERNAL",
            format!("持久化离线包状态失败: {db_err}"),
        ));
    }

    // Delete backup only AFTER SQLite persistence has committed cleanly.
    if had_existing {
        if let Ok(meta) = std::fs::symlink_metadata(&backup_dir) {
            if meta.file_type().is_symlink() || meta.is_file() {
                let _ = std::fs::remove_file(&backup_dir);
            } else {
                let _ = std::fs::remove_dir_all(&backup_dir);
            }
        }
    }

    Ok((state, manifest, upgrade_info))
}

/// Remove an extension entry from managed `~/.keel/extensions/` ONLY when `source_kind` is
/// `Directory` or `Archive`. NEVER touches files for `LocalLink`, and NEVER recurses into a
/// symlink target directory.
pub fn remove_managed_files(
    data_dir: &Path,
    ext_id: &str,
    source_kind: ExtensionSourceKind,
    manifest_format: ExtensionManifestFormat,
    recorded_source_path: Option<&str>,
) -> Result<bool, ExtError> {
    match source_kind {
        ExtensionSourceKind::Builtin => Err(ExtError::new(
            "ERR_BUILTIN_IMMUTABLE",
            format!("官方内置扩展 '{ext_id}' 禁止移除"),
        )),
        ExtensionSourceKind::LocalLink => Ok(false),
        ExtensionSourceKind::GitUrl => Err(ExtError::new(
            "ERR_SOURCE_KIND_UNSUPPORTED",
            "暂不支持移除 git_url 类型扩展",
        )),
        ExtensionSourceKind::Directory | ExtensionSourceKind::Archive => {
            let ext_base = data_dir.join("extensions");
            let candidate = if manifest_format == ExtensionManifestFormat::TomlLegacy {
                if let Some(sp) = recorded_source_path
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                {
                    if sp.parent() == Some(ext_base.as_path())
                        && sp.extension().and_then(|s| s.to_str()) == Some("toml")
                    {
                        sp
                    } else {
                        ext_base.join(format!("{ext_id}.toml"))
                    }
                } else {
                    ext_base.join(format!("{ext_id}.toml"))
                }
            } else {
                ext_base.join(ext_id)
            };
            // Hard safety check: target parent MUST be exactly `<data_dir>/extensions`.
            if candidate.parent() != Some(ext_base.as_path()) {
                return Err(ExtError::new(
                    "ERR_INVALID_BUNDLE_PATH",
                    "待删除扩展路径越界，已中止",
                ));
            }
            let Ok(meta) = std::fs::symlink_metadata(&candidate) else {
                return Ok(false);
            };
            if meta.file_type().is_symlink() || meta.is_file() {
                std::fs::remove_file(&candidate).map_err(|e| {
                    ExtError::new("ERR_INTERNAL", format!("移除扩展软链/文件失败: {e}"))
                })?;
                Ok(true)
            } else if meta.is_dir() {
                std::fs::remove_dir_all(&candidate).map_err(|e| {
                    ExtError::new("ERR_INTERNAL", format!("移除扩展目录失败: {e}"))
                })?;
                Ok(true)
            } else {
                Ok(false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::grants::approve_extension_capabilities;
    use crate::extensions::ExtensionRegistry;
    use std::sync::Arc;
    use tempfile::TempDir;
    use zip::write::SimpleFileOptions;

    fn write_sample_ext_dir(dir: &Path, id: &str, version: &str, extra_cap: Option<&str>) {
        std::fs::create_dir_all(dir.join("panel")).unwrap();
        let caps = match extra_cap {
            Some(c) => format!(r#"[{{ "kind": "storage:own" }}, {{ "kind": "{c}" }}]"#),
            None => r#"[{ "kind": "storage:own" }]"#.to_string(),
        };
        std::fs::write(
            dir.join("keel-extension.json"),
            format!(
                r#"{{
  "manifestVersion": 1,
  "id": "{id}",
  "name": "Dev Sample",
  "version": "{version}",
  "execution": "web-worker",
  "entry": {{ "worker": "worker.js", "panel": "panel/index.html" }},
  "stageTab": {{ "title": "Dev", "icon": "blocks" }},
  "capabilities": {caps}
}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join("worker.js"), format!("// v{version}")).unwrap();
        std::fs::write(dir.join("panel/index.html"), format!("<h1>v{version}</h1>")).unwrap();
    }

    fn build_zip(path: &Path, entries: &[(&str, &[u8], Option<u32>)]) {
        let file = std::fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, bytes, unix_mode) in entries {
            let mut opts = SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            if let Some(mode) = unix_mode {
                opts = opts.unix_permissions(*mode);
            }
            writer.start_file(*name, opts).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn test_local_link_smart_probe_reload_reconsent_and_safe_remove() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join(".keel");
        let store = Arc::new(Store::open_in_dir(data_dir).unwrap());
        let reg = ExtensionRegistry::new(store.clone());

        let repo_dir = tmp.path().join("my-dev-plugin");
        let dist_keel = repo_dir.join("dist").join("keel");
        write_sample_ext_dir(&dist_keel, "dev-board", "0.1.0", None);

        let linked = reg.link_dev_dir(repo_dir.to_str().unwrap()).unwrap();
        assert_eq!(linked.id, "dev-board");
        assert_eq!(linked.source_kind, ExtensionSourceKind::LocalLink);
        assert!(!linked.installed);
        assert_eq!(linked.grant_status, ExtensionGrantStatus::GrantPending);

        let enabled = reg
            .toggle_extension(crate::extensions::manifest::ExtToggleRequest {
                ext_id: "dev-board".into(),
                installed: true,
                approve_capabilities: true,
            })
            .unwrap();
        assert!(enabled.installed);
        assert_eq!(enabled.grant_status, ExtensionGrantStatus::Granted);

        // Even if `list_descriptors` runs after rebuild, `ext_reload` MUST still see `bundle_changed == true`! (P1-3)
        write_sample_ext_dir(&dist_keel, "dev-board", "0.1.1", None);
        let _ = reg.list_descriptors().unwrap();
        let reloaded = reg.reload_extension("dev-board").unwrap();
        assert!(reloaded.bundle_changed);
        assert!(!reloaded.reconsent_required);
        assert_eq!(reloaded.descriptor.grant_status, ExtensionGrantStatus::Granted);

        // Escalate capabilities -> reload automatically downgrades to GrantPending
        write_sample_ext_dir(&dist_keel, "dev-board", "0.2.0", Some("secrets:own"));
        let escalated = reg.reload_extension("dev-board").unwrap();
        assert!(escalated.bundle_changed);
        assert!(escalated.reconsent_required);
        assert_eq!(
            escalated.descriptor.grant_status,
            ExtensionGrantStatus::GrantPending
        );

        // Removing local_link MUST NOT delete external source files!
        let removed = reg
            .remove_extension(crate::extensions::manifest::ExtRemoveRequest {
                ext_id: "dev-board".into(),
                purge_data_and_secrets: false,
            })
            .unwrap();
        assert_eq!(removed.removed_source_kind, ExtensionSourceKind::LocalLink);
        assert!(!removed.files_deleted);
        assert!(dist_keel.join("keel-extension.json").is_file());
        assert!(dist_keel.join("worker.js").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn test_directory_symlink_remove_never_deletes_target_dir() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join(".keel");
        let store = Arc::new(Store::open_in_dir(data_dir.clone()).unwrap());
        let reg = ExtensionRegistry::new(store);

        let external_target = tmp.path().join("external-ext-build");
        write_sample_ext_dir(&external_target, "linked-dir-ext", "1.0.0", None);
        let exts_root = data_dir.join("extensions");
        std::fs::create_dir_all(&exts_root).unwrap();
        let symlink_path = exts_root.join("linked-dir-ext");
        std::os::unix::fs::symlink(&external_target, &symlink_path).unwrap();

        let list = reg.list_descriptors().unwrap();
        let desc = list.iter().find(|d| d.id == "linked-dir-ext").unwrap();
        assert!(desc.is_symlink);
        assert_eq!(desc.source_kind, ExtensionSourceKind::Directory);

        let res = reg
            .remove_extension(crate::extensions::manifest::ExtRemoveRequest {
                ext_id: "linked-dir-ext".into(),
                purge_data_and_secrets: false,
            })
            .unwrap();
        assert!(res.files_deleted);
        assert!(std::fs::symlink_metadata(&symlink_path).is_err());
        assert!(external_target.join("keel-extension.json").is_file());
    }

    #[test]
    fn test_archive_valid_install_and_security_defenses() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join(".keel");
        let store = Store::open_in_dir(data_dir.clone()).unwrap();

        let valid_manifest = br#"{
  "manifestVersion": 1,
  "id": "offline-pack",
  "name": "Offline Pack",
  "version": "1.0.0",
  "execution": "web-worker",
  "entry": { "worker": "worker.js" },
  "capabilities": [{ "kind": "storage:own" }]
}"#;

        // 1. Valid archive (with __MACOSX ignored) installs atomically as `installed = false`
        let ok_zip = tmp.path().join("offline-pack.keel-ext");
        build_zip(
            &ok_zip,
            &[
                ("offline-pack/keel-extension.json", valid_manifest, None),
                ("offline-pack/worker.js", b"console.log('ok');", None),
                ("__MACOSX/._keel-extension.json", b"meta", None),
            ],
        );
        let (state, manifest, upgrade_1) = install_archive(&store, ok_zip.to_str().unwrap()).unwrap();
        assert_eq!(state.ext_id, "offline-pack");
        assert_eq!(state.source_kind, "archive");
        assert!(!state.installed);
        assert!(upgrade_1.is_none());
        assert!(data_dir.join("extensions/offline-pack/worker.js").is_file());

        // Approve and enable, then verify upgrade preserves enabled state & returns upgrade info
        approve_extension_capabilities(&store, &manifest).unwrap();
        store.toggle_extension_install("offline-pack", true).unwrap();
        let (upgraded, _, upgrade_2) = install_archive(&store, ok_zip.to_str().unwrap()).unwrap();
        assert!(upgraded.installed);
        assert!(upgrade_2.as_ref().is_some_and(|u| u.was_installed && !u.reconsent_required));

        // 2. Zip-Slip (`../evil`) rejected
        let slip_zip = tmp.path().join("slip.keel-ext");
        build_zip(
            &slip_zip,
            &[
                ("keel-extension.json", valid_manifest, None),
                ("../evil.txt", b"pwned", None),
            ],
        );
        assert_eq!(
            install_archive(&store, slip_zip.to_str().unwrap())
                .unwrap_err()
                .code,
            "ERR_ARCHIVE_INVALID"
        );

        // 3. Absolute path rejected
        let abs_zip = tmp.path().join("abs.keel-ext");
        build_zip(
            &abs_zip,
            &[
                ("keel-extension.json", valid_manifest, None),
                ("/tmp/abs-evil.txt", b"pwned", None),
            ],
        );
        assert_eq!(
            install_archive(&store, abs_zip.to_str().unwrap())
                .unwrap_err()
                .code,
            "ERR_ARCHIVE_INVALID"
        );

        // 4. Unix symlink entry (S_IFLNK) rejected
        let sym_zip = tmp.path().join("sym.keel-ext");
        {
            let file = std::fs::File::create(&sym_zip).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            writer
                .start_file("keel-extension.json", SimpleFileOptions::default())
                .unwrap();
            writer.write_all(valid_manifest).unwrap();
            writer
                .add_symlink("worker.js", "/etc/passwd", SimpleFileOptions::default())
                .unwrap();
            writer.finish().unwrap();
        }
        assert_eq!(
            install_archive(&store, sym_zip.to_str().unwrap())
                .unwrap_err()
                .code,
            "ERR_ARCHIVE_INVALID"
        );

        // 5. Zip bomb (> 16 MiB decompressed from tiny compressed archive) rejected
        let bomb_zip = tmp.path().join("bomb.keel-ext");
        let bomb_payload = vec![b'0'; (MAX_ARCHIVE_BYTES as usize) + 64 * 1024];
        build_zip(
            &bomb_zip,
            &[
                ("keel-extension.json", valid_manifest, None),
                ("worker.js", &bomb_payload, None),
            ],
        );
        assert!(std::fs::metadata(&bomb_zip).unwrap().len() < 1024 * 1024);
        assert_eq!(
            install_archive(&store, bomb_zip.to_str().unwrap())
                .unwrap_err()
                .code,
            "ERR_ARCHIVE_INVALID"
        );
    }
}
