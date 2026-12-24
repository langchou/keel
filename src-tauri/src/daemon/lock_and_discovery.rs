//! Exclusive `keeld.lock`, `0600` bearer token, Unix Domain Socket / Windows Named Pipe,
//! and atomic `0600 keeld.json` discovery management under `<data_dir>/run/` (`0700`).

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const RUN_DIR_NAME: &str = "run";
pub const LOCK_FILE_NAME: &str = "keeld.lock";
pub const TOKEN_FILE_NAME: &str = "keeld.token";
pub const DISCOVERY_FILE_NAME: &str = "keeld.json";
pub const SOCKET_FILE_NAME: &str = "keeld.sock";

/// Discovery metadata atomically written to `<data_dir>/run/keeld.json` (`0600`).
/// Never embeds `auth_token` (stored exclusively in `0600 keeld.token`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeeldDiscovery {
    pub pid: u32,
    pub version: String,
    pub protocol_version: u32,
    pub http_addr: String,
    pub http_base_url: String,
    pub ws_url: String,
    pub mcp_url: String,
    pub socket_path: String,
    pub data_dir: String,
    pub started_at: String,
}

/// Typed error returned when another `keeld` already holds `<data_dir>/run/keeld.lock`.
#[derive(Debug, thiserror::Error)]
#[error("another keeld instance already holds the exclusive lock at {lock_path}")]
pub struct DaemonAlreadyRunningError {
    pub lock_path: PathBuf,
}

/// Resolved runtime paths under `<data_dir>/run/`.
#[derive(Debug, Clone)]
pub struct DaemonRunPaths {
    pub data_dir: PathBuf,
    pub run_dir: PathBuf,
    pub lock_path: PathBuf,
    pub token_path: PathBuf,
    pub discovery_path: PathBuf,
    pub socket_path: PathBuf,
    pub socket_fallback_dir: Option<PathBuf>,
}

impl DaemonRunPaths {
    pub fn for_data_dir(data_dir: &Path) -> Self {
        let run_dir = data_dir.join(RUN_DIR_NAME);
        let lock_path = run_dir.join(LOCK_FILE_NAME);
        let token_path = run_dir.join(TOKEN_FILE_NAME);
        let discovery_path = run_dir.join(DISCOVERY_FILE_NAME);
        let (socket_path, socket_fallback_dir) = resolve_socket_path(data_dir, &run_dir);
        Self {
            data_dir: data_dir.to_path_buf(),
            run_dir,
            lock_path,
            token_path,
            discovery_path,
            socket_path,
            socket_fallback_dir,
        }
    }
}

fn resolve_socket_path(data_dir: &Path, run_dir: &Path) -> (PathBuf, Option<PathBuf>) {
    #[cfg(unix)]
    {
        let preferred = run_dir.join(SOCKET_FILE_NAME);
        // macOS `sockaddr_un.sun_path` max length is 104 bytes (Linux 108). Use a short
        // per-UID + per-data-dir 0700 directory only if the preferred path exceeds 98 bytes.
        if preferred.as_os_str().len() <= 98 {
            return (preferred, None);
        }
        let mut hasher = Sha256::new();
        hasher.update(data_dir.to_string_lossy().as_bytes());
        let hash = hex::encode(hasher.finalize());
        let uid = unsafe { libc::geteuid() };
        let leaf_dir = format!("keeld-sock-{uid}-{}", &hash[..12]);

        let mut base_candidates: Vec<PathBuf> = Vec::new();
        if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
            let p = PathBuf::from(runtime_dir);
            if p.is_dir() {
                base_candidates.push(p);
            }
        }
        base_candidates.push(std::env::temp_dir());
        base_candidates.push(PathBuf::from("/tmp"));

        for base in base_candidates {
            let fallback_dir = base.join(&leaf_dir);
            let fallback_sock = fallback_dir.join(SOCKET_FILE_NAME);
            if fallback_sock.as_os_str().len() <= 98 {
                return (fallback_sock, Some(fallback_dir));
            }
        }
        let fallback_dir = PathBuf::from("/tmp").join(leaf_dir);
        let fallback_sock = fallback_dir.join(SOCKET_FILE_NAME);
        (fallback_sock, Some(fallback_dir))
    }
    #[cfg(windows)]
    {
        let _ = run_dir;
        let mut hasher = Sha256::new();
        hasher.update(data_dir.to_string_lossy().as_bytes());
        let hash = hex::encode(hasher.finalize());
        let pipe = PathBuf::from(format!(r"\\.\pipe\keeld-{}", &hash[..16]));
        (pipe, None)
    }
}

