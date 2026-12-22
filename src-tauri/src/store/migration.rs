use anyhow::Result;
use std::path::{Path, PathBuf};

const TARGET_DIR_NAME: &str = ".keel";
pub const KEEL_DATA_DIR_ENV: &str = "KEEL_DATA_DIR";

/// Expand a leading `~` or `~/` (or `~\`) against `home`.
pub fn expand_tilde(raw: &str, home: &Path) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        return home.join(rest);
    }
    PathBuf::from(trimmed)
}

/// Resolve the Keel data directory, honoring an explicit `KEEL_DATA_DIR` override first
/// (with `~/` expansion) so isolated debug instances stay cleanly separated from `~/.keel`.
pub fn resolve_data_dir_with_override(home: &Path, env_override: Option<&str>) -> Result<PathBuf> {
    if let Some(raw) = env_override {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Ok(expand_tilde(trimmed, home));
        }
    }
    Ok(home.join(TARGET_DIR_NAME))
}

/// Resolve the default Keel data directory (`KEEL_DATA_DIR` or `~/.keel`).
pub fn resolve_default_data_dir() -> Result<PathBuf> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let override_val = std::env::var(KEEL_DATA_DIR_ENV).ok();
    resolve_data_dir_with_override(&home, override_val.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn resolves_default_keel_dir() -> Result<()> {
        let home = TempDir::new()?;
        let resolved = resolve_data_dir_with_override(home.path(), None)?;
        assert_eq!(resolved, home.path().join(".keel"));
        Ok(())
    }

    #[test]
    fn honors_env_override_and_tilde_expansion() -> Result<()> {
        let home = TempDir::new()?;
        let resolved_tilde =
            resolve_data_dir_with_override(home.path(), Some("~/.keel-self-debug"))?;
        assert_eq!(resolved_tilde, home.path().join(".keel-self-debug"));

        let abs = home.path().join("custom-keel-data");
        let resolved_abs = resolve_data_dir_with_override(home.path(), abs.to_str())?;
        assert_eq!(resolved_abs, abs);

        let resolved_blank = resolve_data_dir_with_override(home.path(), Some("   "))?;
        assert_eq!(resolved_blank, home.path().join(".keel"));
        Ok(())
    }
}
