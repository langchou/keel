use std::borrow::Cow;
use std::collections::HashSet;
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

/// macOS TCC-protected media/library top-level directories directly under `$HOME`.
///
/// Traversing or watching these triggers macOS TCC prompts (`kTCCServiceMediaLibrary`,
/// `kTCCServicePhotos`, etc.) attributed to `Keel.app`. Anchored strictly to `$HOME/<name>` so
/// ordinary code-repository subfolders like `<repo>/src/Music` or `<repo>/Library` stay unaffected.
pub const MACOS_TCC_PROTECTED_HOME_SUBDIRS: &[&str] = &["Music", "Pictures", "Movies", "Library"];

/// User home folders protected by macOS Desktop/Documents/Downloads TCC policies.
/// Skipped whenever traversal descends from outside them (e.g. an ancestor directory), while
/// still allowing an explicitly opened project located inside them (e.g. `~/Documents/my-repo`).
pub const MACOS_TCC_USER_HOME_FOLDERS: &[&str] =
    &["Desktop", "Documents", "Downloads", "Applications", "Public"];

/// macOS media-library bundle package extensions (matched case-insensitively on any component).
pub const MACOS_TCC_MEDIA_BUNDLE_EXTENSIONS: &[&str] = &[
    "musiclibrary",
    "photoslibrary",
    "tvlibrary",
    "photolibrary",
    "migratedphotolibrary",
    "aplibrary",
    "ituneslibrary",
];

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

fn is_filesystem_root(path: &Path) -> bool {
    path.is_absolute() && path.parent().is_none()
}

/// Pure lexical path normalization resolving `.` and `..` without touching the filesystem.
pub(crate) fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut has_root = false;
    let mut normal_depth = 0usize;

    for comp in path.components() {
        match comp {
            Component::Prefix(prefix) => {
                out.push(prefix.as_os_str());
            }
            Component::RootDir => {
                out.push(Component::RootDir.as_os_str());
                has_root = true;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if normal_depth > 0 {
                    out.pop();
                    normal_depth -= 1;
                } else if !has_root {
                    out.push(Component::ParentDir.as_os_str());
                }
            }
            Component::Normal(seg) => {
                out.push(seg);
                normal_depth += 1;
            }
        }
    }
    out
}

fn is_tcc_subdir_candidate_name(name: &str) -> bool {
    MACOS_TCC_PROTECTED_HOME_SUBDIRS
        .iter()
        .any(|d| name.eq_ignore_ascii_case(d))
        || MACOS_TCC_USER_HOME_FOLDERS
            .iter()
            .any(|d| name.eq_ignore_ascii_case(d))
}

fn component_eq_tcc(a: Component<'_>, b: Component<'_>) -> bool {
    match (a, b) {
        (Component::Normal(sa), Component::Normal(sb)) => {
            if cfg!(any(target_os = "macos", target_os = "windows")) {
                match (sa.to_str(), sb.to_str()) {
                    (Some(xa), Some(xb)) => xa.eq_ignore_ascii_case(xb),
                    _ => sa == sb,
                }
            } else {
                sa == sb
            }
        }
        _ => a == b,
    }
}

fn path_eq_tcc(a: &Path, b: &Path) -> bool {
    let mut ca = a.components();
    let mut cb = b.components();
    loop {
        match (ca.next(), cb.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if component_eq_tcc(x, y) => continue,
            _ => return false,
        }
    }
}

/// Checks whether `path` starts with `prefix`. On macOS/Windows every normal component is matched
/// ASCII case-insensitively; on other Unix platforms the final TCC subdir component is still
/// matched ASCII case-insensitively so `$HOME/music` and `$HOME/Music` are both protected.
fn path_starts_with_tcc(path: &Path, prefix: &Path, case_insensitive_last: bool) -> bool {
    let mut path_iter = path.components();
    let mut prefix_iter = prefix.components().peekable();
    while let Some(p_comp) = prefix_iter.next() {
        let Some(t_comp) = path_iter.next() else {
            return false;
        };
        let is_last = prefix_iter.peek().is_none();
        let matched = if is_last && case_insensitive_last {
            match (t_comp, p_comp) {
                (Component::Normal(sa), Component::Normal(sb)) => match (sa.to_str(), sb.to_str())
                {
                    (Some(xa), Some(xb)) => xa.eq_ignore_ascii_case(xb),
                    _ => sa == sb,
                },
                _ => t_comp == p_comp,
            }
        } else {
            component_eq_tcc(t_comp, p_comp)
        };
        if !matched {
            return false;
        }
    }
    true
}

/// Precomputed, zero-syscall hot-path filter for `$HOME` root guards, sensitive credential
/// prefixes, and macOS TCC protected directories. Construct once per directory walk / watcher
/// scan via [`TccPathFilter::from_system`] (or [`TccPathFilter::for_home`] in deterministic tests).
#[derive(Debug, Clone)]
pub struct TccPathFilter {
    home_roots: Vec<PathBuf>,
    home_parents: Vec<PathBuf>,
    sensitive_prefixes: Vec<PathBuf>,
    tcc_protected_prefixes: Vec<PathBuf>,
    tcc_user_folder_prefixes: Vec<PathBuf>,
}

/// Per-walk fast-path guard derived from [`TccPathFilter`] and a single `scan_root`.
///
/// For ordinary code repositories (e.g. `~/code/app`), `scan_root` is never an ancestor of
/// `$HOME`, so non-symlink per-entry checks collapse to a single O(1) bundle-extension check
/// on `entry_name` with zero ancestor re-walks and zero prefix scans.
#[derive(Debug)]
pub struct WalkTccGuard<'a> {
    filter: &'a TccPathFilter,
    scan_root: PathBuf,
    scan_root_can_reach_home_subdirs: bool,
    active_user_folder_prefixes: Vec<&'a PathBuf>,
}

impl<'a> WalkTccGuard<'a> {
    /// Returns `true` if `entry_path` (with basename `entry_name`) must be skipped during
    /// recursive traversal under `scan_root`. Checks only `entry_name` for media bundles
    /// (avoiding O(depth) ancestor re-walks) and skips prefix scans completely when `scan_root`
    /// cannot reach `$HOME` subdirectories.
    pub fn should_skip_entry(&self, entry_path: &Path, entry_name: &str) -> bool {
        if TccPathFilter::is_media_bundle_name(entry_name) {
            return true;
        }
        if !self.scan_root_can_reach_home_subdirs || !is_tcc_subdir_candidate_name(entry_name) {
            return false;
        }
        if self
            .filter
            .tcc_protected_prefixes
            .iter()
            .any(|prefix| path_starts_with_tcc(entry_path, prefix, true))
        {
            return true;
        }
        self.active_user_folder_prefixes
            .iter()
            .any(|uf| path_starts_with_tcc(entry_path, uf, true))
    }

