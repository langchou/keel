use crate::acp::registry::augmented_path_env;
use crate::store::Store;
use crate::traits::StoreApi;
use crate::types::NodeCapabilityManifest;
use std::path::Path;
use std::sync::Arc;

/// Developer toolchains probed on the local node.
pub const PROBED_TOOLCHAINS: &[&str] = &[
    "xcodebuild",
    "xcrun",
    "cargo",
    "rustc",
    "pnpm",
    "node",
    "docker",
    "git",
    "python3",
    "nvidia-smi",
];

/// Coding agent CLIs probed on the local node: (canonical_name, candidate_binaries).
pub const PROBED_AGENT_ENGINES: &[(&str, &[&str])] = &[
    ("agy", &["agy"]),
    ("claude", &["claude", "claude-code-acp"]),
    ("codex", &["codex", "codex-acp"]),
    ("gemini", &["gemini"]),
    ("opencode", &["opencode"]),
    ("goose", &["goose"]),
];

pub fn detect_os() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        std::env::consts::OS
    }
}

pub fn detect_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        std::env::consts::ARCH
    }
}

fn is_generic_hostname(name: &str) -> bool {
    let lower = name.trim().trim_end_matches(".local").to_ascii_lowercase();
    lower.is_empty()
        || lower == "localhost"
        || lower == "localhost.localdomain"
        || lower == "bogon"
}

#[cfg(target_os = "macos")]
fn macos_scutil_name(key: &str) -> Option<String> {
    let output = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", key])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8(output.stdout).ok()?;
    let trimmed = raw.trim().trim_end_matches(".local").trim();
    if is_generic_hostname(trimmed) {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Returns all known local hostname aliases for this machine (used to self-heal orphaned local Bots
/// if the host switched between `hostname`, macOS `LocalHostName`/`ComputerName`, or `localhost`).
pub fn detect_local_hostname_aliases() -> Vec<String> {
    let mut out = Vec::new();
    let mut push_unique = |val: &str| {
        let trimmed = val.trim().trim_end_matches(".local").trim();
        if !trimmed.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(trimmed)) {
            out.push(trimmed.to_string());
        }
    };

    if let Ok(v) = std::env::var("KEEL_HOST_NAME") {
        push_unique(&v);
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(local) = macos_scutil_name("LocalHostName") {
            push_unique(&local);
        }
        if let Some(comp) = macos_scutil_name("ComputerName") {
            push_unique(&comp);
        }
    }
    if let Ok(output) = std::process::Command::new("hostname").output() {
        if output.status.success() {
            if let Ok(raw) = String::from_utf8(output.stdout) {
                push_unique(&raw);
            }
        }
    }
    for var in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(v) = std::env::var(var) {
            push_unique(&v);
        }
    }
    push_unique("localhost");
    out
}

pub fn detect_hostname() -> String {
    if let Ok(v) = std::env::var("KEEL_HOST_NAME") {
        let trimmed = v.trim();
        if !is_generic_hostname(trimmed) {
            return trimmed.to_string();
        }
    }

    // On macOS, BSD `hostname` frequently flips to `localhost` under VPN / Clash / DHCP changes;
    // prefer stable `scutil --get LocalHostName` / `ComputerName` first.
    #[cfg(target_os = "macos")]
    {
        if let Some(local) = macos_scutil_name("LocalHostName") {
            return local;
        }
        if let Some(comp) = macos_scutil_name("ComputerName") {
            return comp;
        }
    }

    if let Ok(output) = std::process::Command::new("hostname").output() {
        if output.status.success() {
            if let Ok(raw) = String::from_utf8(output.stdout) {
                let trimmed = raw.trim().trim_end_matches(".local").trim();
                if !is_generic_hostname(trimmed) {
                    return trimmed.to_string();
                }
            }
        }
    }

    for var in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(v) = std::env::var(var) {
            let trimmed = v.trim();
            if !is_generic_hostname(trimmed) {
                return trimmed.to_string();
            }
        }
    }

    "keel-node".to_string()
}

fn binary_exists_in_path(binary: &str, search_path: &str) -> bool {
    which::which_in(binary, Some(search_path), ".").is_ok()
}

pub fn probe_installed_tools() -> Vec<String> {
    let search_path = augmented_path_env();
    PROBED_TOOLCHAINS
        .iter()
        .filter(|tool| binary_exists_in_path(tool, &search_path))
        .map(|tool| (*tool).to_string())
        .collect()
}

pub fn probe_installed_agent_clis() -> Vec<String> {
    let search_path = augmented_path_env();
    PROBED_AGENT_ENGINES
        .iter()
        .filter(|(_, candidates)| {
            candidates
                .iter()
                .any(|bin| binary_exists_in_path(bin, &search_path))
        })
        .map(|(canonical, _)| (*canonical).to_string())
        .collect()
}

/// Parse POSIX `df -Pk` output and return available gigabytes (GiB, 1 decimal place).
pub fn parse_df_pk_available_gb(stdout: &str) -> Option<f64> {
    let data_line = stdout
        .lines()
        .skip(1)
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .last()?;
    let cols: Vec<&str> = data_line.split_whitespace().collect();
    if cols.len() < 4 {
        return None;
    }
    // POSIX `df -Pk` columns: Filesystem, 1024-blocks, Used, Available, Capacity, Mounted on
    let avail_kib: u64 = cols[3].parse().ok()?;
    let gb = (avail_kib as f64) / (1024.0 * 1024.0);
    Some((gb * 10.0).round() / 10.0)
}

#[cfg(unix)]
pub fn detect_free_disk_gb(path: &Path) -> f64 {
    let target = if path.exists() {
        path
    } else {
        Path::new("/")
    };
    std::process::Command::new("df")
        .args(["-Pk"])
        .arg(target)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| parse_df_pk_available_gb(&s))
        .unwrap_or(0.0)
}

