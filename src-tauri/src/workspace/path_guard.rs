use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// Explicit `.env.*` template filenames that contain no live secrets and remain readable/writable
/// inside an allowed workspace root.
const ALLOWED_ENV_TEMPLATES: &[&str] = &[".env.example", ".env.sample", ".env.template"];

/// Sensitive dot-directories blocked regardless of allowed workspace roots.
const SENSITIVE_DIR_NAMES: &[&str] = &[".ssh", ".aws", ".gnupg", ".kube"];

/// Sensitive exact filenames blocked regardless of allowed workspace roots.
const SENSITIVE_KEY_FILENAMES: &[&str] = &["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa"];

/// Sensitive private-key/keystore extensions blocked regardless of allowed workspace roots.
const SENSITIVE_KEY_EXTENSIONS: &[&str] = &["pem", "key", "p12", "pfx"];

/// Expands a leading `~`, `~/`, or `~\` using the user's home directory.
pub fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        if let Some(home) = resolve_home_dir() {
            let suffix = trimmed
                .trim_start_matches('~')
                .trim_start_matches(['/', '\\']);
            return if suffix.is_empty() {
                home
            } else {
                home.join(suffix)
            };
        }
    }
    PathBuf::from(trimmed)
}

fn resolve_home_dir() -> Option<PathBuf> {
    dirs::home_dir().or_else(|| {
        std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
    })
}

fn home_sensitive_prefixes() -> Vec<PathBuf> {
    let mut prefixes = Vec::new();
    if let Some(home) = resolve_home_dir() {
        let mut homes = vec![home.clone()];
        if let Ok(canon_home) = std::fs::canonicalize(&home) {
            if canon_home != home {
                homes.push(canon_home);
            }
        }
        for h in homes {
            for dir in SENSITIVE_DIR_NAMES {
                prefixes.push(h.join(dir));
            }
            prefixes.push(h.join(".keel").join("mesh-vault"));
        }
    }
    if let Ok(raw_data_dir) = std::env::var("KEEL_DATA_DIR") {
        let trimmed = raw_data_dir.trim();
        if !trimmed.is_empty() {
            let data_dir = expand_tilde(trimmed);
            prefixes.push(data_dir.join("mesh-vault"));
            if let Ok(canon) = std::fs::canonicalize(&data_dir) {
                prefixes.push(canon.join("mesh-vault"));
            }
        }
    }
    prefixes
}

fn is_sensitive_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower == ".env" || (lower.starts_with(".env.") && !ALLOWED_ENV_TEMPLATES.contains(&lower.as_str()))
    {
        return true;
    }
    if SENSITIVE_KEY_FILENAMES.contains(&lower.as_str()) {
        return true;
    }
    if let Some(ext) = Path::new(&lower).extension().and_then(|e| e.to_str()) {
        if SENSITIVE_KEY_EXTENSIONS.contains(&ext) {
            return true;
        }
    }
    false
}

/// Rejects sensitive host credential directories, `.env` secret files (except `.env.example`,
/// `.env.sample`, `.env.template`), and private key files/extensions regardless of workspace root.
pub fn check_sensitive_path(path: &Path) -> Result<(), String> {
    // 1. Check explicit home-relative sensitive directories (both raw and canonical home).
    for prefix in home_sensitive_prefixes() {
        if path.starts_with(&prefix) {
            return Err(format!(
                "access denied: sensitive credential path is blocked ({})",
                path.display()
            ));
        }
    }

    // 2. Check path components case-insensitively so `.ssh`, `.aws`, `.gnupg`, `.kube`,
    //    and `.keel/mesh-vault` are blocked even when symlinked, copied, or under custom roots.
    let mut prev_was_keel = false;
    for comp in path.components() {
        if let Component::Normal(seg) = comp {
            let lower = seg.to_string_lossy().to_ascii_lowercase();
            if SENSITIVE_DIR_NAMES.contains(&lower.as_str()) {
                return Err(format!(
                    "access denied: sensitive credential directory '{}' is blocked",
                    seg.to_string_lossy()
                ));
            }
            if prev_was_keel && lower == "mesh-vault" {
                return Err(
                    "access denied: Keel mesh-vault directory is blocked".to_string(),
                );
            }
            prev_was_keel = lower == ".keel";
        } else {
            prev_was_keel = false;
        }
    }

    // 3. Check final filename for `.env` secrets and private key files/extensions.
    if let Some(file_name) = path.file_name().and_then(|n| n.to_str()) {
        if is_sensitive_filename(file_name) {
            return Err(format!(
                "access denied: sensitive file '{}' is blocked",
                file_name
            ));
        }
    }

    Ok(())
}