    /// Inspects a symlink via bounded `read_link` hops (never calling `stat()`) and returns
    /// `true` if its lexically resolved target hits `$HOME`, `/`, macOS TCC media/library dirs,
    /// media bundles, or out-of-scope Desktop/Documents/Downloads folders.
    pub fn is_symlink_target_tcc_protected(&self, link_path: &Path) -> bool {
        self.filter
            .is_symlink_target_tcc_protected(&self.scan_root, link_path)
    }
}

impl TccPathFilter {
    /// Builds a filter anchored to the active host's home directory (at most 1 canonicalize call).
    pub fn from_system() -> Self {
        let home = resolve_home_dir();
        Self::for_home(home.as_deref())
    }

    /// Deterministic constructor accepting an explicit `home_dir` (ideal for unit tests).
    pub fn for_home(home_dir: Option<&Path>) -> Self {
        let mut home_roots: Vec<PathBuf> = Vec::new();
        let mut home_parents: Vec<PathBuf> = Vec::new();
        let mut sensitive_prefixes: Vec<PathBuf> = Vec::new();
        let mut tcc_protected_prefixes: Vec<PathBuf> = Vec::new();
        let mut tcc_user_folder_prefixes: Vec<PathBuf> = Vec::new();

        if let Some(home) = home_dir.filter(|h| !h.as_os_str().is_empty()) {
            let mut candidates = vec![normalize_lexical(home)];
            if let Ok(canon) = std::fs::canonicalize(home) {
                if !candidates.iter().any(|existing| path_eq_tcc(existing, &canon)) {
                    candidates.push(canon);
                }
            }
            for h in candidates {
                if let Some(parent) = h.parent() {
                    if !parent.as_os_str().is_empty()
                        && !is_filesystem_root(parent)
                        && !home_parents.iter().any(|p| path_eq_tcc(p, parent))
                    {
                        home_parents.push(parent.to_path_buf());
                    }
                }
                for dir in SENSITIVE_DIR_NAMES {
                    let joined = h.join(dir);
                    if !sensitive_prefixes.iter().any(|p| p == &joined) {
                        sensitive_prefixes.push(joined);
                    }
                }
                let vault = h.join(".keel").join("mesh-vault");
                if !sensitive_prefixes.iter().any(|p| p == &vault) {
                    sensitive_prefixes.push(vault);
                }
                for sub in MACOS_TCC_PROTECTED_HOME_SUBDIRS {
                    let joined = h.join(sub);
                    if !tcc_protected_prefixes
                        .iter()
                        .any(|p| path_eq_tcc(p, &joined))
                    {
                        tcc_protected_prefixes.push(joined);
                    }
                }
                for sub in MACOS_TCC_USER_HOME_FOLDERS {
                    let joined = h.join(sub);
                    if !tcc_user_folder_prefixes
                        .iter()
                        .any(|p| path_eq_tcc(p, &joined))
                    {
                        tcc_user_folder_prefixes.push(joined);
                    }
                }
                home_roots.push(h);
            }
        }

        if let Ok(raw_data_dir) = std::env::var("KEEL_DATA_DIR") {
            let trimmed = raw_data_dir.trim();
            if !trimmed.is_empty() {
                let data_dir = expand_tilde_with_home(trimmed, home_dir);
                let raw_vault = data_dir.join("mesh-vault");
                if !sensitive_prefixes.iter().any(|p| p == &raw_vault) {
                    sensitive_prefixes.push(raw_vault);
                }
                if let Ok(canon) = std::fs::canonicalize(&data_dir) {
                    let canon_vault = canon.join("mesh-vault");
                    if !sensitive_prefixes.iter().any(|p| p == &canon_vault) {
                        sensitive_prefixes.push(canon_vault);
                    }
                }
            }
        }

        Self {
            home_roots,
            home_parents,
            sensitive_prefixes,
            tcc_protected_prefixes,
            tcc_user_folder_prefixes,
        }
    }