#[cfg(windows)]
pub fn detect_free_disk_gb(path: &Path) -> f64 {
    let drive = path
        .to_string_lossy()
        .chars()
        .next()
        .filter(|c| c.is_ascii_alphabetic())
        .unwrap_or('C');
    let ps_cmd = format!(
        "(Get-PSDrive -Name '{}').Free",
        drive.to_ascii_uppercase()
    );
    std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &ps_cmd])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|bytes| {
            let gb = (bytes as f64) / (1024.0 * 1024.0 * 1024.0);
            (gb * 10.0).round() / 10.0
        })
        .unwrap_or(0.0)
}

#[cfg(not(any(unix, windows)))]
pub fn detect_free_disk_gb(_path: &Path) -> f64 {
    0.0
}

/// Build flat capability tags from a probed `NodeCapabilityManifest` for peer summaries.
pub fn capability_tags_from_manifest(manifest: &NodeCapabilityManifest) -> Vec<String> {
    let mut tags = Vec::with_capacity(2 + manifest.tools.len() + manifest.engines.len());
    tags.push(format!("os:{}", manifest.os));
    tags.push(format!("arch:{}", manifest.arch));
    for tool in &manifest.tools {
        if !tags.contains(tool) {
            tags.push(tool.clone());
        }
    }
    for engine in &manifest.engines {
        if !tags.contains(engine) {
            tags.push(engine.clone());
        }
    }
    tags
}

/// Synchronous local capability probe (intended to be called from `spawn_blocking` in async contexts).
pub fn probe_local_capabilities_sync(store: &Store) -> NodeCapabilityManifest {
    let os = detect_os().to_string();
    let arch = detect_arch().to_string();
    let hostname = detect_hostname();
    let tools = probe_installed_tools();
    let engines = probe_installed_agent_clis();

    let mut bound_repos: Vec<String> = store
        .list_repos()
        .unwrap_or_default()
        .into_iter()
        .map(|r| {
            let n = r.name.trim();
            if n.is_empty() {
                r.id
            } else {
                n.to_string()
            }
        })
        .collect();

    if let Ok(bindings) = store.list_project_bindings() {
        for b in bindings {
            if b.binding_role != "metadata_only" && !bound_repos.contains(&b.project_key) {
                if let Some(local_id) = b.local_repo_id {
                    if !bound_repos.iter().any(|r| r.eq_ignore_ascii_case(&local_id)) {
                        bound_repos.push(local_id);
                    }
                } else {
                    bound_repos.push(b.project_key);
                }
            }
        }
    }

    let policy = store.get_inbound_policy().unwrap_or_default();
    let free_disk_gb = detect_free_disk_gb(store.data_dir());

    NodeCapabilityManifest {
        os,
        arch,
        hostname,
        tools,
        engines,
        bound_repos,
        free_disk_gb,
        disk_budget_gb: policy.ephemeral_disk_budget_gb,
        probed_at: chrono::Utc::now().to_rfc3339(),
    }
}

/// Non-blocking async local capability probe offloaded to Tokio's blocking pool.
pub async fn probe_local_capabilities(store: Arc<Store>) -> NodeCapabilityManifest {
    let fallback_store = store.clone();
    tokio::task::spawn_blocking(move || probe_local_capabilities_sync(&store))
        .await
        .unwrap_or_else(|_| probe_local_capabilities_sync(&fallback_store))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_parse_df_pk_available_gb_macos_and_linux() {
        let mac_df = "\
Filesystem     1024-blocks      Used Available Capacity iused     ifree %iused  Mounted on
/dev/disk3s5     482797652 210000000 104857600    44%  500000 100000000    0%   /System/Volumes/Data
";
        assert_eq!(parse_df_pk_available_gb(mac_df), Some(100.0));

        let linux_df = "\
Filesystem     1024-blocks     Used Available Capacity Mounted on
/dev/sda1         50000000 23785600  26214400      48% /
";
        assert_eq!(parse_df_pk_available_gb(linux_df), Some(25.0));

        assert_eq!(parse_df_pk_available_gb(""), None);
    }

    #[tokio::test]
    async fn test_live_local_capability_probe_non_blocking() -> anyhow::Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().join(".keel"))?);
        store.add_repo("Keel Core".into(), tmp.path().display().to_string())?;

        let manifest = probe_local_capabilities(store.clone()).await;

        assert!(
            matches!(manifest.os.as_str(), "macos" | "windows" | "linux"),
            "unexpected os: {}",
            manifest.os
        );
        assert!(
            matches!(manifest.arch.as_str(), "arm64" | "x86_64"),
            "unexpected arch: {}",
            manifest.arch
        );
        assert!(!manifest.hostname.trim().is_empty());
        assert!(
            manifest.tools.contains(&"cargo".to_string())
                || manifest.tools.contains(&"git".to_string()),
            "expected at least cargo or git in probed tools: {:?}",
            manifest.tools
        );
        assert!(
            manifest.bound_repos.iter().any(|r| r == "Keel Core"),
            "expected bound_repos to include added repo: {:?}",
            manifest.bound_repos
        );
        assert!(
            manifest.free_disk_gb >= 0.0,
            "free_disk_gb should be non-negative: {}",
            manifest.free_disk_gb
        );
        assert_eq!(manifest.disk_budget_gb, 8);
        assert!(!manifest.probed_at.is_empty());

        let tags = capability_tags_from_manifest(&manifest);
        assert!(tags.contains(&format!("os:{}", manifest.os)));
        assert!(tags.contains(&format!("arch:{}", manifest.arch)));

        Ok(())
    }
}