/// Resolves a path component-by-component, canonicalizing every existing prefix and rejecting
/// dangling symlinks so neither `..` traversal nor symlink escapes can bypass workspace roots.
fn resolve_with_nearest_ancestor(candidate: &Path) -> Result<PathBuf, String> {
    let mut cur = PathBuf::new();
    let mut saw_root = false;

    for comp in candidate.components() {
        match comp {
            Component::Prefix(prefix) => {
                cur.push(prefix.as_os_str());
            }
            Component::RootDir => {
                cur.push(Component::RootDir.as_os_str());
                saw_root = true;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if !cur.pop() && !saw_root {
                    return Err(format!(
                        "access denied: invalid parent traversal in path '{}'",
                        candidate.display()
                    ));
                }
                if cur.exists() {
                    if let Ok(canon) = std::fs::canonicalize(&cur) {
                        cur = canon;
                    }
                }
            }
            Component::Normal(seg) => {
                let next = cur.join(seg);
                match std::fs::symlink_metadata(&next) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            cur = std::fs::canonicalize(&next).map_err(|_| {
                                format!(
                                    "access denied: dangling symlink cannot be safely verified ({})",
                                    next.display()
                                )
                            })?;
                        } else {
                            cur = std::fs::canonicalize(&next).unwrap_or(next);
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        cur = next;
                    }
                    Err(err) => {
                        return Err(format!(
                            "access denied: failed to inspect path '{}': {err}",
                            next.display()
                        ));
                    }
                }
            }
        }
    }

    Ok(cur)
}

fn canonicalize_allowed_roots(allowed_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for raw_root in allowed_roots {
        let raw_str = raw_root.to_string_lossy();
        let trimmed = raw_str.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            continue;
        }
        let expanded = expand_tilde(trimmed);
        if let Ok(canon) = std::fs::canonicalize(&expanded) {
            if canon.is_dir() && !roots.contains(&canon) {
                roots.push(canon);
            }
        }
    }
    roots
}

fn validate_candidate(
    candidate: &Path,
    canonical_roots: &[PathBuf],
    allow_missing_leaf: bool,
) -> Result<PathBuf, String> {
    // Block sensitive path names even before following symlinks.
    check_sensitive_path(candidate)?;

    let (resolved, existed) = match std::fs::symlink_metadata(candidate) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                let canon = std::fs::canonicalize(candidate).map_err(|_| {
                    format!(
                        "access denied: dangling symlink cannot be safely verified ({})",
                        candidate.display()
                    )
                })?;
                (canon, true)
            } else {
                let canon = std::fs::canonicalize(candidate).map_err(|e| {
                    format!("failed to canonicalize path '{}': {e}", candidate.display())
                })?;
                (canon, true)
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            let resolved = resolve_with_nearest_ancestor(candidate)?;
            (resolved, false)
        }
        Err(err) => {
            return Err(format!(
                "cannot access path '{}': {err}",
                candidate.display()
            ));
        }
    };

    // Block sensitive targets after symlink & ancestor resolution.
    check_sensitive_path(&resolved)?;

    // Enforce strict canonical confinement to at least one registered workspace root.
    if !canonical_roots.iter().any(|root| resolved.starts_with(root)) {
        return Err(format!(
            "access denied: path escapes workspace root (path traversal blocked): {}",
            resolved.display()
        ));
    }

    if !existed && !allow_missing_leaf {
        return Err(format!(
            "file or directory does not exist: {}",
            resolved.display()
        ));
    }

    Ok(resolved)
}