    /// Creates a per-walk fast-path guard bound to `scan_root`.
    pub fn for_walk(&self, scan_root: &Path) -> WalkTccGuard<'_> {
        let norm_root = normalize_lexical(scan_root);
        let scan_root_can_reach_home_subdirs = self
            .home_roots
            .iter()
            .any(|h| path_starts_with_tcc(h, &norm_root, false));
        let active_user_folder_prefixes = if scan_root_can_reach_home_subdirs {
            self.tcc_user_folder_prefixes
                .iter()
                .filter(|uf| !path_starts_with_tcc(&norm_root, uf, true))
                .collect()
        } else {
            Vec::new()
        };
        WalkTccGuard {
            filter: self,
            scan_root: norm_root,
            scan_root_can_reach_home_subdirs,
            active_user_folder_prefixes,
        }
    }

    /// Returns `true` if `name` ends with a macOS media-library bundle extension
    /// (`.musiclibrary`, `.photoslibrary`, `.tvlibrary`, etc., case-insensitive).
    pub fn is_media_bundle_name(name: &str) -> bool {
        let Some(ext) = Path::new(name).extension().and_then(|e| e.to_str()) else {
            return false;
        };
        MACOS_TCC_MEDIA_BUNDLE_EXTENSIONS
            .iter()
            .any(|blocked| ext.eq_ignore_ascii_case(blocked))
    }

    /// Returns `true` if any component in `path` is a macOS media-library bundle package.
    pub fn has_media_bundle_component(path: &Path) -> bool {
        path.components().any(|comp| match comp {
            Component::Normal(seg) => seg
                .to_str()
                .is_some_and(Self::is_media_bundle_name),
            _ => false,
        })
    }

    /// Returns `true` if `path` is inside `$HOME/{Music,Pictures,Movies,Library}` or touches any
    /// macOS media-library bundle (`*.musiclibrary`, `*.photoslibrary`, `*.tvlibrary`, etc.).
    pub fn is_tcc_protected_path(&self, path: &Path) -> bool {
        if Self::has_media_bundle_component(path) {
            return true;
        }
        self.tcc_protected_prefixes
            .iter()
            .any(|prefix| path_starts_with_tcc(path, prefix, true))
    }

    /// Returns `true` if `path` is unsafe to recursively watch, tree-list, or search:
    /// - filesystem root (`/` or `C:\`)
    /// - `$HOME` root itself
    /// - `$HOME`'s parent directory (`/Users`, `/home`)
    /// - any macOS TCC-protected media/library path (`~/Music`, `~/Pictures`, `~/Movies`, `~/Library`, `*.musiclibrary`, `*.photoslibrary`, `*.tvlibrary`)
    pub fn is_unsafe_scan_root(&self, path: &Path) -> bool {
        if is_filesystem_root(path) {
            return true;
        }
        if self.home_roots.iter().any(|h| path_eq_tcc(path, h)) {
            return true;
        }
        if self.home_parents.iter().any(|p| path_eq_tcc(path, p)) {
            return true;
        }
        self.is_tcc_protected_path(path)
    }

    /// Zero-syscall sensitive-path check reusing this filter's precomputed credential & TCC prefixes.
    pub fn check_sensitive_path(&self, path: &Path) -> Result<(), String> {
        let needs_lexical_norm = path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir));
        let effective: Cow<'_, Path> = if needs_lexical_norm {
            Cow::Owned(normalize_lexical(path))
        } else {
            Cow::Borrowed(path)
        };

        // 1. Check explicit home-relative sensitive directories (both raw and canonical home).
        for prefix in &self.sensitive_prefixes {
            if effective.starts_with(prefix) {
                return Err(format!(
                    "access denied: sensitive credential path is blocked ({})",
                    path.display()
                ));
            }
        }

        // 1b. Block macOS TCC-protected media/library paths (`~/Music`, `~/Pictures`, `~/Movies`,
        //     `~/Library`, `*.musiclibrary`, `*.photoslibrary`, `*.tvlibrary`, etc.).
        if self.is_tcc_protected_path(&effective) {
            return Err(format!(
                "access denied: macOS TCC protected media/library path is blocked ({})",
                path.display()
            ));
        }

        // 2. Check path components case-insensitively (zero allocation for valid UTF-8 segments)
        //    so `.ssh`, `.aws`, `.gnupg`, `.kube`, and `.keel/mesh-vault` are blocked even when
        //    symlinked, copied, or under custom roots.
        let mut prev_was_keel = false;
        for comp in effective.components() {
            if let Component::Normal(seg) = comp {
                let s = seg.to_string_lossy();
                if SENSITIVE_DIR_NAMES
                    .iter()
                    .any(|blocked| s.eq_ignore_ascii_case(blocked))
                {
                    return Err(format!(
                        "access denied: sensitive credential directory '{s}' is blocked"
                    ));
                }
                if prev_was_keel && s.eq_ignore_ascii_case("mesh-vault") {
                    return Err(
                        "access denied: Keel mesh-vault directory is blocked".to_string(),
                    );
                }
                prev_was_keel = s.eq_ignore_ascii_case(".keel");
            } else {
                prev_was_keel = false;
            }
        }

        // 3. Check final filename for `.env` secrets and private key files/extensions.
        if let Some(file_name) = effective.file_name().and_then(|n| n.to_str()) {
            if is_sensitive_filename(file_name) {
                return Err(format!(
                    "access denied: sensitive file '{}' is blocked",
                    file_name
                ));
            }
        }

        Ok(())
    }

    /// Returns `true` if `entry_path` (with basename `entry_name`) must be skipped during
    /// recursive traversal under `scan_root`.
    ///
    /// Always skips media bundles and `$HOME/{Music,Pictures,Movies,Library}`. Also skips
    /// `$HOME/{Desktop,Documents,Downloads,Applications,Public}` when traversing from outside
    /// those folders, while permitting explicit workspaces inside e.g. `~/Documents/my-repo`.
    pub fn should_skip_traversal_dir(
        &self,
        scan_root: &Path,
        entry_path: &Path,
        entry_name: &str,
    ) -> bool {
        if Self::is_media_bundle_name(entry_name) {
            return true;
        }
        if !is_tcc_subdir_candidate_name(entry_name) {
            return false;
        }
        if self
            .tcc_protected_prefixes
            .iter()
            .any(|prefix| path_starts_with_tcc(entry_path, prefix, true))
        {
            return true;
        }
        self.tcc_user_folder_prefixes.iter().any(|uf| {
            path_starts_with_tcc(entry_path, uf, true) && !path_starts_with_tcc(scan_root, uf, true)
        })
    }

    fn is_target_tcc_or_oob(&self, scan_root: &Path, candidate: &Path) -> bool {
        if self.is_unsafe_scan_root(candidate) {
            return true;
        }
        self.tcc_user_folder_prefixes.iter().any(|uf| {
            path_starts_with_tcc(candidate, uf, true) && !path_starts_with_tcc(scan_root, uf, true)
        })
    }

    /// Intermediate path-prefix check used while walking components of a symlink target that
    /// points outside `scan_root` (e.g. `/Users/alice/code/sibling_repo/lib.rs`). Unlike
    /// `is_target_tcc_or_oob`, intermediate ancestors like `/Users` or `/Users/alice` are NOT
    /// rejected unless they are the final resolved target — only TCC media/library paths and
    /// out-of-scope user folders (`~/Desktop`, `~/Documents`, `~/Downloads`) are blocked here.
    fn is_intermediate_prefix_tcc_or_oob(&self, scan_root: &Path, prefix: &Path) -> bool {
        if self.is_tcc_protected_path(prefix) {
            return true;
        }
        self.tcc_user_folder_prefixes.iter().any(|uf| {
            path_starts_with_tcc(prefix, uf, true) && !path_starts_with_tcc(scan_root, uf, true)
        })
    }

    /// Inspects a symlink (including multi-hop and intermediate-component symlinks) via bounded
    /// component-by-component `read_link` resolution (never calling `stat()` / `metadata()`) with
    /// lexical `..` normalization, cycle detection, and fail-closed `PermissionDenied` handling.
    ///
    /// Returns `true` if any resolved prefix or target hits `$HOME` root, `/`, macOS TCC
    /// media/library paths, media bundles, or out-of-scope user folders (`~/Desktop`,
    /// `~/Documents`, `~/Downloads`), or if resolution hits a cycle / permission error / hop limit.
    pub fn is_symlink_target_tcc_protected(&self, scan_root: &Path, link_path: &Path) -> bool {
        const MAX_SYMLINK_HOPS: usize = 16;

        let norm_scan_root = normalize_lexical(scan_root);
        let start = normalize_lexical(link_path);
        let initial_target = match std::fs::read_link(&start) {
            Ok(t) => t,
            // Caller already verified `link_path` is a symlink; fail closed if unreadable.
            Err(_) => return true,
        };

        let mut current = if initial_target.is_absolute() {
            normalize_lexical(&initial_target)
        } else if let Some(parent) = start.parent() {
            normalize_lexical(&parent.join(&initial_target))
        } else {
            normalize_lexical(&initial_target)
        };

        let mut visited: HashSet<PathBuf> = HashSet::new();
        visited.insert(start);
        if self.is_target_tcc_or_oob(&norm_scan_root, &current) || !visited.insert(current.clone()) {
            return true;
        }

        let mut hops_used = 1usize;

        'resolve: loop {
            if self.is_target_tcc_or_oob(&norm_scan_root, &current) {
                return true;
            }

            // Walk components below `norm_scan_root` when confined inside it (its ancestor chain is
            // already canonical/validated), or from the path root when pointing outside.
            let (mut prefix, tail_components): (PathBuf, Vec<Component<'_>>) =
                if let Ok(rel) = current.strip_prefix(&norm_scan_root) {
                    (norm_scan_root.clone(), rel.components().collect())
                } else {
                    (PathBuf::new(), current.components().collect())
                };

            for (idx, comp) in tail_components.iter().enumerate() {
                prefix.push(comp.as_os_str());
                if !matches!(comp, Component::Normal(_)) {
                    continue;
                }

                // Check TCC / out-of-scope rules BEFORE touching this component with `read_link`.
                // Full `is_unsafe_scan_root` (including `/Users`, `$HOME`) applies to the final
                // resolved target; intermediate prefixes only block TCC media/library or
                // out-of-scope user folders so legitimate cross-repo symlinks under `/Users/.../code`
                // are not falsely hidden.
                let is_final_comp = idx + 1 == tail_components.len();
                let blocked = if is_final_comp {
                    self.is_target_tcc_or_oob(&norm_scan_root, &prefix)
                } else {
                    self.is_intermediate_prefix_tcc_or_oob(&norm_scan_root, &prefix)
                };
                if blocked {
                    return true;
                }

                match std::fs::read_link(&prefix) {
                    Ok(link_dst) => {
                        hops_used += 1;
                        if hops_used > MAX_SYMLINK_HOPS {
                            return true;
                        }
                        let mut expanded = if link_dst.is_absolute() {
                            link_dst
                        } else if let Some(parent) = prefix.parent() {
                            parent.join(&link_dst)
                        } else {
                            link_dst
                        };
                        for rem in &tail_components[idx + 1..] {
                            expanded.push(rem.as_os_str());
                        }
                        let next = normalize_lexical(&expanded);
                        if self.is_target_tcc_or_oob(&norm_scan_root, &next)
                            || !visited.insert(next.clone())
                        {
                            return true;
                        }
                        current = next;
                        continue 'resolve;
                    }
                    Err(err) if err.kind() == ErrorKind::PermissionDenied => {
                        // Fail closed so callers never proceed to `stat()` a permission-denied path.
                        return true;
                    }
                    Err(_) => {
                        // Not a symlink (EINVAL/ENOTDIR/ENOENT): advance to next component.
                    }
                }
            }

            return false;
        }
    }
}