/// Ensure directory exists, is NOT a symlink, is owned by the current user, and enforces `0700`
/// permissions on Unix (defending against pre-created symlink / world-writable tmp hijacks).
pub fn ensure_private_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        if let Ok(existing) = fs::symlink_metadata(dir) {
            if existing.file_type().is_symlink() {
                bail!(
                    "refusing to use symlinked private directory {}",
                    dir.display()
                );
            }
            if !existing.is_dir() {
                bail!("private directory path {} is not a directory", dir.display());
            }
        } else {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .with_context(|| format!("create private dir {}", dir.display()))?;
        }
        let meta = fs::symlink_metadata(dir)
            .with_context(|| format!("lstat private dir {}", dir.display()))?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            bail!(
                "private directory {} is invalid or symlinked",
                dir.display()
            );
        }
        let expected_uid = unsafe { libc::geteuid() };
        if meta.uid() != expected_uid {
            bail!(
                "private directory {} owned by uid {} (expected {})",
                dir.display(),
                meta.uid(),
                expected_uid
            );
        }
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("chmod 0700 {}", dir.display()))?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir).with_context(|| format!("create private dir {}", dir.display()))?;
    }
    Ok(())
}

/// Enforce `0600` file permissions on Unix.
pub fn set_private_file_permissions(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .with_context(|| format!("chmod 0600 {}", path.display()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// Write `bytes` atomically to `dest` via a sibling `0600` temp file + `rename` so readers never
/// observe partial files or a transient world-readable window.
pub fn write_private_file_atomic(dest: &Path, bytes: &[u8]) -> Result<()> {
    let parent = dest
        .parent()
        .ok_or_else(|| anyhow!("target path {} has no parent directory", dest.display()))?;
    ensure_private_dir(parent)?;

    let file_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("keeld-tmp");
    let tmp_path = parent.join(format!(
        ".{file_name}.tmp-{}-{}",
        std::process::id(),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    ));

    let write_res = (|| -> Result<()> {
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp_path)
            .with_context(|| format!("create temp file {}", tmp_path.display()))?;
        file.write_all(bytes)
            .with_context(|| format!("write temp file {}", tmp_path.display()))?;
        file.sync_all()
            .with_context(|| format!("sync temp file {}", tmp_path.display()))?;
        drop(file);
        set_private_file_permissions(&tmp_path)?;
        fs::rename(&tmp_path, dest).with_context(|| {
            format!(
                "atomic rename {} -> {}",
                tmp_path.display(),
                dest.display()
            )
        })?;
        set_private_file_permissions(dest)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

/// Generate a cryptographically strong random bearer token (366 bits of OS CSPRNG entropy).
pub fn generate_daemon_auth_token() -> String {
    format!(
        "kdt_{}{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Exclusive OS file lock guard for `<data_dir>/run/keeld.lock`.
/// Dropping this guard releases the lock; cleanup removes `keeld.json` and `keeld.sock`
/// only when they still belong to this daemon PID.
pub struct DaemonLockGuard {
    paths: DaemonRunPaths,
    owner_pid: u32,
    _file: File,
}

impl DaemonLockGuard {
    pub fn acquire(paths: DaemonRunPaths) -> Result<Self> {
        ensure_private_dir(&paths.run_dir)?;
        if let Some(ref fallback) = paths.socket_fallback_dir {
            ensure_private_dir(fallback)?;
        }

        let mut opts = OpenOptions::new();
        opts.create(true).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Exclusive open prevents a second keeld from opening the same lock file on Windows.
            opts.share_mode(0);
        }

        let mut file = match opts.open(&paths.lock_path) {
            Ok(f) => f,
            #[cfg(windows)]
            Err(err) if err.raw_os_error() == Some(32) => {
                return Err(DaemonAlreadyRunningError {
                    lock_path: paths.lock_path.clone(),
                }
                .into());
            }
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("open lock file {}", paths.lock_path.display()));
            }
        };

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let fd = file.as_raw_fd();
            let rc = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
            if rc != 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EWOULDBLOCK)
                    || err.raw_os_error() == Some(libc::EAGAIN)
                {
                    return Err(DaemonAlreadyRunningError {
                        lock_path: paths.lock_path.clone(),
                    }
                    .into());
                }
                return Err(err).with_context(|| {
                    format!("flock(LOCK_EX|LOCK_NB) {}", paths.lock_path.display())
                });
            }
            // Enforce 0600 directly on the locked FD (`fchmod`) to avoid path-based TOCTOU.
            if unsafe { libc::fchmod(fd, 0o600) } != 0 {
                let err = std::io::Error::last_os_error();
                return Err(err).with_context(|| {
                    format!("fchmod 0600 {}", paths.lock_path.display())
                });
            }
        }

        let owner_pid = std::process::id();
        let _ = file.set_len(0);
        let _ = writeln!(file, "{owner_pid}");
        let _ = file.flush();

        Ok(Self {
            paths,
            owner_pid,
            _file: file,
        })
    }

    pub fn paths(&self) -> &DaemonRunPaths {
        &self.paths
    }

    /// Write a fresh `0600` bearer token atomically to `<data_dir>/run/keeld.token`.
    pub fn write_token(&self, token: &str) -> Result<()> {
        write_private_file_atomic(&self.paths.token_path, token.as_bytes())
    }

    /// Write discovery metadata atomically to `<data_dir>/run/keeld.json` (`0600`).
    pub fn write_discovery(&self, discovery: &KeeldDiscovery) -> Result<()> {
        let json_bytes = serde_json::to_vec_pretty(discovery)?;
        write_private_file_atomic(&self.paths.discovery_path, &json_bytes)
    }

    /// Remove `keeld.json` and `keeld.sock` only if the on-disk discovery still belongs to `owner_pid`.
    pub fn cleanup_runtime_files(&self) {
        let owned_by_self = read_discovery(&self.paths.data_dir)
            .ok()
            .flatten()
            .is_none_or(|d| d.pid == self.owner_pid);
        if owned_by_self {
            let _ = fs::remove_file(&self.paths.discovery_path);
            #[cfg(unix)]
            {
                let _ = fs::remove_file(&self.paths.socket_path);
                if let Some(ref fallback) = self.paths.socket_fallback_dir {
                    let _ = fs::remove_dir(fallback);
                }
            }
        }
    }
}

impl Drop for DaemonLockGuard {
    fn drop(&mut self) {
        self.cleanup_runtime_files();
        // `_file` drops immediately after, releasing OS `flock` / handle lock.
    }
}

/// Read `<data_dir>/run/keeld.json` if present.
pub fn read_discovery(data_dir: &Path) -> Result<Option<KeeldDiscovery>> {
    let path = data_dir.join(RUN_DIR_NAME).join(DISCOVERY_FILE_NAME);
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let parsed: KeeldDiscovery =
        serde_json::from_str(&raw).with_context(|| format!("parse {}", path.display()))?;
    Ok(Some(parsed))
}

/// Read `<data_dir>/run/keeld.token` if present and non-empty.
pub fn read_auth_token(data_dir: &Path) -> Result<Option<String>> {
    let path = data_dir.join(RUN_DIR_NAME).join(TOKEN_FILE_NAME);
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed))
    }
}

/// Non-blocking cross-platform probe checking whether `<data_dir>/run/keeld.lock` is free
/// (meaning no `keeld` process currently holds the exclusive daemon lock).
pub fn is_daemon_lock_free(data_dir: &Path) -> bool {
    let lock_path = data_dir.join(RUN_DIR_NAME).join(LOCK_FILE_NAME);
    if fs::symlink_metadata(&lock_path).is_err() {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&lock_path)
        {
            Ok(f) => f,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => return false,
        };
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            let _ = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
            true
        } else {
            false
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        match OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&lock_path)
        {
            Ok(_file) => true,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
            Err(_) => false,
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        true
    }
}

/// Check whether an OS process with `pid` currently exists.
pub fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return true;
        }
        matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EPERM)
        )
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}