/// Validates that `raw_path` contains no NUL bytes, does not touch sensitive host credentials or
/// secret files, and resolves canonically within at least one directory in `allowed_roots`.
///
/// When `allow_missing_leaf` is `true` (e.g. file writes creating a new file or nested directory),
/// the nearest existing ancestor is canonicalized to defeat symlink and `..` escapes.
pub fn validate_workspace_path(
    allowed_roots: &[PathBuf],
    raw_path: &str,
    allow_missing_leaf: bool,
) -> Result<PathBuf, String> {
    if raw_path.contains('\0') {
        return Err("access denied: path contains NUL byte".to_string());
    }
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("access denied: path must not be empty".to_string());
    }

    let expanded = expand_tilde(trimmed);
    // Always enforce sensitive-path blocklist up front regardless of roots or existence.
    check_sensitive_path(&expanded)?;

    let canonical_roots = canonicalize_allowed_roots(allowed_roots);
    if canonical_roots.is_empty() {
        return Err(
            "access denied: no registered workspace roots available to authorize file access"
                .to_string(),
        );
    }

    if expanded.is_absolute() {
        return validate_candidate(&expanded, &canonical_roots, allow_missing_leaf);
    }

    // Relative path: if reading an existing file across multiple roots, check each root for a match.
    if !allow_missing_leaf && canonical_roots.len() > 1 {
        for root in &canonical_roots {
            let candidate = root.join(&expanded);
            if std::fs::symlink_metadata(&candidate).is_ok() {
                return validate_candidate(&candidate, &canonical_roots, false);
            }
        }
    }

    let candidate = canonical_roots[0].join(&expanded);
    validate_candidate(&candidate, &canonical_roots, allow_missing_leaf)
}