/// Returns `true` if `name` is a macOS media-library bundle (`*.musiclibrary`, `*.photoslibrary`, etc.).
pub fn is_macos_tcc_media_bundle_name(name: &str) -> bool {
    TccPathFilter::is_media_bundle_name(name)
}

/// Returns `true` if `path` touches `$HOME/{Music,Pictures,Movies,Library}` or any macOS media bundle.
pub fn is_tcc_protected_path(path: &Path) -> bool {
    let expanded = expand_tilde(&path.to_string_lossy());
    let normalized = normalize_lexical(&expanded);
    TccPathFilter::from_system().is_tcc_protected_path(&normalized)
}

/// Returns `true` if `path` (after tilde expansion, lexical `..` normalization, or canonicalization)
/// is `/` root, `$HOME` root, `/Users`, or a macOS TCC-protected media/library path that must NEVER
/// be recursively watched or scanned.
pub fn is_unsafe_workspace_scan_root(path: &Path) -> bool {
    let filter = TccPathFilter::from_system();
    let expanded = expand_tilde(&path.to_string_lossy());
    let normalized = normalize_lexical(&expanded);
    if filter.is_unsafe_scan_root(&normalized) {
        return true;
    }
    if let Ok(canon) = std::fs::canonicalize(&expanded) {
        if filter.is_unsafe_scan_root(&canon) {
            return true;
        }
    }
    false
}

fn is_sensitive_filename(name: &str) -> bool {
    if name.eq_ignore_ascii_case(".env") {
        return true;
    }
    if name
        .as_bytes()
        .get(..5)
        .is_some_and(|b| b.eq_ignore_ascii_case(b".env."))
        && !ALLOWED_ENV_TEMPLATES
            .iter()
            .any(|allowed| name.eq_ignore_ascii_case(allowed))
    {
        return true;
    }
    if SENSITIVE_KEY_FILENAMES
        .iter()
        .any(|key| name.eq_ignore_ascii_case(key))
    {
        return true;
    }
    if let Some(ext) = Path::new(name).extension().and_then(|e| e.to_str()) {
        if SENSITIVE_KEY_EXTENSIONS
            .iter()
            .any(|s| ext.eq_ignore_ascii_case(s))
        {
            return true;
        }
    }
    false
}

/// Rejects sensitive host credential directories, macOS TCC media/library directories
/// (`~/Music`, `~/Pictures`, `~/Movies`, `~/Library`, `*.musiclibrary`, `*.photoslibrary`,
/// `*.tvlibrary`), `.env` secret files (except `.env.example`, `.env.sample`, `.env.template`),
/// and private key files/extensions regardless of workspace root.
pub fn check_sensitive_path(path: &Path) -> Result<(), String> {
    let filter = TccPathFilter::from_system();
    filter.check_sensitive_path(path)
}

/// Deterministic variant of [`check_sensitive_path`] accepting an explicit `home_dir`.
pub fn check_sensitive_path_with_home(path: &Path, home_dir: Option<&Path>) -> Result<(), String> {
    let filter = TccPathFilter::for_home(home_dir);
    filter.check_sensitive_path(path)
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

fn validate_candidate_with_filter(
    candidate: &Path,
    canonical_roots: &[PathBuf],
    allow_missing_leaf: bool,
    filter: &TccPathFilter,
) -> Result<PathBuf, String> {
    // Block sensitive path names even before following symlinks.
    filter.check_sensitive_path(candidate)?;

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
    filter.check_sensitive_path(&resolved)?;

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

fn expand_tilde_with_home(raw: &str, home_dir: Option<&Path>) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        if let Some(home) = home_dir {
            let suffix = trimmed
                .trim_start_matches('~')
                .trim_start_matches(['/', '\\']);
            return if suffix.is_empty() {
                home.to_path_buf()
            } else {
                home.join(suffix)
            };
        }
    }
    PathBuf::from(trimmed)
}

fn canonicalize_allowed_roots_with_home(
    allowed_roots: &[PathBuf],
    home_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut roots = Vec::new();
    for raw_root in allowed_roots {
        let raw_str = raw_root.to_string_lossy();
        let trimmed = raw_str.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            continue;
        }
        let expanded = expand_tilde_with_home(trimmed, home_dir);
        if let Ok(canon) = std::fs::canonicalize(&expanded) {
            if canon.is_dir() && seen.insert(canon.clone()) {
                roots.push(canon);
            }
        }
    }
    roots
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
    let home = resolve_home_dir();
    validate_workspace_path_with_home(allowed_roots, raw_path, allow_missing_leaf, home.as_deref())
}

/// Deterministic variant of [`validate_workspace_path`] accepting an explicit `home_dir`.
pub fn validate_workspace_path_with_home(
    allowed_roots: &[PathBuf],
    raw_path: &str,
    allow_missing_leaf: bool,
    home_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let filter = TccPathFilter::for_home(home_dir);
    validate_workspace_path_with_filter(allowed_roots, raw_path, allow_missing_leaf, home_dir, &filter)
}

fn validate_workspace_path_with_filter(
    allowed_roots: &[PathBuf],
    raw_path: &str,
    allow_missing_leaf: bool,
    home_dir: Option<&Path>,
    filter: &TccPathFilter,
) -> Result<PathBuf, String> {
    if raw_path.contains('\0') {
        return Err("access denied: path contains NUL byte".to_string());
    }
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("access denied: path must not be empty".to_string());
    }

    let expanded = expand_tilde_with_home(trimmed, home_dir);
    // Always enforce sensitive-path blocklist up front regardless of roots or existence.
    filter.check_sensitive_path(&expanded)?;

    let canonical_roots = canonicalize_allowed_roots_with_home(allowed_roots, home_dir);
    if canonical_roots.is_empty() {
        return Err(
            "access denied: no registered workspace roots available to authorize file access"
                .to_string(),
        );
    }

    if expanded.is_absolute() {
        return validate_candidate_with_filter(
            &expanded,
            &canonical_roots,
            allow_missing_leaf,
            filter,
        );
    }

    // Relative path: if reading an existing file across multiple roots, check each root for a match.
    if !allow_missing_leaf && canonical_roots.len() > 1 {
        for root in &canonical_roots {
            let candidate = root.join(&expanded);
            if std::fs::symlink_metadata(&candidate).is_ok() {
                return validate_candidate_with_filter(
                    &candidate,
                    &canonical_roots,
                    false,
                    filter,
                );
            }
        }
    }

    let candidate = canonical_roots[0].join(&expanded);
    validate_candidate_with_filter(&candidate, &canonical_roots, allow_missing_leaf, filter)
}

/// Validates a directory root intended for recursive watching, file-tree listing, or search.
///
/// Enforces all [`validate_workspace_path`] checks AND strictly refuses filesystem roots (`/`),
/// `$HOME` root, `/Users`, and macOS TCC-protected media/library directories (`~/Music`,
/// `~/Pictures`, `~/Movies`, `~/Library`, `*.musiclibrary`, `*.photoslibrary`, `*.tvlibrary`).
pub fn validate_workspace_scan_root(
    allowed_roots: &[PathBuf],
    raw_path: &str,
) -> Result<PathBuf, String> {
    let home = resolve_home_dir();
    validate_workspace_scan_root_with_home(allowed_roots, raw_path, home.as_deref())
}

/// Deterministic variant of [`validate_workspace_scan_root`] accepting an explicit `home_dir`.
pub fn validate_workspace_scan_root_with_home(
    allowed_roots: &[PathBuf],
    raw_path: &str,
    home_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("access denied: workspace scan root must not be empty".to_string());
    }
    let filter = TccPathFilter::for_home(home_dir);
    let expanded = normalize_lexical(&expand_tilde_with_home(trimmed, home_dir));
    if filter.is_unsafe_scan_root(&expanded) {
        return Err(format!(
            "access denied: refusing recursive scan/watch on home root or macOS TCC protected directory ({})",
            expanded.display()
        ));
    }

    let canonical =
        validate_workspace_path_with_filter(allowed_roots, raw_path, false, home_dir, &filter)?;
    if !canonical.is_dir() {
        return Err(format!(
            "workspace target is not a directory: {}",
            canonical.display()
        ));
    }
    if filter.is_unsafe_scan_root(&canonical) {
        return Err(format!(
            "access denied: refusing recursive scan/watch on home root or macOS TCC protected directory ({})",
            canonical.display()
        ));
    }
    Ok(canonical)
}

/// Collects all authorized workspace roots from persistent store state (registered repos,
/// thread worktrees, pasted attachment cache) plus any live ACP session `cwd` directories.
///
/// Automatically filters out unsafe broad roots (`$HOME`, `/`, `/Users`, and macOS TCC
/// media/library directories) so a free-space session or misconfigured path can never expose
/// the entire home directory to workspace watchers, file trees, or file previews.
pub fn collect_store_allowed_roots(
    store: &crate::store::Store,
    active_cwds: &[String],
) -> Vec<PathBuf> {
    collect_store_allowed_roots_filtered(store, active_cwds, false)
}

pub fn collect_store_allowed_roots_filtered(
    store: &crate::store::Store,
    active_cwds: &[String],
    exclude_firewalled: bool,
) -> Vec<PathBuf> {
    let sessions: Vec<(String, String)> = active_cwds
        .iter()
        .map(|cwd| (String::new(), cwd.clone()))
        .collect();
    collect_store_allowed_roots_for_sessions(store, &sessions, exclude_firewalled)
}

/// Variant of [`collect_store_allowed_roots`] that structurally excludes `firewall: true`
/// repositories, firewalled/tainted thread worktrees (including external worktrees outside
/// `repo.path`), live ACP sessions belonging to firewalled/tainted threads, and shared
/// attachment directories when serving remote callers.
pub fn collect_store_allowed_roots_for_sessions(
    store: &crate::store::Store,
    active_sessions: &[(String, String)],
    exclude_firewalled: bool,
) -> Vec<PathBuf> {
    collect_store_allowed_roots_for_sessions_ex(store, active_sessions, exclude_firewalled, true)
}