/// Collects all authorized workspace roots from persistent store state (registered repos,
/// thread worktrees, pasted attachment cache) plus any live ACP session `cwd` directories.
pub fn collect_store_allowed_roots(
    store: &crate::store::Store,
    active_cwds: &[String],
) -> Vec<PathBuf> {
    use crate::traits::StoreApi;

    let mut roots: Vec<PathBuf> = Vec::new();
    let mut push_root = |raw: &str| {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !trimmed.contains('\0') {
            let p = expand_tilde(trimmed);
            if !roots.contains(&p) {
                roots.push(p);
            }
        }
    };

    if let Ok(repos) = store.list_repos() {
        for repo in repos {
            push_root(&repo.path);
        }
    }

    if let Ok(threads) = store.list_threads() {
        for thread in threads {
            if let Some(wt) = thread.worktree_path.as_deref() {
                push_root(wt);
            }
        }
    }

    for cwd in active_cwds {
        push_root(cwd);
    }

    // Allow previewing pasted image attachments without exposing `keel.db` or `mesh-vault`.
    let attachments_dir = store.data_dir().join("attachments");
    if attachments_dir.is_dir() && !roots.contains(&attachments_dir) {
        roots.push(attachments_dir);
    }

    roots
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn rejects_sensitive_paths_traversal_symlinks_and_allows_valid_workspace_files() {
        let base = tempfile::tempdir().unwrap();
        let workspace = base.path().join("workspace");
        let outside = base.path().join("outside");
        let sibling = base.path().join("workspace-evil");
        fs::create_dir_all(workspace.join("src")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&sibling).unwrap();

        let valid_file = workspace.join("src/main.rs");
        fs::write(&valid_file, "fn main() {}\n").unwrap();
        let env_example = workspace.join(".env.example");
        fs::write(&env_example, "API_KEY=changeme\n").unwrap();
        let env_sample = workspace.join(".env.sample");
        fs::write(&env_sample, "API_KEY=changeme\n").unwrap();
        let env_template = workspace.join(".env.template");
        fs::write(&env_template, "API_KEY=changeme\n").unwrap();

        let dot_env = workspace.join(".env");
        fs::write(&dot_env, "SECRET=topsecret\n").unwrap();
        let dot_env_local = workspace.join(".env.local");
        fs::write(&dot_env_local, "SECRET=local\n").unwrap();
        let pem_file = workspace.join("server.pem");
        let pem_header = ["-----", "BEGIN ", "PRIVATE ", "KEY-----\n"].concat();
        fs::write(&pem_file, pem_header).unwrap();
        let key_file = workspace.join("tls.key");
        fs::write(&key_file, "private").unwrap();
        let p12_file = workspace.join("cert.p12");
        fs::write(&p12_file, "pkcs12").unwrap();
        let id_rsa = workspace.join("id_rsa");
        fs::write(&id_rsa, "ssh-key").unwrap();
        let id_ed25519 = workspace.join("id_ed25519");
        fs::write(&id_ed25519, "ssh-key").unwrap();

        let outside_secret = outside.join("escape.txt");
        fs::write(&outside_secret, "outside").unwrap();
        let sibling_file = sibling.join("peek.txt");
        fs::write(&sibling_file, "sibling").unwrap();

        let roots = vec![workspace.clone()];

        // 1. Valid files inside workspace succeed (absolute, relative, templates, new nested write)
        let ok_abs =
            validate_workspace_path(&roots, &valid_file.display().to_string(), false).unwrap();
        assert_eq!(ok_abs, fs::canonicalize(&valid_file).unwrap());

        let ok_rel = validate_workspace_path(&roots, "src/main.rs", false).unwrap();
        assert_eq!(ok_rel, fs::canonicalize(&valid_file).unwrap());

        for tmpl in [".env.example", ".env.sample", ".env.template"] {
            assert!(
                validate_workspace_path(&roots, tmpl, false).is_ok(),
                "expected template {tmpl} to be allowed"
            );
        }

        let ok_new = validate_workspace_path(&roots, "new_dir/sub/file.rs", true).unwrap();
        assert!(ok_new.starts_with(fs::canonicalize(&workspace).unwrap()));
        assert!(ok_new.ends_with("new_dir/sub/file.rs"));

        // 2. Reject NUL bytes
        assert!(validate_workspace_path(&roots, "src/main.rs\0.txt", false).is_err());

        // 3. Reject sensitive host paths regardless of workspace root
        for sensitive in [
            "~/.ssh/id_rsa",
            "~/.ssh/config",
            "~/.aws/credentials",
            "~/.gnupg/secring.gpg",
            "~/.kube/config",
            "~/.keel/mesh-vault/device.key",
        ] {
            let err = validate_workspace_path(&roots, sensitive, false)
                .expect_err(&format!("expected {sensitive} to be blocked"));
            assert!(
                err.to_ascii_lowercase().contains("denied")
                    || err.to_ascii_lowercase().contains("blocked"),
                "unexpected error for {sensitive}: {err}"
            );
        }

        // 4. Reject `.env`, `.env.*` (non-template), and private key files even inside workspace
        for blocked_in_ws in [
            ".env",
            ".env.local",
            ".env.production",
            "server.pem",
            "tls.key",
            "cert.p12",
            "id_rsa",
            "id_ed25519",
        ] {
            assert!(
                validate_workspace_path(&roots, blocked_in_ws, false).is_err(),
                "expected read of {blocked_in_ws} to be blocked"
            );
            assert!(
                validate_workspace_path(&roots, blocked_in_ws, true).is_err(),
                "expected write of {blocked_in_ws} to be blocked"
            );
        }

        // 5. Reject `../escape`, missing-dir traversal, absolute outside path, and sibling prefix collision
        assert!(validate_workspace_path(&roots, "../outside/escape.txt", false).is_err());
        assert!(validate_workspace_path(&roots, "../outside/new.txt", true).is_err());
        assert!(validate_workspace_path(&roots, "nonexistent/../../outside/new.txt", true).is_err());
        assert!(
            validate_workspace_path(&roots, &outside_secret.display().to_string(), false).is_err()
        );
        assert!(
            validate_workspace_path(&roots, &sibling_file.display().to_string(), false).is_err()
        );

        // 6. Reject symlink escapes (file symlink, directory symlink, dangling symlink)
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let file_link = workspace.join("src/link_escape.txt");
            symlink(&outside_secret, &file_link).unwrap();
            assert!(
                validate_workspace_path(&roots, &file_link.display().to_string(), false).is_err(),
                "symlink pointing outside root must be rejected on read"
            );
            assert!(
                validate_workspace_path(&roots, &file_link.display().to_string(), true).is_err(),
                "symlink pointing outside root must be rejected on write"
            );

            let dir_link = workspace.join("src/dir_escape");
            symlink(&outside, &dir_link).unwrap();
            assert!(
                validate_workspace_path(&roots, "src/dir_escape/brand_new.txt", true).is_err(),
                "write through directory symlink outside root must be rejected"
            );

            let dangling_link = workspace.join("src/dangling_escape");
            symlink(outside.join("does_not_exist.txt"), &dangling_link).unwrap();
            assert!(
                validate_workspace_path(&roots, "src/dangling_escape", true).is_err(),
                "dangling symlink must be rejected on write"
            );
        }
    }
}