/// Extended variant allowing callers to disable `<data_dir>/attachments` admission entirely
/// for remote execution/write/watch contexts (keeping `<data_dir>` strictly non-writable and
/// non-executable remotely even when zero firewalled repositories exist).
pub fn collect_store_allowed_roots_for_sessions_ex(
    store: &crate::store::Store,
    active_sessions: &[(String, String)],
    exclude_firewalled: bool,
    allow_attachments_dir: bool,
) -> Vec<PathBuf> {
    use crate::traits::StoreApi;

    let filter = TccPathFilter::from_system();
    let mut raw_seen: HashSet<PathBuf> = HashSet::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut roots: Vec<PathBuf> = Vec::new();

    let mut fw_repo_ids: HashSet<String> = HashSet::new();
    let mut fw_repo_names_lower: HashSet<String> = HashSet::new();
    let mut fw_roots: Vec<PathBuf> = Vec::new();
    let mut fw_thread_ids: HashSet<String> = HashSet::new();
    let mut fw_bot_refs: HashSet<String> = HashSet::new();

    let push_fw_root = |raw: &str, out: &mut Vec<PathBuf>| {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return;
        }
        let expanded = expand_tilde(trimmed);
        let normalized = normalize_lexical(&expanded);
        if !out.contains(&normalized) {
            out.push(normalized.clone());
        }
        if let Ok(canon) = std::fs::canonicalize(&expanded) {
            if !out.contains(&canon) {
                out.push(canon);
            }
        }
    };

    let repos = store.list_repos().unwrap_or_default();
    if exclude_firewalled {
        for repo in &repos {
            if repo.firewall {
                fw_repo_ids.insert(repo.id.clone());
                fw_repo_names_lower.insert(repo.name.to_ascii_lowercase());
                push_fw_root(&repo.path, &mut fw_roots);
            }
        }
    }

    // Collect firewalled/tainted thread IDs, firewalled bots, and external worktrees using a
    // fixed-point convergence loop (so row order and symlinked worktrees never slip through)
    // BEFORE admitting any public worktrees or live ACP session `cwd`s.
    let mut allowed_thread_worktrees: Vec<String> = Vec::new();
    let mut data_dir_roots: Vec<PathBuf> = Vec::new();
    if exclude_firewalled {
        push_fw_root(&store.data_dir().display().to_string(), &mut data_dir_roots);

        let path_hits_roots = |raw: &str, roots_list: &[PathBuf]| -> bool {
            if roots_list.is_empty() {
                return false;
            }
            let expanded = expand_tilde(raw.trim());
            let norm = normalize_lexical(&expanded);
            let mut candidates = vec![norm];
            if let Ok(canon) = std::fs::canonicalize(&expanded) {
                if !candidates.contains(&canon) {
                    candidates.push(canon);
                }
            }
            candidates.iter().any(|cand| {
                roots_list
                    .iter()
                    .any(|root| cand == root || cand.starts_with(root) || root.starts_with(cand))
            })
        };

        let bots = store.list_shared_bot_firewall_rows().unwrap_or_default();
        let thread_rows = store.list_thread_firewall_rows().unwrap_or_default();

        // Fixed-point loop (converges in <= 3 iterations): propagates repo firewall -> threads ->
        // external worktrees -> shared bots (including UI `boundRepos` metadata) <-> bot home
        // `thread_id` -> bot-delegated threads.
        let mut processed_fw_threads: HashSet<String> = HashSet::new();
        loop {
            let prev_threads = fw_thread_ids.len();
            let prev_processed = processed_fw_threads.len();
            let prev_roots = fw_roots.len();
            let prev_bots = fw_bot_refs.len();

            for (bot_id, bot_handle, bot_thread_id, scope_summary, description, config_json) in &bots
            {
                let thread_fw = bot_thread_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_some_and(|tid| fw_thread_ids.contains(tid));
                let lower_scope = scope_summary.to_ascii_lowercase();
                let scope_fw = fw_repo_ids
                    .iter()
                    .any(|id| !id.is_empty() && scope_summary.contains(id.as_str()))
                    || lower_scope
                        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_' && c != '.')
                        .filter(|s| !s.is_empty())
                        .any(|tok| fw_repo_names_lower.contains(tok));
                let meta = crate::bot_scheduler::parse_bot_metadata_with_config(
                    description,
                    config_json.as_deref(),
                    None,
                );
                let bound_repo_fw = meta.bound_repos.iter().any(|r| {
                    let trimmed = r.trim();
                    !trimmed.is_empty()
                        && (fw_repo_ids.contains(trimmed)
                            || fw_repo_names_lower.contains(&trimmed.to_ascii_lowercase())
                            || path_hits_roots(trimmed, &fw_roots))
                });
                if thread_fw || scope_fw || bound_repo_fw {
                    let norm_id = bot_id.trim().trim_start_matches('@').to_ascii_lowercase();
                    let norm_handle = bot_handle.trim().trim_start_matches('@').to_ascii_lowercase();
                    if !norm_id.is_empty() {
                        fw_bot_refs.insert(norm_id);
                    }
                    if !norm_handle.is_empty() {
                        fw_bot_refs.insert(norm_handle);
                    }
                    if let Some(tid) = bot_thread_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        fw_thread_ids.insert(tid.to_string());
                    }
                }
            }

            for (id, _slug, repo, wt_opt, delegated_handle, tainted) in &thread_rows {
                if processed_fw_threads.contains(id) {
                    continue;
                }
                let repo_fw = fw_repo_ids.contains(repo.trim())
                    || fw_repo_names_lower.contains(&repo.trim().to_ascii_lowercase());
                let wt_matches_fw = wt_opt
                    .as_deref()
                    .is_some_and(|wt| path_hits_roots(wt, &fw_roots));
                let bot_fw = delegated_handle.as_deref().is_some_and(|h| {
                    let norm = h.trim().trim_start_matches('@').to_ascii_lowercase();
                    !norm.is_empty() && fw_bot_refs.contains(&norm)
                });
                if fw_thread_ids.contains(id) || *tainted || repo_fw || wt_matches_fw || bot_fw {
                    fw_thread_ids.insert(id.clone());
                    processed_fw_threads.insert(id.clone());
                    if let Some(wt) = wt_opt.as_deref() {
                        push_fw_root(wt, &mut fw_roots);
                    }
                }
            }

            if fw_thread_ids.len() == prev_threads
                && processed_fw_threads.len() == prev_processed
                && fw_roots.len() == prev_roots
                && fw_bot_refs.len() == prev_bots
            {
                break;
            }
        }

        for (id, _slug, _repo, wt_opt, _delegated_handle, _tainted) in thread_rows {
            if !fw_thread_ids.contains(&id) {
                if let Some(wt) = wt_opt {
                    allowed_thread_worktrees.push(wt);
                }
            }
        }
    }

    let is_firewalled_path = |candidate: &Path| -> bool {
        if !exclude_firewalled || fw_roots.is_empty() {
            return false;
        }
        fw_roots
            .iter()
            .any(|root| candidate == root || candidate.starts_with(root) || root.starts_with(candidate))
    };

    let is_data_dir_protected = |candidate: &Path, strict_descendant: bool| -> bool {
        if !exclude_firewalled || data_dir_roots.is_empty() {
            return false;
        }
        const INTERNAL_SUBDIRS: &[&str] = &[
            "bots",
            "agents",
            "extensions",
            "mesh-vault",
            "logs",
            "updater",
            "attachments",
        ];
        data_dir_roots.iter().any(|dd| {
            if candidate == dd || dd.starts_with(candidate) {
                return true;
            }
            if strict_descendant && candidate.starts_with(dd) {
                return true;
            }
            INTERNAL_SUBDIRS.iter().any(|sub| {
                let sub_path = dd.join(sub);
                candidate == sub_path || candidate.starts_with(&sub_path)
            })
        })
    };

    let mut push_root = |raw: &str, strict_data_dir_descendant: bool| {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !trimmed.contains('\0') {
            let expanded = expand_tilde(trimmed);
            let normalized = normalize_lexical(&expanded);
            if !raw_seen.insert(normalized.clone()) {
                return;
            }
            if filter.is_unsafe_scan_root(&normalized)
                || is_firewalled_path(&normalized)
                || is_data_dir_protected(&normalized, strict_data_dir_descendant)
            {
                return;
            }
            let effective = match std::fs::canonicalize(&expanded) {
                Ok(canon) => {
                    if filter.is_unsafe_scan_root(&canon)
                        || is_firewalled_path(&canon)
                        || is_data_dir_protected(&canon, strict_data_dir_descendant)
                    {
                        return;
                    }
                    canon
                }
                Err(_) => normalized,
            };
            if seen.insert(effective.clone()) {
                roots.push(effective);
            }
        }
    };

    for repo in &repos {
        if exclude_firewalled && repo.firewall {
            continue;
        }
        push_root(&repo.path, false);
    }

    if exclude_firewalled {
        for wt in &allowed_thread_worktrees {
            push_root(wt, true);
        }
    } else if let Ok(threads) = store.list_threads() {
        for thread in threads {
            if let Some(wt) = thread.worktree_path.as_deref() {
                push_root(wt, false);
            }
        }
    }

    for (tid, cwd) in active_sessions {
        if exclude_firewalled {
            let trimmed_tid = tid.trim();
            if !trimmed_tid.is_empty() {
                if fw_thread_ids.contains(trimmed_tid) {
                    continue;
                }
                match crate::control_plane::dispatcher::unwrap_synthetic_thread_ref(trimmed_tid) {
                    crate::control_plane::dispatcher::SyntheticThreadRef::Thread(base) => {
                        if !base.is_empty() && fw_thread_ids.contains(base) {
                            continue;
                        }
                    }
                    crate::control_plane::dispatcher::SyntheticThreadRef::BotBoard(bot_ref) => {
                        let norm = bot_ref.trim().trim_start_matches('@').to_ascii_lowercase();
                        if !norm.is_empty() && fw_bot_refs.contains(&norm) {
                            continue;
                        }
                    }
                }
            }
        }
        push_root(cwd, true);
    }

    // Allow previewing pasted image attachments locally (and remotely only for preview helpers
    // when no firewalled repo exists, keeping `<data_dir>/attachments` non-writable/non-executable remotely).
    if allow_attachments_dir
        && (!exclude_firewalled
            || (fw_repo_ids.is_empty() && fw_roots.is_empty() && fw_thread_ids.is_empty()))
    {
        let attachments_dir = store.data_dir().join("attachments");
        if attachments_dir.is_dir() {
            let eff = std::fs::canonicalize(&attachments_dir).unwrap_or(attachments_dir);
            if !filter.is_unsafe_scan_root(&eff) && seen.insert(eff.clone()) {
                roots.push(eff);
            }
        }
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

    #[test]
    fn blocks_home_root_and_macos_tcc_protected_directories_without_breaking_code_repos() {
        let base = tempfile::tempdir().unwrap();
        let fake_home = base.path().join("Users/alice");
        let music = fake_home.join("Music");
        let pictures = fake_home.join("Pictures");
        let movies = fake_home.join("Movies");
        let library = fake_home.join("Library");
        let docs_repo = fake_home.join("Documents/my-repo");
        let code_repo = fake_home.join("code/app");
        let repo_music_subdir = code_repo.join("src/Music");
        let repo_library_subdir = code_repo.join("Library");
        let embedded_photos_bundle = code_repo.join("Photos Library.photoslibrary");
        let embedded_music_bundle = code_repo.join("Apple.MusicLibrary");
        let embedded_tv_bundle = code_repo.join("Videos.tvlibrary");

        for d in [
            &music,
            &pictures,
            &movies,
            &library,
            &docs_repo,
            &repo_music_subdir,
            &repo_library_subdir,
            &embedded_photos_bundle,
            &embedded_music_bundle,
            &embedded_tv_bundle,
        ] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(repo_music_subdir.join("player.rs"), "pub fn play() {}\n").unwrap();
        fs::write(repo_library_subdir.join("mod.rs"), "pub fn lib() {}\n").unwrap();
        fs::write(docs_repo.join("README.md"), "# Repo\n").unwrap();

        let filter = TccPathFilter::for_home(Some(&fake_home));

        // 1. Filesystem root, `$HOME` root, `/Users` parent, and TCC media/library dirs are unsafe scan roots
        assert!(filter.is_unsafe_scan_root(Path::new("/")));
        assert!(filter.is_unsafe_scan_root(&fake_home));
        assert!(filter.is_unsafe_scan_root(fake_home.parent().unwrap()));
        assert!(filter.is_unsafe_scan_root(&music));
        assert!(filter.is_unsafe_scan_root(&pictures));
        assert!(filter.is_unsafe_scan_root(&movies));
        assert!(filter.is_unsafe_scan_root(&library));
        assert!(filter.is_unsafe_scan_root(&fake_home.join("music/sub")));
        assert!(filter.is_unsafe_scan_root(&embedded_photos_bundle));
        assert!(filter.is_unsafe_scan_root(&embedded_music_bundle));
        assert!(filter.is_unsafe_scan_root(&embedded_tv_bundle));

        // 2. Even if `$HOME` or TCC dirs are mistakenly included in `allowed_roots`,
        //    `validate_workspace_scan_root_with_home` strictly rejects them.
        let overly_broad_roots = vec![
            fake_home.clone(),
            music.clone(),
            pictures.clone(),
            movies.clone(),
            library.clone(),
            code_repo.clone(),
            docs_repo.clone(),
        ];
        for blocked in [
            "~",
            "~/",
            "/",
            &fake_home.display().to_string(),
            &music.display().to_string(),
            &pictures.display().to_string(),
            &movies.display().to_string(),
            &library.display().to_string(),
            &embedded_photos_bundle.display().to_string(),
            &embedded_music_bundle.display().to_string(),
            &embedded_tv_bundle.display().to_string(),
        ] {
            assert!(
                validate_workspace_scan_root_with_home(
                    &overly_broad_roots,
                    blocked,
                    Some(&fake_home),
                )
                .is_err(),
                "expected scan root '{blocked}' to be strictly rejected"
            );
        }

        // 3. Normal code repos (including `~/Documents/my-repo` and `<repo>/src/Music` / `<repo>/Library`) stay allowed!
        assert!(
            validate_workspace_scan_root_with_home(
                &overly_broad_roots,
                &code_repo.display().to_string(),
                Some(&fake_home),
            )
            .is_ok()
        );
        assert!(
            validate_workspace_scan_root_with_home(
                &overly_broad_roots,
                &docs_repo.display().to_string(),
                Some(&fake_home),
            )
            .is_ok()
        );
        assert!(
            validate_workspace_path_with_home(
                &[code_repo.clone()],
                "src/Music/player.rs",
                false,
                Some(&fake_home),
            )
            .is_ok()
        );
        assert!(
            validate_workspace_path_with_home(
                &[code_repo.clone()],
                "Library/mod.rs",
                false,
                Some(&fake_home),
            )
            .is_ok()
        );

        // 4. Traversal skipping: `~/Documents` is skipped when traversing from outside `~/Documents`,
        //    but NOT skipped when `scan_root` is explicitly `~/Documents/my-repo`.
        assert!(filter.should_skip_traversal_dir(
            &fake_home,
            &fake_home.join("Documents"),
            "Documents",
        ));
        assert!(filter.should_skip_traversal_dir(
            &fake_home,
            &fake_home.join("Desktop"),
            "Desktop",
        ));
        assert!(filter.should_skip_traversal_dir(
            &fake_home,
            &fake_home.join("Downloads"),
            "Downloads",
        ));
        assert!(!filter.should_skip_traversal_dir(
            &docs_repo,
            &docs_repo.join("src"),
            "src",
        ));
        assert!(filter.should_skip_traversal_dir(
            &code_repo,
            &embedded_photos_bundle,
            "Photos Library.photoslibrary",
        ));

        // 5. Relative `..`, multi-hop, and home-targeting symlinks are detected via `read_link`
        //    without following them via `stat()`.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let desktop = fake_home.join("Desktop");
            fs::create_dir_all(&desktop).unwrap();

            let rel_music_link = code_repo.join("rel_music");
            symlink("../../Music", &rel_music_link).unwrap();
            assert!(
                filter.is_symlink_target_tcc_protected(&code_repo, &rel_music_link),
                "relative ../../Music symlink must be detected"
            );

            let rel_home_link = code_repo.join("rel_home");
            symlink("../..", &rel_home_link).unwrap();
            assert!(
                filter.is_symlink_target_tcc_protected(&code_repo, &rel_home_link),
                "relative ../.. symlink to $HOME must be detected"
            );

            let hop2 = code_repo.join("hop2");
            let hop1 = code_repo.join("hop1");
            symlink(&pictures, &hop2).unwrap();
            symlink(&hop2, &hop1).unwrap();
            assert!(
                filter.is_symlink_target_tcc_protected(&code_repo, &hop1),
                "multi-hop symlink to ~/Pictures must be detected"
            );

            // Intermediate-component symlink: `q -> hop2/sub` where `hop2 -> ~/Pictures`
            fs::create_dir_all(pictures.join("sub")).unwrap();
            let intermediate_link = code_repo.join("q_via_hop2");
            symlink("hop2/sub", &intermediate_link).unwrap();
            assert!(
                filter.is_symlink_target_tcc_protected(&code_repo, &intermediate_link),
                "intermediate-component symlink into ~/Pictures/sub must be detected without stat"
            );

            // `check_sensitive_path` lexically normalizes `..` before hitting disk
            assert!(
                filter
                    .check_sensitive_path(&code_repo.join("../../Music/track.mp3"))
                    .is_err(),
                "check_sensitive_path must block unnormalized .. path into ~/Music"
            );

            let desktop_link = code_repo.join("link_desktop");
            symlink(&desktop, &desktop_link).unwrap();
            assert!(
                filter.is_symlink_target_tcc_protected(&code_repo, &desktop_link),
                "symlink escaping into ~/Desktop from outside ~/Desktop must be detected"
            );

            // Legitimate symlink pointing to a sibling code repo outside `code_repo` (under $HOME/code)
            // must NOT be falsely rejected when walking intermediate `/Users` / `$HOME` prefixes.
            let sibling_repo = fake_home.join("code/sibling_repo");
            fs::create_dir_all(&sibling_repo).unwrap();
            let sibling_lib = sibling_repo.join("lib.rs");
            fs::write(&sibling_lib, "pub fn shared() {}\n").unwrap();
            let cross_repo_link = code_repo.join("shared_lib.rs");
            symlink(&sibling_lib, &cross_repo_link).unwrap();
            assert!(
                !filter.is_symlink_target_tcc_protected(&code_repo, &cross_repo_link),
                "legitimate symlink to sibling code repo must not be falsely flagged as TCC-protected"
            );

            let safe_target = code_repo.join("src/Music/player.rs");
            let safe_link = code_repo.join("safe_link.rs");
            symlink(&safe_target, &safe_link).unwrap();
            assert!(
                !filter.is_symlink_target_tcc_protected(&code_repo, &safe_link),
                "repo-internal symlink to src/Music/player.rs must stay allowed"
            );
        }

        // 6. Tilde paths (`~`, `~/`, `~/Music`) are recognized by `is_unsafe_workspace_scan_root`
        assert!(is_unsafe_workspace_scan_root(Path::new("~")));
        assert!(is_unsafe_workspace_scan_root(Path::new("~/")));
        assert!(is_unsafe_workspace_scan_root(Path::new("~/Music")));
        assert!(is_unsafe_workspace_scan_root(Path::new("~/Pictures")));
        assert!(is_unsafe_workspace_scan_root(Path::new("/")));

        // 7. Real host `$HOME` passed via `active_cwds` is stripped by `collect_store_allowed_roots`,
        //    and `Store::add_repo` rejects `$HOME`, `/`, and macOS TCC media dirs.
        let store_tmp = tempfile::tempdir().unwrap();
        let store = crate::store::Store::open_in_dir(store_tmp.path().join(".keel")).unwrap();
        assert!(store.add_repo("root".into(), "/".into()).is_err());
        let mut active_cwds = vec![code_repo.display().to_string(), "/".to_string()];
        if let Some(real_home) = resolve_home_dir() {
            assert!(
                store
                    .add_repo("home".into(), real_home.display().to_string())
                    .is_err(),
                "Store::add_repo must reject $HOME root"
            );
            assert!(
                store
                    .add_repo("music".into(), real_home.join("Music").display().to_string())
                    .is_err(),
                "Store::add_repo must reject ~/Music"
            );
            active_cwds.push(real_home.display().to_string());
            active_cwds.push(real_home.join("Music").display().to_string());
            active_cwds.push(real_home.join("Pictures").display().to_string());
            let allowed = collect_store_allowed_roots(&store, &active_cwds);
            assert!(
                !allowed.iter().any(|r| path_eq_tcc(r, &real_home)),
                "collect_store_allowed_roots must never include $HOME: {allowed:?}"
            );
            assert!(
                !allowed.iter().any(|r| is_filesystem_root(r)),
                "collect_store_allowed_roots must never include `/`: {allowed:?}"
            );
            let canon_code_repo = fs::canonicalize(&code_repo).unwrap();
            assert!(allowed.iter().any(|r| r == &canon_code_repo));
        }
    }
}
