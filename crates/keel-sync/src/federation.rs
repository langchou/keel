//! M3 Heterogeneous Compute Federation & Ephemeral Workspace SSD Protection.
//!
//! Manages isolated borrowed execution workspaces under `<base_dir>`:
//! - `mirrors/<project_hash>.git` — shared bare Git mirrors (`--no-hardlinks`)
//! - `worktrees/<task_id>` — isolated detached Git worktrees
//! - `caches/<task_id>` — mandatory redirected build/temp caches (`CARGO_TARGET_DIR`, `TMPDIR`, etc.)
//! - `artifacts/<task_id>` — bounded output staging directories
//!
//! Enforces all 5 SSD Iron Laws:
//! 1. Pre-flight budget reservation (`estimated_bytes <= remaining` and host free `>= host_free_floor_bytes`),
//!    automatically invoking LRU Auto-GC before rejecting with [`FederationError::DiskBudgetExceeded`].
//! 2. Mandatory environment redirection (`CARGO_TARGET_DIR`, `TMPDIR`, `npm_config_cache`,
//!    `PNPM_STORE_DIR`, `XDG_CACHE_HOME`, `DERIVED_DATA_PATH`) into `caches/<task_id>/`.
//! 3. Background runtime disk circuit-breaker watchdog polling `caches/<task_id>` every
//!    `watchdog_interval_ms`: if size exceeds `per_task_cap_bytes` or host free space falls below
//!    redline, immediately terminates the entire child process tree (`killpg` on Unix via
//!    `process_group(0)` / `taskkill /F /T` on Windows), removes `caches/<task_id>`, and returns
//!    [`FederationError::DiskBudgetExceeded`].
//! 4. Lifecycle Auto-GC (`Pinned` active tasks NEVER evicted; `WarmCache` evicted by TTL + LRU down
//!    to `<= 75%` budget; `Primary` repositories NEVER touched).
//! 5. Repository firewall guard (`firewall == true && !explicit_consent` -> immediate
//!    [`FederationError::FirewallBlocked`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::{watch, Mutex};

use crate::event::atomic_write_file;
use crate::project_key::ProjectKey;

/// 1 MiB in bytes.
pub const MIB: u64 = 1024 * 1024;
/// 1 GiB in bytes.
pub const GIB: u64 = 1024 * 1024 * 1024;

/// Default total ephemeral workspace disk budget (8 GiB).
pub const DEFAULT_TOTAL_BUDGET_BYTES: u64 = 8 * GIB;
/// Default per-task disk cap enforced by pre-flight and the runtime watchdog (2 GiB).
pub const DEFAULT_PER_TASK_CAP_BYTES: u64 = 2 * GIB;
/// Default minimum free host disk floor required before starting a borrowed task (10 GiB).
pub const DEFAULT_HOST_FREE_FLOOR_BYTES: u64 = 10 * GIB;
/// Default TTL for warm build caches / worktrees after task completion (24 hours).
pub const DEFAULT_WARM_CACHE_TTL_SECS: u64 = 24 * 3600;
/// Default TTL for idle bare Git mirrors (72 hours).
pub const DEFAULT_MIRROR_TTL_SECS: u64 = 72 * 3600;
/// Default runtime watchdog polling interval (5000 ms).
pub const DEFAULT_WATCHDOG_INTERVAL_MS: u64 = 5_000;
/// Default per-stream stdout/stderr capture bound (1 MiB).
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 1024 * 1024;

const SUBDIR_MIRRORS: &str = "mirrors";
const SUBDIR_WORKTREES: &str = "worktrees";
const SUBDIR_CACHES: &str = "caches";
const SUBDIR_ARTIFACTS: &str = "artifacts";
const METADATA_FILE_NAME: &str = ".metadata.json";
const DOMAIN_EPHEMERAL_MIRROR: &[u8] = b"keel.sync.v1.ephemeral-mirror\0";

/// Mandatory build/cache environment variables forcibly redirected into `caches/<task_id>/`.
pub const MANDATORY_REDIRECTED_ENV_KEYS: [&str; 6] = [
    "CARGO_TARGET_DIR",
    "TMPDIR",
    "npm_config_cache",
    "PNPM_STORE_DIR",
    "XDG_CACHE_HOME",
    "DERIVED_DATA_PATH",
];

/// Callback providing host free disk space in bytes for a given filesystem path.
pub type HostFreeBytesProvider =
    Arc<dyn Fn(&Path) -> Result<u64, FederationError> + Send + Sync + 'static>;

/// Errors produced by [`EphemeralWorkspaceManager`] and M3 compute federation operations.
#[derive(Debug, Error)]
pub enum FederationError {
    #[error("disk budget exceeded (requested={requested_bytes} B, available={available_bytes} B): {reason}")]
    DiskBudgetExceeded {
        requested_bytes: u64,
        available_bytes: u64,
        reason: String,
    },

    #[error("ephemeral borrow blocked by repository firewall for `{project_key}`: {reason}")]
    FirewallBlocked {
        project_key: ProjectKey,
        reason: String,
    },

    #[error("borrowed command timed out for task `{task_id}` after {timeout_ms} ms")]
    CommandTimeout { task_id: String, timeout_ms: u64 },

    #[error("borrowed command cancelled for task `{task_id}`")]
    Cancelled { task_id: String },

    #[error("invalid federation request: {0}")]
    InvalidRequest(String),

    #[error("git command `{command}` failed: {stderr}")]
    GitCommandFailed { command: String, stderr: String },

    #[error("refusing to modify protected primary repository path `{path}`")]
    PrimaryPathViolation { path: String },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

/// SSD disk budget & Auto-GC policy governing an [`EphemeralWorkspaceManager`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskBudgetPolicy {
    pub total_budget_bytes: u64,
    pub per_task_cap_bytes: u64,
    pub host_free_floor_bytes: u64,
    pub warm_cache_ttl_secs: u64,
    pub mirror_ttl_secs: u64,
    pub watchdog_interval_ms: u64,
}

impl Default for DiskBudgetPolicy {
    fn default() -> Self {
        Self {
            total_budget_bytes: DEFAULT_TOTAL_BUDGET_BYTES,
            per_task_cap_bytes: DEFAULT_PER_TASK_CAP_BYTES,
            host_free_floor_bytes: DEFAULT_HOST_FREE_FLOOR_BYTES,
            warm_cache_ttl_secs: DEFAULT_WARM_CACHE_TTL_SECS,
            mirror_ttl_secs: DEFAULT_MIRROR_TTL_SECS,
            watchdog_interval_ms: DEFAULT_WATCHDOG_INTERVAL_MS,
        }
    }
}

impl DiskBudgetPolicy {
    /// Target post-GC occupancy ceiling (`75%` of `total_budget_bytes`).
    pub fn gc_target_bytes(&self) -> u64 {
        self.total_budget_bytes.saturating_mul(3) / 4
    }

    /// Runtime host free space redline below which the watchdog immediately trips the circuit
    /// breaker (`50%` of `host_free_floor_bytes`, i.e., `5 GiB` at the `10 GiB` default floor).
    pub fn host_free_redline_bytes(&self) -> u64 {
        self.host_free_floor_bytes / 2
    }

    /// Effective runtime watchdog polling interval (clamped to `>= 10 ms` to avoid busy spinning).
    pub fn effective_watchdog_interval(&self) -> Duration {
        Duration::from_millis(self.watchdog_interval_ms.max(10))
    }
}

/// Lifecycle state of an ephemeral workspace entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceLifecycleState {
    /// Actively executing or explicitly pinned; NEVER evicted by Auto-GC.
    Pinned,
    /// Inactive warm cache or mirror eligible for TTL and LRU Auto-GC.
    WarmCache,
}

/// Category of an ephemeral directory inside `<base_dir>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EphemeralEntryKind {
    Cache,
    Artifact,
    Worktree,
    Mirror,
}

impl EphemeralEntryKind {
    fn subdir_name(self) -> &'static str {
        match self {
            Self::Mirror => SUBDIR_MIRRORS,
            Self::Worktree => SUBDIR_WORKTREES,
            Self::Cache => SUBDIR_CACHES,
            Self::Artifact => SUBDIR_ARTIFACTS,
        }
    }

    fn key_prefix(self) -> &'static str {
        match self {
            Self::Mirror => "mirror",
            Self::Worktree => "worktree",
            Self::Cache => "cache",
            Self::Artifact => "artifact",
        }
    }
}

/// Snapshot of a single ephemeral directory tracked under `<base_dir>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EphemeralEntryStatus {
    pub id: String,
    pub kind: EphemeralEntryKind,
    pub state: WorkspaceLifecycleState,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub last_accessed_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_hash: Option<String>,
}

/// Point-in-time accounting snapshot of the ephemeral workspace disk budget and host disk floor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskBudgetSnapshot {
    pub base_dir: PathBuf,
    pub policy: DiskBudgetPolicy,
    pub total_used_bytes: u64,
    pub mirrors_bytes: u64,
    pub worktrees_bytes: u64,
    pub caches_bytes: u64,
    pub artifacts_bytes: u64,
    pub reserved_bytes: u64,
    pub remaining_budget_bytes: u64,
    pub host_free_bytes: u64,
    pub host_free_floor_bytes: u64,
    pub host_free_redline_bytes: u64,
    pub pinned_count: usize,
    pub warm_cache_count: usize,
    pub entries: Vec<EphemeralEntryStatus>,
}

/// Reason why Auto-GC removed an ephemeral entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GcEvictionReason {
    TtlExpired,
    LruBudgetPressure,
    BurnAfterUse,
}

/// Record of a single entry evicted during Auto-GC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GcEvictedEntry {
    pub id: String,
    pub kind: EphemeralEntryKind,
    pub path: PathBuf,
    pub freed_bytes: u64,
    pub reason: GcEvictionReason,
}

/// Summary report returned by [`EphemeralWorkspaceManager::run_gc`] and `run_gc_at`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GcReport {
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub freed_bytes: u64,
    pub target_bytes: u64,
    pub evicted: Vec<GcEvictedEntry>,
    pub pinned_preserved: usize,
    pub remaining_warm_entries: usize,
}

/// Cooperative cancellation handle for an in-flight borrowed execution.
#[derive(Debug, Clone)]
pub struct CancelToken {
    tx: Arc<watch::Sender<bool>>,
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelToken {
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(false);
        Self { tx: Arc::new(tx) }
    }

    pub fn cancel(&self) {
        let _ = self.tx.send(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    pub async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        if *rx.borrow() {
            return;
        }
        while rx.changed().await.is_ok() {
            if *rx.borrow() {
                return;
            }
        }
    }
}

/// Concrete redirected cache directories created under `caches/<task_id>/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedirectedEnv {
    pub cargo_target_dir: PathBuf,
    pub tmpdir: PathBuf,
    pub npm_config_cache: PathBuf,
    pub pnpm_store_dir: PathBuf,
    pub xdg_cache_home: PathBuf,
    pub derived_data_path: PathBuf,
}

impl RedirectedEnv {
    /// Builds all mandatory redirected paths rooted strictly inside `cache_dir` (`caches/<task_id>`).
    pub fn for_cache_dir(cache_dir: &Path) -> Self {
        Self {
            cargo_target_dir: cache_dir.join("cargo-target"),
            tmpdir: cache_dir.join("tmp"),
            npm_config_cache: cache_dir.join("npm-cache"),
            pnpm_store_dir: cache_dir.join("pnpm-store"),
            xdg_cache_home: cache_dir.join("xdg-cache"),
            derived_data_path: cache_dir.join("derived-data"),
        }
    }

    /// Creates all redirected subdirectories on disk.
    pub fn ensure_dirs(&self) -> Result<(), FederationError> {
        for dir in [
            &self.cargo_target_dir,
            &self.tmpdir,
            &self.npm_config_cache,
            &self.pnpm_store_dir,
            &self.xdg_cache_home,
            &self.derived_data_path,
        ] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    /// Returns the mandatory `(KEY, VALUE)` environment assignments.
    pub fn env_pairs(&self) -> [(&'static str, &Path); 6] {
        [
            ("CARGO_TARGET_DIR", self.cargo_target_dir.as_path()),
            ("TMPDIR", self.tmpdir.as_path()),
            ("npm_config_cache", self.npm_config_cache.as_path()),
            ("PNPM_STORE_DIR", self.pnpm_store_dir.as_path()),
            ("XDG_CACHE_HOME", self.xdg_cache_home.as_path()),
            ("DERIVED_DATA_PATH", self.derived_data_path.as_path()),
        ]
    }

    /// Converts the mandatory environment redirections into a deterministic `BTreeMap`.
    pub fn to_env_map(&self) -> BTreeMap<String, String> {
        self.env_pairs()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string_lossy().into_owned()))
            .collect()
    }
}

/// Request to run a borrowed build/test command inside an isolated ephemeral workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BorrowedExecRequest {
    pub task_id: String,
    pub project_key: ProjectKey,
    /// Optional local repository path or Git URL used to clone/refresh `mirrors/<project_hash>.git`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_repo: Option<String>,
    /// Optional Git commit OID, branch, tag, or hidden ref (e.g. `refs/keel/wip/<tid>`) to check out
    /// detached inside `worktrees/<task_id>`. Defaults to `HEAD` when a mirror is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// Program executable to spawn inside `worktrees/<task_id>`.
    pub program: String,
    /// Command-line arguments passed to `program`.
    #[serde(default)]
    pub args: Vec<String>,
    /// Additional environment variables (mandatory SSD-budget env vars always override these).
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Pre-flight disk reservation estimate in bytes.
    pub estimated_bytes: u64,
    /// Mirrors `project_catalog.firewall`.
    #[serde(default)]
    pub firewall: bool,
    /// Must be `true` when `firewall == true`, otherwise immediately rejected with `FirewallBlocked`.
    #[serde(default)]
    pub explicit_consent: bool,
    /// Optional execution timeout in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Optional per-stream stdout/stderr capture bound in bytes (default 1 MiB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_bytes: Option<usize>,
}

/// Result of a completed borrowed execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BorrowedExecResult {
    pub task_id: String,
    pub project_key: ProjectKey,
    pub project_hash: String,
    pub worktree_path: PathBuf,
    pub cache_path: PathBuf,
    pub artifacts_path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_out_commit: Option<String>,
    pub exit_code: i32,
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub duration_ms: u64,
    pub peak_cache_bytes: u64,
    pub final_cache_bytes: u64,
    pub redirected_env: BTreeMap<String, String>,
}

/// Deterministically hashes a [`ProjectKey`] into a 16-character lowercase hex identifier
/// for `mirrors/<project_hash>.git`.
pub fn project_mirror_hash(project_key: &ProjectKey) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(DOMAIN_EPHEMERAL_MIRROR);
    hasher.update(project_key.as_str().as_bytes());
    hex::encode(&hasher.finalize().as_bytes()[..8])
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedEntryMeta {
    last_accessed_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_hash: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedMetadata {
    entries: BTreeMap<String, PersistedEntryMeta>,
}

impl PersistedMetadata {
    fn key(kind: EphemeralEntryKind, id: &str) -> String {
        format!("{}:{id}", kind.key_prefix())
    }

    fn get(&self, kind: EphemeralEntryKind, id: &str) -> Option<&PersistedEntryMeta> {
        self.entries.get(&Self::key(kind, id))
    }

    fn touch(
        &mut self,
        kind: EphemeralEntryKind,
        id: &str,
        at: DateTime<Utc>,
        project_hash: Option<String>,
    ) {
        let entry = self
            .entries
            .entry(Self::key(kind, id))
            .or_insert_with(|| PersistedEntryMeta {
                last_accessed_at: at,
                project_hash: project_hash.clone(),
            });
        entry.last_accessed_at = at;
        if project_hash.is_some() {
            entry.project_hash = project_hash;
        }
    }

    fn remove(&mut self, kind: EphemeralEntryKind, id: &str) {
        self.entries.remove(&Self::key(kind, id));
    }
}

#[derive(Debug, Clone)]
struct PinnedTaskInfo {
    reserved_bytes: u64,
    project_hash: Option<String>,
}

#[derive(Debug, Default)]
struct ManagerState {
    pinned_tasks: HashMap<String, PinnedTaskInfo>,
    primary_repos: BTreeSet<PathBuf>,
    metadata: PersistedMetadata,
}

/// Manages ephemeral borrowed workspaces under `<base_dir>` while enforcing all 5 SSD Iron Laws.
pub struct EphemeralWorkspaceManager {
    base_dir: PathBuf,
    policy: DiskBudgetPolicy,
    state: Arc<Mutex<ManagerState>>,
    mirror_locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    host_free_provider: HostFreeBytesProvider,
}

impl std::fmt::Debug for EphemeralWorkspaceManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EphemeralWorkspaceManager")
            .field("base_dir", &self.base_dir)
            .field("policy", &self.policy)
            .finish()
    }
}

impl EphemeralWorkspaceManager {
    /// Creates or opens an [`EphemeralWorkspaceManager`] rooted at `base_dir`.
    ///
    /// Automatically initializes `mirrors/`, `worktrees/`, `caches/`, and `artifacts/`
    /// subdirectories and loads persisted LRU metadata if present.
    pub fn new(
        base_dir: impl AsRef<Path>,
        policy: DiskBudgetPolicy,
    ) -> Result<Self, FederationError> {
        let base_dir = base_dir.as_ref().to_path_buf();
        fs::create_dir_all(base_dir.join(SUBDIR_MIRRORS))?;
        fs::create_dir_all(base_dir.join(SUBDIR_WORKTREES))?;
        fs::create_dir_all(base_dir.join(SUBDIR_CACHES))?;
        fs::create_dir_all(base_dir.join(SUBDIR_ARTIFACTS))?;

        let metadata = load_metadata(&base_dir);
        let state = ManagerState {
            pinned_tasks: HashMap::new(),
            primary_repos: BTreeSet::new(),
            metadata,
        };

        Ok(Self {
            base_dir,
            policy,
            state: Arc::new(Mutex::new(state)),
            mirror_locks: Arc::new(Mutex::new(HashMap::new())),
            host_free_provider: Arc::new(default_host_free_bytes),
        })
    }

    /// Overrides the host free-disk probe (primarily useful for deterministic tests).
    pub fn with_host_free_provider(mut self, provider: HostFreeBytesProvider) -> Self {
        self.host_free_provider = provider;
        self
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    pub fn policy(&self) -> DiskBudgetPolicy {
        self.policy
    }

    /// Returns `mirrors/<project_hash>.git` for `project_key`.
    pub fn mirror_path(&self, project_key: &ProjectKey) -> PathBuf {
        let hash = project_mirror_hash(project_key);
        self.base_dir
            .join(SUBDIR_MIRRORS)
            .join(format!("{hash}.git"))
    }

    /// Returns `worktrees/<task_id>` after validating `task_id` against path traversal.
    pub fn worktree_path(&self, task_id: &str) -> Result<PathBuf, FederationError> {
        validate_entry_id(task_id)?;
        Ok(self.base_dir.join(SUBDIR_WORKTREES).join(task_id))
    }

    /// Returns `caches/<task_id>` after validating `task_id` against path traversal.
    pub fn cache_path(&self, task_id: &str) -> Result<PathBuf, FederationError> {
        validate_entry_id(task_id)?;
        Ok(self.base_dir.join(SUBDIR_CACHES).join(task_id))
    }

    /// Returns `artifacts/<task_id>` after validating `task_id` against path traversal.
    pub fn artifacts_path(&self, task_id: &str) -> Result<PathBuf, FederationError> {
        validate_entry_id(task_id)?;
        Ok(self.base_dir.join(SUBDIR_ARTIFACTS).join(task_id))
    }

    /// Registers a `Primary` repository path as explicitly protected (never touched by GC or cleanup).
    pub async fn register_primary_repo(
        &self,
        path: impl AsRef<Path>,
    ) -> Result<(), FederationError> {
        let canonical = path
            .as_ref()
            .canonicalize()
            .unwrap_or_else(|_| path.as_ref().to_path_buf());
        let mut guard = self.state.lock().await;
        guard.primary_repos.insert(canonical);
        Ok(())
    }

    /// Marks `task_id` (and optionally its project mirror) as `Pinned` so Auto-GC will NEVER evict it.
    pub async fn pin_task(
        &self,
        task_id: &str,
        project_key: Option<&ProjectKey>,
        reserved_bytes: u64,
    ) -> Result<(), FederationError> {
        validate_entry_id(task_id)?;
        let project_hash = project_key.map(project_mirror_hash);
        let now = Utc::now();
        let mut guard = self.state.lock().await;
        guard.pinned_tasks.insert(
            task_id.to_string(),
            PinnedTaskInfo {
                reserved_bytes,
                project_hash: project_hash.clone(),
            },
        );
        guard.metadata.touch(
            EphemeralEntryKind::Cache,
            task_id,
            now,
            project_hash.clone(),
        );
        guard.metadata.touch(
            EphemeralEntryKind::Worktree,
            task_id,
            now,
            project_hash.clone(),
        );
        guard.metadata.touch(
            EphemeralEntryKind::Artifact,
            task_id,
            now,
            project_hash.clone(),
        );
        if let Some(ref ph) = project_hash {
            guard
                .metadata
                .touch(EphemeralEntryKind::Mirror, ph, now, Some(ph.clone()));
        }
        persist_metadata(&self.base_dir, &guard.metadata)?;
        Ok(())
    }

    /// Releases a `Pinned` task back to `WarmCache`.
    pub async fn unpin_task(&self, task_id: &str) -> Result<(), FederationError> {
        validate_entry_id(task_id)?;
        let now = Utc::now();
        let mut guard = self.state.lock().await;
        let removed = guard.pinned_tasks.remove(task_id);
        let project_hash = removed.and_then(|info| info.project_hash);
        for kind in [
            EphemeralEntryKind::Cache,
            EphemeralEntryKind::Worktree,
            EphemeralEntryKind::Artifact,
        ] {
            if self.entry_dir_path(kind, task_id).exists() {
                guard
                    .metadata
                    .touch(kind, task_id, now, project_hash.clone());
            }
        }
        if let Some(ref ph) = project_hash {
            if self.entry_dir_path(EphemeralEntryKind::Mirror, ph).exists() {
                guard
                    .metadata
                    .touch(EphemeralEntryKind::Mirror, ph, now, Some(ph.clone()));
            }
        }
        persist_metadata(&self.base_dir, &guard.metadata)?;
        Ok(())
    }

    /// Updates the LRU `last_accessed_at` timestamp for an existing ephemeral entry.
    pub async fn touch_warm_entry(
        &self,
        kind: EphemeralEntryKind,
        id: &str,
        accessed_at: DateTime<Utc>,
    ) -> Result<(), FederationError> {
        validate_entry_id(id)?;
        let mut guard = self.state.lock().await;
        let project_hash = if kind == EphemeralEntryKind::Mirror {
            Some(id.to_string())
        } else {
            guard
                .metadata
                .get(kind, id)
                .and_then(|m| m.project_hash.clone())
        };
        guard.metadata.touch(kind, id, accessed_at, project_hash);
        persist_metadata(&self.base_dir, &guard.metadata)?;
        Ok(())
    }

    /// Computes a full point-in-time [`DiskBudgetSnapshot`] of all ephemeral directories and host disk space.
    pub async fn snapshot(&self) -> Result<DiskBudgetSnapshot, FederationError> {
        let guard = self.state.lock().await;
        self.compute_snapshot_locked(&guard)
    }

    /// Runs Lifecycle Auto-GC (Iron Law 4) at the current wall-clock time down to `<= 75%` budget.
    pub async fn run_gc(&self) -> Result<GcReport, FederationError> {
        self.run_gc_at(Utc::now(), None).await
    }

    /// Runs Lifecycle Auto-GC (Iron Law 4) at an explicit timestamp `now` and optional target ceiling.
    ///
    /// - `Pinned` tasks and mirrors referenced by `Pinned` tasks are NEVER evicted.
    /// - TTL-expired `WarmCache` entries (`>= warm_cache_ttl_secs` for caches/worktrees/artifacts,
    ///   `>= mirror_ttl_secs` for unreferenced mirrors) are evicted first.
    /// - Remaining `WarmCache` entries are evicted in strict LRU order until total ephemeral usage
    ///   is `<= target_bytes` (default `75%` of `total_budget_bytes`).
    /// - `Primary` repositories and paths outside `<base_dir>` are NEVER touched.
    pub async fn run_gc_at(
        &self,
        now: DateTime<Utc>,
        target_bytes_override: Option<u64>,
    ) -> Result<GcReport, FederationError> {
        let mut guard = self.state.lock().await;
        self.run_gc_locked(&mut guard, now, target_bytes_override)
    }

    /// Ensures `mirrors/<project_hash>.git` is cloned or updated from `source_repo`.
    pub async fn ensure_mirror(
        &self,
        project_key: &ProjectKey,
        source_repo: &str,
        extra_ref: Option<&str>,
    ) -> Result<PathBuf, FederationError> {
        let project_hash = project_mirror_hash(project_key);
        let mirror_path = self.mirror_path(project_key);
        let mirror_lock = self.mirror_lock(&project_hash).await;
        let _lock_guard = mirror_lock.lock().await;

        sync_bare_mirror(&mirror_path, source_repo, extra_ref).await?;

        let mut guard = self.state.lock().await;
        guard.metadata.touch(
            EphemeralEntryKind::Mirror,
            &project_hash,
            Utc::now(),
            Some(project_hash.clone()),
        );
        persist_metadata(&self.base_dir, &guard.metadata)?;
        Ok(mirror_path)
    }

    /// Executes a borrowed command inside an isolated ephemeral workspace, enforcing all 5 SSD Iron Laws.
    pub async fn execute_borrowed(
        &self,
        req: BorrowedExecRequest,
    ) -> Result<BorrowedExecResult, FederationError> {
        self.execute_borrowed_with_cancel(req, None).await
    }

    /// Executes a borrowed command with cooperative cancellation support, enforcing all 5 SSD Iron Laws.
    pub async fn execute_borrowed_with_cancel(
        &self,
        req: BorrowedExecRequest,
        cancel: Option<CancelToken>,
    ) -> Result<BorrowedExecResult, FederationError> {
        // ====================================================================
        // Iron Law 5: Repo Firewall Guard (checked immediately before any I/O)
        // ====================================================================
        if req.firewall && !req.explicit_consent {
            return Err(FederationError::FirewallBlocked {
                project_key: req.project_key.clone(),
                reason: "ephemeral borrowed execution blocked because repository firewall is enabled without explicit consent".to_string(),
            });
        }

        validate_entry_id(&req.task_id)?;
        if req.program.trim().is_empty() {
            return Err(FederationError::InvalidRequest(
                "borrowed execution program cannot be empty".to_string(),
            ));
        }

        // Reject early if estimate already exceeds per-task cap.
        if req.estimated_bytes > self.policy.per_task_cap_bytes {
            return Err(FederationError::DiskBudgetExceeded {
                requested_bytes: req.estimated_bytes,
                available_bytes: self.policy.per_task_cap_bytes,
                reason: format!(
                    "estimated task footprint ({} B) exceeds per-task cap ({} B)",
                    req.estimated_bytes, self.policy.per_task_cap_bytes
                ),
            });
        }

        let project_hash = project_mirror_hash(&req.project_key);
        let mirror_path_candidate = self.mirror_path(&req.project_key);
        let uses_mirror = req.source_repo.is_some()
            || req.git_ref.is_some()
            || mirror_path_candidate.join("HEAD").exists();

        // ====================================================================
        // Iron Law 1: Pre-flight Budget Reservation + Automatic LRU Auto-GC
        // ====================================================================
        {
            let mut guard = self.state.lock().await;
            if guard.pinned_tasks.contains_key(&req.task_id) {
                return Err(FederationError::InvalidRequest(format!(
                    "task `{}` is already pinned/executing",
                    req.task_id
                )));
            }

            let snap_before = self.compute_snapshot_locked(&guard)?;
            let needs_gc = req.estimated_bytes > snap_before.remaining_budget_bytes
                || snap_before.host_free_bytes < self.policy.host_free_floor_bytes;

            if needs_gc {
                let target_override = if snap_before.host_free_bytes
                    < self.policy.host_free_floor_bytes
                {
                    // Host free floor breached: evict all unpinned warm entries to reclaim maximum space.
                    Some(0)
                } else {
                    let unmaterialized_reserved = self.unmaterialized_reserved_bytes(&guard, &snap_before.entries);
                    let needed_ceiling = self
                        .policy
                        .total_budget_bytes
                        .saturating_sub(req.estimated_bytes)
                        .saturating_sub(unmaterialized_reserved);
                    Some(self.policy.gc_target_bytes().min(needed_ceiling))
                };
                self.run_gc_locked(&mut guard, Utc::now(), target_override)?;
            }

            let snap_after = self.compute_snapshot_locked(&guard)?;
            if snap_after.host_free_bytes < self.policy.host_free_floor_bytes {
                return Err(FederationError::DiskBudgetExceeded {
                    requested_bytes: req.estimated_bytes,
                    available_bytes: snap_after.remaining_budget_bytes,
                    reason: format!(
                        "host free disk space ({} B) is below host_free_floor_bytes ({} B) even after LRU GC",
                        snap_after.host_free_bytes, self.policy.host_free_floor_bytes
                    ),
                });
            }
            if req.estimated_bytes > snap_after.remaining_budget_bytes {
                return Err(FederationError::DiskBudgetExceeded {
                    requested_bytes: req.estimated_bytes,
                    available_bytes: snap_after.remaining_budget_bytes,
                    reason: format!(
                        "requested {} B exceeds remaining ephemeral disk budget {} B even after LRU GC",
                        req.estimated_bytes, snap_after.remaining_budget_bytes
                    ),
                });
            }

            // Atomically pin task + reserve budget before dropping the state lock.
            let now = Utc::now();
            let mirror_pin = uses_mirror.then(|| project_hash.clone());
            guard.pinned_tasks.insert(
                req.task_id.clone(),
                PinnedTaskInfo {
                    reserved_bytes: req.estimated_bytes,
                    project_hash: mirror_pin.clone(),
                },
            );
            guard.metadata.touch(
                EphemeralEntryKind::Cache,
                &req.task_id,
                now,
                mirror_pin.clone(),
            );
            guard.metadata.touch(
                EphemeralEntryKind::Worktree,
                &req.task_id,
                now,
                mirror_pin.clone(),
            );
            guard.metadata.touch(
                EphemeralEntryKind::Artifact,
                &req.task_id,
                now,
                mirror_pin.clone(),
            );
            if let Some(ref ph) = mirror_pin {
                guard
                    .metadata
                    .touch(EphemeralEntryKind::Mirror, ph, now, Some(ph.clone()));
            }
            persist_metadata(&self.base_dir, &guard.metadata)?;
        }

        // Run the body and guarantee the task pin is ALWAYS released on every exit path.
        let exec_res = self
            .execute_pinned_body(&req, &project_hash, uses_mirror, cancel)
            .await;

        let finalize_res = self
            .finalize_task_after_exec(&req.task_id, uses_mirror.then_some(project_hash.as_str()), &exec_res)
            .await;

        match (exec_res, finalize_res) {
            (Ok(mut result), Ok(burned)) => {
                if burned {
                    result.final_cache_bytes = 0;
                }
                Ok(result)
            }
            (Err(err), _) => Err(err),
            (Ok(_), Err(err)) => Err(err),
        }
    }

    async fn execute_pinned_body(
        &self,
        req: &BorrowedExecRequest,
        project_hash: &str,
        uses_mirror: bool,
        cancel: Option<CancelToken>,
    ) -> Result<BorrowedExecResult, FederationError> {
        let worktree_path = self.worktree_path(&req.task_id)?;
        let cache_path = self.cache_path(&req.task_id)?;
        let artifacts_path = self.artifacts_path(&req.task_id)?;

        // Prepare isolated cache subdirectories and artifact staging dir.
        fs::create_dir_all(&cache_path)?;
        fs::create_dir_all(&artifacts_path)?;
        let redirected = RedirectedEnv::for_cache_dir(&cache_path);
        redirected.ensure_dirs()?;

        // Prepare isolated git worktree from bare mirror (or clean directory if mirrorless).
        let (mirror_path, checked_out_commit) = if uses_mirror {
            let mirror_path = self.mirror_path(&req.project_key);
            let mirror_lock = self.mirror_lock(project_hash).await;
            let _lock_guard = mirror_lock.lock().await;

            if let Some(ref src) = req.source_repo {
                sync_bare_mirror(&mirror_path, src, req.git_ref.as_deref()).await?;
            } else if !mirror_path.join("HEAD").exists() {
                return Err(FederationError::InvalidRequest(format!(
                    "git_ref `{}` requested for `{}` but no source_repo or existing bare mirror is available",
                    req.git_ref.as_deref().unwrap_or("HEAD"),
                    req.project_key
                )));
            }

            let commit = checkout_isolated_worktree(
                &mirror_path,
                &worktree_path,
                req.git_ref.as_deref().unwrap_or("HEAD"),
            )
            .await?;
            (Some(mirror_path), Some(commit))
        } else {
            fs::create_dir_all(&worktree_path)?;
            (None, None)
        };

        // Check if cancellation already arrived before spawn.
        if cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            return Err(FederationError::Cancelled {
                task_id: req.task_id.clone(),
            });
        }

        // ====================================================================
        // Iron Law 2: Mandatory Environment Redirection into `caches/<task_id>/`
        // ====================================================================
        let mut cmd = Command::new(&req.program);
        cmd.args(&req.args)
            .current_dir(&worktree_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_COMMON_DIR");

        // Apply caller-supplied env vars FIRST so mandatory cache redirections cannot be overridden.
        for (k, v) in &req.env {
            cmd.env(k, v);
        }
        for (k, v) in redirected.env_pairs() {
            cmd.env(k, v);
        }
        #[cfg(windows)]
        {
            cmd.env("TEMP", &redirected.tmpdir);
            cmd.env("TMP", &redirected.tmpdir);
        }
        #[cfg(unix)]
        {
            // Place the child in its own process group (PGID == child PID) so killpg terminates
            // the entire spawned process tree atomically.
            cmd.process_group(0);
        }

        let start_time = Instant::now();
        let mut child = cmd.spawn()?;
        let child_pid = child.id();

        let max_output_bytes = req.max_output_bytes.unwrap_or(DEFAULT_MAX_OUTPUT_BYTES);
        let stdout_handle = child
            .stdout
            .take()
            .map(|pipe| tokio::spawn(read_bounded(pipe, max_output_bytes)));
        let stderr_handle = child
            .stderr
            .take()
            .map(|pipe| tokio::spawn(read_bounded(pipe, max_output_bytes)));

        // ====================================================================
        // Iron Law 3: Background Runtime Disk Circuit-Breaker Watchdog
        // ====================================================================
        let mut peak_cache_bytes = dir_size_bytes(&cache_path)?;
        let watchdog_period = self.policy.effective_watchdog_interval();
        let mut watchdog =
            tokio::time::interval_at(tokio::time::Instant::now() + watchdog_period, watchdog_period);
        watchdog.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        let per_task_cap = self.policy.per_task_cap_bytes;
        let host_redline = self.policy.host_free_redline_bytes();

        enum ExecLoopOutcome {
            Exited(std::io::Result<std::process::ExitStatus>),
            CircuitBreaker {
                requested_bytes: u64,
                available_bytes: u64,
                reason: String,
            },
            TimedOut(u64),
            Cancelled,
        }

        let loop_outcome = {
            let wait_fut = child.wait();
            tokio::pin!(wait_fut);

            let timeout_fut = wait_optional_timeout(req.timeout_ms);
            tokio::pin!(timeout_fut);

            let cancel_fut = wait_optional_cancel(cancel.as_ref());
            tokio::pin!(cancel_fut);

            loop {
                tokio::select! {
                    biased;
                    status_res = &mut wait_fut => {
                        break ExecLoopOutcome::Exited(status_res);
                    }
                    _ = &mut cancel_fut => {
                        break ExecLoopOutcome::Cancelled;
                    }
                    timed_out_ms = &mut timeout_fut => {
                        break ExecLoopOutcome::TimedOut(timed_out_ms);
                    }
                    _ = watchdog.tick() => {
                        let scan_path = cache_path.clone();
                        let cache_bytes = tokio::task::spawn_blocking(move || dir_size_bytes(&scan_path))
                            .await
                            .map_err(|e| FederationError::Io(std::io::Error::other(e.to_string())))??;
                        peak_cache_bytes = peak_cache_bytes.max(cache_bytes);

                        if cache_bytes > per_task_cap {
                            break ExecLoopOutcome::CircuitBreaker {
                                requested_bytes: cache_bytes,
                                available_bytes: per_task_cap,
                                reason: format!(
                                    "runtime watchdog tripped for task `{}`: cache usage {} B exceeded per_task_cap_bytes {} B",
                                    req.task_id, cache_bytes, per_task_cap
                                ),
                            };
                        }

                        if host_redline > 0 {
                            let host_free = (self.host_free_provider)(&self.base_dir)?;
                            if host_free < host_redline {
                                break ExecLoopOutcome::CircuitBreaker {
                                    requested_bytes: cache_bytes,
                                    available_bytes: host_free,
                                    reason: format!(
                                        "runtime watchdog tripped for task `{}`: host free disk {} B fell below redline {} B",
                                        req.task_id, host_free, host_redline
                                    ),
                                };
                            }
                        }
                    }
                }
            }
        };

        match loop_outcome {
            ExecLoopOutcome::CircuitBreaker {
                requested_bytes,
                available_bytes,
                reason,
            } => {
                terminate_process_tree(&mut child, child_pid).await;
                abort_output_readers(stdout_handle, stderr_handle).await;
                self.remove_task_cache_guarded(&cache_path).await?;
                Err(FederationError::DiskBudgetExceeded {
                    requested_bytes,
                    available_bytes,
                    reason,
                })
            }
            ExecLoopOutcome::TimedOut(timeout_ms) => {
                terminate_process_tree(&mut child, child_pid).await;
                abort_output_readers(stdout_handle, stderr_handle).await;
                Err(FederationError::CommandTimeout {
                    task_id: req.task_id.clone(),
                    timeout_ms,
                })
            }
            ExecLoopOutcome::Cancelled => {
                terminate_process_tree(&mut child, child_pid).await;
                abort_output_readers(stdout_handle, stderr_handle).await;
                Err(FederationError::Cancelled {
                    task_id: req.task_id.clone(),
                })
            }
            ExecLoopOutcome::Exited(status_res) => {
                let status = status_res?;
                let (stdout_bytes, stdout_truncated) = collect_output_reader(stdout_handle).await;
                let (stderr_bytes, stderr_truncated) = collect_output_reader(stderr_handle).await;

                // Post-exit burst check: catch runaway writes that finished faster than one watchdog tick.
                let final_cache_bytes = dir_size_bytes(&cache_path)?;
                peak_cache_bytes = peak_cache_bytes.max(final_cache_bytes);
                if final_cache_bytes > per_task_cap {
                    self.remove_task_cache_guarded(&cache_path).await?;
                    return Err(FederationError::DiskBudgetExceeded {
                        requested_bytes: final_cache_bytes,
                        available_bytes: per_task_cap,
                        reason: format!(
                            "task `{}` cache usage ({} B) exceeded per_task_cap_bytes ({} B) on completion",
                            req.task_id, final_cache_bytes, per_task_cap
                        ),
                    });
                }

                let duration_ms = start_time.elapsed().as_millis() as u64;
                let exit_code = status.code().unwrap_or(-1);

                Ok(BorrowedExecResult {
                    task_id: req.task_id.clone(),
                    project_key: req.project_key.clone(),
                    project_hash: project_hash.to_string(),
                    worktree_path,
                    cache_path,
                    artifacts_path,
                    mirror_path,
                    checked_out_commit,
                    exit_code,
                    success: status.success(),
                    stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
                    stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
                    stdout_truncated,
                    stderr_truncated,
                    duration_ms,
                    peak_cache_bytes,
                    final_cache_bytes,
                    redirected_env: redirected.to_env_map(),
                })
            }
        }
    }

    async fn finalize_task_after_exec(
        &self,
        task_id: &str,
        project_hash: Option<&str>,
        exec_res: &Result<BorrowedExecResult, FederationError>,
    ) -> Result<bool, FederationError> {
        let now = Utc::now();
        let mut burned = false;
        let mut guard = self.state.lock().await;
        guard.pinned_tasks.remove(task_id);

        let cache_dir = self.base_dir.join(SUBDIR_CACHES).join(task_id);
        let worktree_dir = self.base_dir.join(SUBDIR_WORKTREES).join(task_id);
        let artifacts_dir = self.base_dir.join(SUBDIR_ARTIFACTS).join(task_id);

        let burn_after_use = self.policy.warm_cache_ttl_secs == 0 && exec_res.is_ok();
        if burn_after_use {
            if cache_dir.exists() {
                safe_remove_ephemeral_dir(
                    &self.base_dir,
                    SUBDIR_CACHES,
                    &cache_dir,
                    &guard.primary_repos,
                )?;
            }
            if worktree_dir.exists() {
                safe_remove_ephemeral_dir(
                    &self.base_dir,
                    SUBDIR_WORKTREES,
                    &worktree_dir,
                    &guard.primary_repos,
                )?;
                if let Some(ph) = project_hash {
                    let mirror_dir = self.base_dir.join(SUBDIR_MIRRORS).join(format!("{ph}.git"));
                    prune_mirror_worktrees_sync(&mirror_dir);
                }
            }
            guard.metadata.remove(EphemeralEntryKind::Cache, task_id);
            guard.metadata.remove(EphemeralEntryKind::Worktree, task_id);
            burned = true;
        } else {
            if cache_dir.exists() {
                guard.metadata.touch(
                    EphemeralEntryKind::Cache,
                    task_id,
                    now,
                    project_hash.map(ToOwned::to_owned),
                );
            } else {
                guard.metadata.remove(EphemeralEntryKind::Cache, task_id);
            }
            if worktree_dir.exists() {
                guard.metadata.touch(
                    EphemeralEntryKind::Worktree,
                    task_id,
                    now,
                    project_hash.map(ToOwned::to_owned),
                );
            } else {
                guard.metadata.remove(EphemeralEntryKind::Worktree, task_id);
            }
        }

        if artifacts_dir.exists() {
            guard.metadata.touch(
                EphemeralEntryKind::Artifact,
                task_id,
                now,
                project_hash.map(ToOwned::to_owned),
            );
        } else {
            guard.metadata.remove(EphemeralEntryKind::Artifact, task_id);
        }

        if let Some(ph) = project_hash {
            let mirror_dir = self.base_dir.join(SUBDIR_MIRRORS).join(format!("{ph}.git"));
            if mirror_dir.exists() {
                guard
                    .metadata
                    .touch(EphemeralEntryKind::Mirror, ph, now, Some(ph.to_string()));
            }
        }

        persist_metadata(&self.base_dir, &guard.metadata)?;
        Ok(burned)
    }

    async fn remove_task_cache_guarded(&self, cache_path: &Path) -> Result<(), FederationError> {
        let primary_repos = {
            let guard = self.state.lock().await;
            guard.primary_repos.clone()
        };
        let mut last_err = None;
        for attempt in 0..5 {
            match safe_remove_ephemeral_dir(&self.base_dir, SUBDIR_CACHES, cache_path, &primary_repos) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    last_err = Some(err);
                    if attempt < 4 {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| {
            FederationError::Io(std::io::Error::other("failed to clean task cache directory"))
        }))
    }

    async fn mirror_lock(&self, project_hash: &str) -> Arc<Mutex<()>> {
        let mut locks = self.mirror_locks.lock().await;
        locks
            .entry(project_hash.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    fn entry_dir_path(&self, kind: EphemeralEntryKind, id: &str) -> PathBuf {
        let sub = self.base_dir.join(kind.subdir_name());
        if kind == EphemeralEntryKind::Mirror {
            sub.join(format!("{id}.git"))
        } else {
            sub.join(id)
        }
    }

    fn scan_entries_locked(
        &self,
        state: &ManagerState,
    ) -> Result<Vec<EphemeralEntryStatus>, FederationError> {
        let pinned_mirrors: BTreeSet<&str> = state
            .pinned_tasks
            .values()
            .filter_map(|info| info.project_hash.as_deref())
            .collect();

        let mut entries = Vec::new();
        for kind in [
            EphemeralEntryKind::Mirror,
            EphemeralEntryKind::Worktree,
            EphemeralEntryKind::Cache,
            EphemeralEntryKind::Artifact,
        ] {
            let parent = self.base_dir.join(kind.subdir_name());
            if !parent.exists() {
                continue;
            }
            for dir_entry in fs::read_dir(&parent)? {
                let dir_entry = match dir_entry {
                    Ok(e) => e,
                    Err(e) if e.kind() == ErrorKind::NotFound => continue,
                    Err(e) => return Err(FederationError::Io(e)),
                };
                let path = dir_entry.path();
                let meta = match fs::symlink_metadata(&path) {
                    Ok(m) => m,
                    Err(e) if e.kind() == ErrorKind::NotFound => continue,
                    Err(e) => return Err(FederationError::Io(e)),
                };
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    continue;
                }
                let Some(raw_name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if raw_name.starts_with('.') {
                    continue;
                }

                let id = if kind == EphemeralEntryKind::Mirror {
                    match raw_name.strip_suffix(".git") {
                        Some(stripped) if !stripped.is_empty() => stripped.to_string(),
                        _ => raw_name.to_string(),
                    }
                } else {
                    raw_name.to_string()
                };

                let is_pinned = match kind {
                    EphemeralEntryKind::Mirror => pinned_mirrors.contains(id.as_str()),
                    EphemeralEntryKind::Worktree
                    | EphemeralEntryKind::Cache
                    | EphemeralEntryKind::Artifact => state.pinned_tasks.contains_key(&id),
                };

                let persisted = state.metadata.get(kind, &id);
                let last_accessed_at = persisted
                    .map(|p| p.last_accessed_at)
                    .unwrap_or_else(|| {
                        meta.modified()
                            .map(DateTime::<Utc>::from)
                            .unwrap_or_else(|_| Utc::now())
                    });
                let project_hash = if kind == EphemeralEntryKind::Mirror {
                    Some(id.clone())
                } else {
                    persisted.and_then(|p| p.project_hash.clone())
                };

                let size_bytes = dir_size_bytes(&path)?;
                entries.push(EphemeralEntryStatus {
                    id,
                    kind,
                    state: if is_pinned {
                        WorkspaceLifecycleState::Pinned
                    } else {
                        WorkspaceLifecycleState::WarmCache
                    },
                    path,
                    size_bytes,
                    last_accessed_at,
                    project_hash,
                });
            }
        }

        entries.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.id.cmp(&b.id)));
        Ok(entries)
    }

    fn unmaterialized_reserved_bytes(
        &self,
        state: &ManagerState,
        entries: &[EphemeralEntryStatus],
    ) -> u64 {
        let mut pinned_disk_by_task: HashMap<&str, u64> = HashMap::new();
        for entry in entries {
            if entry.state == WorkspaceLifecycleState::Pinned
                && entry.kind != EphemeralEntryKind::Mirror
            {
                let slot = pinned_disk_by_task.entry(entry.id.as_str()).or_insert(0);
                *slot = slot.saturating_add(entry.size_bytes);
            }
        }
        let mut unmaterialized = 0u64;
        for (task_id, info) in &state.pinned_tasks {
            let task_disk = pinned_disk_by_task.get(task_id.as_str()).copied().unwrap_or(0);
            unmaterialized = unmaterialized
                .saturating_add(info.reserved_bytes.saturating_sub(task_disk));
        }
        unmaterialized
    }

    fn compute_snapshot_locked(
        &self,
        state: &ManagerState,
    ) -> Result<DiskBudgetSnapshot, FederationError> {
        let entries = self.scan_entries_locked(state)?;
        let mut mirrors_bytes = 0u64;
        let mut worktrees_bytes = 0u64;
        let mut caches_bytes = 0u64;
        let mut artifacts_bytes = 0u64;
        let mut pinned_count = 0usize;
        let mut warm_cache_count = 0usize;
        let mut pinned_disk_by_task: HashMap<&str, u64> = HashMap::new();

        for entry in &entries {
            match entry.kind {
                EphemeralEntryKind::Mirror => {
                    mirrors_bytes = mirrors_bytes.saturating_add(entry.size_bytes)
                }
                EphemeralEntryKind::Worktree => {
                    worktrees_bytes = worktrees_bytes.saturating_add(entry.size_bytes)
                }
                EphemeralEntryKind::Cache => {
                    caches_bytes = caches_bytes.saturating_add(entry.size_bytes)
                }
                EphemeralEntryKind::Artifact => {
                    artifacts_bytes = artifacts_bytes.saturating_add(entry.size_bytes)
                }
            }
            match entry.state {
                WorkspaceLifecycleState::Pinned => {
                    pinned_count += 1;
                    if entry.kind != EphemeralEntryKind::Mirror {
                        let slot = pinned_disk_by_task.entry(entry.id.as_str()).or_insert(0);
                        *slot = slot.saturating_add(entry.size_bytes);
                    }
                }
                WorkspaceLifecycleState::WarmCache => warm_cache_count += 1,
            }
        }

        let total_used_bytes = mirrors_bytes
            .saturating_add(worktrees_bytes)
            .saturating_add(caches_bytes)
            .saturating_add(artifacts_bytes);

        let mut reserved_bytes = 0u64;
        let mut unmaterialized_reserved = 0u64;
        for (task_id, info) in &state.pinned_tasks {
            reserved_bytes = reserved_bytes.saturating_add(info.reserved_bytes);
            let task_disk = pinned_disk_by_task.get(task_id.as_str()).copied().unwrap_or(0);
            unmaterialized_reserved = unmaterialized_reserved
                .saturating_add(info.reserved_bytes.saturating_sub(task_disk));
        }

        let effective_used = total_used_bytes.saturating_add(unmaterialized_reserved);
        let host_free_bytes = (self.host_free_provider)(&self.base_dir)?;
        let budget_rem = self
            .policy
            .total_budget_bytes
            .saturating_sub(effective_used);
        let host_rem = host_free_bytes.saturating_sub(self.policy.host_free_floor_bytes);
        let remaining_budget_bytes = budget_rem.min(host_rem);

        Ok(DiskBudgetSnapshot {
            base_dir: self.base_dir.clone(),
            policy: self.policy,
            total_used_bytes,
            mirrors_bytes,
            worktrees_bytes,
            caches_bytes,
            artifacts_bytes,
            reserved_bytes,
            remaining_budget_bytes,
            host_free_bytes,
            host_free_floor_bytes: self.policy.host_free_floor_bytes,
            host_free_redline_bytes: self.policy.host_free_redline_bytes(),
            pinned_count,
            warm_cache_count,
            entries,
        })
    }

    fn run_gc_locked(
        &self,
        state: &mut ManagerState,
        now: DateTime<Utc>,
        target_bytes_override: Option<u64>,
    ) -> Result<GcReport, FederationError> {
        let mut entries = self.scan_entries_locked(state)?;
        let bytes_before: u64 = entries.iter().map(|e| e.size_bytes).sum();
        let target_bytes = target_bytes_override.unwrap_or_else(|| self.policy.gc_target_bytes());
        let mut current_bytes = bytes_before;
        let mut evicted = Vec::new();
        let mut evicted_keys: BTreeSet<(EphemeralEntryKind, String)> = BTreeSet::new();

        // Phase 1A: TTL-expire warm task entries (Cache, Artifact, Worktree) first.
        let warm_ttl_secs = self.policy.warm_cache_ttl_secs as i64;
        for entry in &entries {
            if entry.state == WorkspaceLifecycleState::Pinned
                || entry.kind == EphemeralEntryKind::Mirror
            {
                continue;
            }
            let age_secs = now
                .signed_duration_since(entry.last_accessed_at)
                .num_seconds();
            if age_secs >= warm_ttl_secs {
                safe_remove_ephemeral_dir(
                    &self.base_dir,
                    entry.kind.subdir_name(),
                    &entry.path,
                    &state.primary_repos,
                )?;
                if entry.kind == EphemeralEntryKind::Worktree {
                    if let Some(ref ph) = entry.project_hash {
                        let mirror_dir = self.base_dir.join(SUBDIR_MIRRORS).join(format!("{ph}.git"));
                        prune_mirror_worktrees_sync(&mirror_dir);
                    }
                }
                state.metadata.remove(entry.kind, &entry.id);
                current_bytes = current_bytes.saturating_sub(entry.size_bytes);
                evicted_keys.insert((entry.kind, entry.id.clone()));
                evicted.push(GcEvictedEntry {
                    id: entry.id.clone(),
                    kind: entry.kind,
                    path: entry.path.clone(),
                    freed_bytes: entry.size_bytes,
                    reason: GcEvictionReason::TtlExpired,
                });
            }
        }

        // Phase 1B: TTL-expire unpinned mirrors that have no live worktrees left referencing them.
        let mirror_ttl_secs = self.policy.mirror_ttl_secs as i64;
        let live_worktree_mirrors: BTreeSet<String> = entries
            .iter()
            .filter(|e| {
                e.kind == EphemeralEntryKind::Worktree
                    && !evicted_keys.contains(&(e.kind, e.id.clone()))
            })
            .filter_map(|e| e.project_hash.clone())
            .collect();

        for entry in &entries {
            if entry.state == WorkspaceLifecycleState::Pinned
                || entry.kind != EphemeralEntryKind::Mirror
            {
                continue;
            }
            if live_worktree_mirrors.contains(&entry.id) {
                continue;
            }
            let age_secs = now
                .signed_duration_since(entry.last_accessed_at)
                .num_seconds();
            if age_secs >= mirror_ttl_secs {
                safe_remove_ephemeral_dir(
                    &self.base_dir,
                    SUBDIR_MIRRORS,
                    &entry.path,
                    &state.primary_repos,
                )?;
                state.metadata.remove(EphemeralEntryKind::Mirror, &entry.id);
                current_bytes = current_bytes.saturating_sub(entry.size_bytes);
                evicted_keys.insert((entry.kind, entry.id.clone()));
                evicted.push(GcEvictedEntry {
                    id: entry.id.clone(),
                    kind: entry.kind,
                    path: entry.path.clone(),
                    freed_bytes: entry.size_bytes,
                    reason: GcEvictionReason::TtlExpired,
                });
            }
        }

        // Phase 2: LRU budget-pressure eviction until `current_bytes <= target_bytes`.
        // Evict non-mirror WarmCache entries first (strictly oldest `last_accessed_at` first),
        // then unreferenced unpinned mirrors in LRU order if still above target.
        if current_bytes > target_bytes {
            let mut non_mirror_candidates: Vec<EphemeralEntryStatus> = entries
                .iter()
                .filter(|e| {
                    e.state == WorkspaceLifecycleState::WarmCache
                        && e.kind != EphemeralEntryKind::Mirror
                        && !evicted_keys.contains(&(e.kind, e.id.clone()))
                })
                .cloned()
                .collect();

            non_mirror_candidates.sort_by(|a, b| {
                a.last_accessed_at
                    .cmp(&b.last_accessed_at)
                    .then_with(|| a.id.cmp(&b.id))
                    .then_with(|| a.kind.cmp(&b.kind))
            });

            for candidate in non_mirror_candidates {
                if current_bytes <= target_bytes {
                    break;
                }
                safe_remove_ephemeral_dir(
                    &self.base_dir,
                    candidate.kind.subdir_name(),
                    &candidate.path,
                    &state.primary_repos,
                )?;
                if candidate.kind == EphemeralEntryKind::Worktree {
                    if let Some(ref ph) = candidate.project_hash {
                        let mirror_dir = self.base_dir.join(SUBDIR_MIRRORS).join(format!("{ph}.git"));
                        prune_mirror_worktrees_sync(&mirror_dir);
                    }
                }
                state.metadata.remove(candidate.kind, &candidate.id);
                current_bytes = current_bytes.saturating_sub(candidate.size_bytes);
                evicted_keys.insert((candidate.kind, candidate.id.clone()));
                evicted.push(GcEvictedEntry {
                    id: candidate.id,
                    kind: candidate.kind,
                    path: candidate.path,
                    freed_bytes: candidate.size_bytes,
                    reason: GcEvictionReason::LruBudgetPressure,
                });
            }
        }

        if current_bytes > target_bytes {
            let still_live_worktree_mirrors: BTreeSet<String> = entries
                .iter()
                .filter(|e| {
                    e.kind == EphemeralEntryKind::Worktree
                        && !evicted_keys.contains(&(e.kind, e.id.clone()))
                })
                .filter_map(|e| e.project_hash.clone())
                .collect();

            let mut mirror_candidates: Vec<EphemeralEntryStatus> = entries
                .iter()
                .filter(|e| {
                    e.state == WorkspaceLifecycleState::WarmCache
                        && e.kind == EphemeralEntryKind::Mirror
                        && !evicted_keys.contains(&(e.kind, e.id.clone()))
                        && !still_live_worktree_mirrors.contains(&e.id)
                })
                .cloned()
                .collect();

            mirror_candidates.sort_by(|a, b| {
                a.last_accessed_at
                    .cmp(&b.last_accessed_at)
                    .then_with(|| a.id.cmp(&b.id))
            });

            for candidate in mirror_candidates {
                if current_bytes <= target_bytes {
                    break;
                }
                safe_remove_ephemeral_dir(
                    &self.base_dir,
                    SUBDIR_MIRRORS,
                    &candidate.path,
                    &state.primary_repos,
                )?;
                state.metadata.remove(EphemeralEntryKind::Mirror, &candidate.id);
                current_bytes = current_bytes.saturating_sub(candidate.size_bytes);
                evicted_keys.insert((candidate.kind, candidate.id.clone()));
                evicted.push(GcEvictedEntry {
                    id: candidate.id,
                    kind: candidate.kind,
                    path: candidate.path,
                    freed_bytes: candidate.size_bytes,
                    reason: GcEvictionReason::LruBudgetPressure,
                });
            }
        }

        // Re-scan to report exact post-GC occupancy and counts.
        entries = self.scan_entries_locked(state)?;
        let bytes_after: u64 = entries.iter().map(|e| e.size_bytes).sum();
        let pinned_preserved = entries
            .iter()
            .filter(|e| e.state == WorkspaceLifecycleState::Pinned)
            .count();
        let remaining_warm_entries = entries
            .iter()
            .filter(|e| e.state == WorkspaceLifecycleState::WarmCache)
            .count();
        let freed_bytes = evicted
            .iter()
            .fold(0u64, |acc, item| acc.saturating_add(item.freed_bytes));

        persist_metadata(&self.base_dir, &state.metadata)?;

        Ok(GcReport {
            bytes_before,
            bytes_after,
            freed_bytes,
            target_bytes,
            evicted,
            pinned_preserved,
            remaining_warm_entries,
        })
    }
}

// ============================================================================
// Git Bare Mirror & Isolated Worktree Helpers
// ============================================================================

async fn sync_bare_mirror(
    mirror_path: &Path,
    source_repo: &str,
    extra_ref: Option<&str>,
) -> Result<(), FederationError> {
    if !mirror_path.join("HEAD").exists() {
        if mirror_path.exists() {
            fs::remove_dir_all(mirror_path)?;
        }
        if let Some(parent) = mirror_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mirror_str = mirror_path.to_string_lossy().into_owned();
        git_checked(&[
            "clone",
            "--bare",
            "--no-hardlinks",
            "--quiet",
            source_repo,
            &mirror_str,
        ])
        .await?;
    } else {
        let mirror_str = mirror_path.to_string_lossy().into_owned();
        git_checked(&[
            "--git-dir",
            &mirror_str,
            "fetch",
            "--quiet",
            "--prune",
            source_repo,
            "+refs/heads/*:refs/heads/*",
            "+refs/tags/*:refs/tags/*",
        ])
        .await?;
    }

    if let Some(git_ref) = extra_ref {
        if git_ref.starts_with("refs/") {
            let mirror_str = mirror_path.to_string_lossy().into_owned();
            let spec = format!("+{git_ref}:{git_ref}");
            git_checked(&["--git-dir", &mirror_str, "fetch", "--quiet", source_repo, &spec])
                .await?;
        }
    }

    Ok(())
}

async fn checkout_isolated_worktree(
    mirror_path: &Path,
    worktree_path: &Path,
    git_ref: &str,
) -> Result<String, FederationError> {
    let mirror_str = mirror_path.to_string_lossy().into_owned();
    let wt_str = worktree_path.to_string_lossy().into_owned();

    if worktree_path.exists() {
        let _ = git_raw(&["--git-dir", &mirror_str, "worktree", "remove", "--force", &wt_str]).await;
        if worktree_path.exists() {
            fs::remove_dir_all(worktree_path)?;
        }
    }
    let _ = git_raw(&["--git-dir", &mirror_str, "worktree", "prune"]).await;

    if let Some(parent) = worktree_path.parent() {
        fs::create_dir_all(parent)?;
    }

    git_checked(&[
        "--git-dir",
        &mirror_str,
        "worktree",
        "add",
        "--detach",
        "--quiet",
        &wt_str,
        git_ref,
    ])
    .await?;

    git_checked(&["-C", &wt_str, "rev-parse", "HEAD"]).await
}

fn prune_mirror_worktrees_sync(mirror_path: &Path) {
    if !mirror_path.join("HEAD").exists() {
        return;
    }
    let _ = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(mirror_path)
        .args(["worktree", "prune"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

async fn git_raw(args: &[&str]) -> Result<std::process::Output, FederationError> {
    let output = Command::new("git")
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await?;
    Ok(output)
}

async fn git_checked(args: &[&str]) -> Result<String, FederationError> {
    let output = git_raw(args).await?;
    if !output.status.success() {
        return Err(FederationError::GitCommandFailed {
            command: format!("git {}", args.join(" ")),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

// ============================================================================
// Process-Tree Termination & Bounded Stream Readers
// ============================================================================

#[cfg(unix)]
async fn terminate_process_tree(child: &mut tokio::process::Child, saved_pid: Option<u32>) {
    if let Some(pid) = saved_pid {
        if let Ok(pgid) = i32::try_from(pid) {
            if pgid > 0 {
                // SAFETY: Child was spawned with `process_group(0)`, so `pgid` is its dedicated
                // process group ID containing the child and all its descendants.
                unsafe {
                    libc::killpg(pgid, libc::SIGTERM);
                }
            }
        }
    }

    let _ = tokio::time::timeout(Duration::from_millis(60), child.wait()).await;

    if let Some(pid) = saved_pid {
        if let Ok(pgid) = i32::try_from(pid) {
            if pgid > 0 {
                // SAFETY: Escalate to SIGKILL for the entire process group to kill any stubborn
                // or detached grandchild processes still writing to `caches/<task_id>`.
                unsafe {
                    libc::killpg(pgid, libc::SIGKILL);
                }
            }
        }
    }

    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_millis(500), child.wait()).await;
}

#[cfg(windows)]
async fn terminate_process_tree(child: &mut tokio::process::Child, saved_pid: Option<u32>) {
    if let Some(pid) = saved_pid {
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
    let _ = child.kill().await;
    let _ = tokio::time::timeout(Duration::from_millis(500), child.wait()).await;
}

async fn read_bounded<R: AsyncRead + Unpin>(mut reader: R, max_bytes: usize) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 8192];

    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                if out.len() < max_bytes {
                    let remaining = max_bytes - out.len();
                    let take = remaining.min(n);
                    out.extend_from_slice(&buf[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }

    (out, truncated)
}

async fn collect_output_reader(
    handle: Option<tokio::task::JoinHandle<(Vec<u8>, bool)>>,
) -> (Vec<u8>, bool) {
    match handle {
        Some(h) => match tokio::time::timeout(Duration::from_secs(2), h).await {
            Ok(Ok(res)) => res,
            _ => (Vec::new(), false),
        },
        None => (Vec::new(), false),
    }
}

async fn abort_output_readers(
    stdout: Option<tokio::task::JoinHandle<(Vec<u8>, bool)>>,
    stderr: Option<tokio::task::JoinHandle<(Vec<u8>, bool)>>,
) {
    for handle in [stdout, stderr].into_iter().flatten() {
        handle.abort();
        let _ = handle.await;
    }
}

async fn wait_optional_timeout(timeout_ms: Option<u64>) -> u64 {
    match timeout_ms {
        Some(ms) => {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            ms
        }
        None => std::future::pending().await,
    }
}

async fn wait_optional_cancel(cancel: Option<&CancelToken>) {
    match cancel {
        Some(token) => token.cancelled().await,
        None => std::future::pending().await,
    }
}

// ============================================================================
// Filesystem Safety, Disk Accounting & OS Free-Space Syscalls
// ============================================================================

fn validate_entry_id(raw: &str) -> Result<(), FederationError> {
    if raw.is_empty()
        || raw.starts_with('.')
        || raw == "."
        || raw == ".."
        || raw.contains('/')
        || raw.contains('\\')
        || raw.contains('\0')
        || raw.contains("..")
    {
        return Err(FederationError::InvalidRequest(format!(
            "invalid ephemeral entry id `{raw}`"
        )));
    }
    Ok(())
}

/// Iteratively computes the recursive size of `root` in bytes without following symlinks.
///
/// Tolerates transient `NotFound` errors caused by concurrent build processes deleting temporary files.
pub fn dir_size_bytes(root: &Path) -> Result<u64, FederationError> {
    let meta = match fs::symlink_metadata(root) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(FederationError::Io(e)),
    };
    if meta.file_type().is_symlink() {
        return Ok(0);
    }
    if meta.is_file() {
        return Ok(meta.len());
    }

    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(FederationError::Io(e)),
        };
        for entry in entries {
            let entry = match entry {
                Ok(e) => e,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(FederationError::Io(e)),
            };
            let path = entry.path();
            let entry_meta = match fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(FederationError::Io(e)),
            };
            if entry_meta.file_type().is_symlink() {
                continue;
            }
            if entry_meta.is_file() {
                total = total.saturating_add(entry_meta.len());
            } else if entry_meta.is_dir() {
                stack.push(path);
            }
        }
    }
    Ok(total)
}

fn safe_remove_ephemeral_dir(
    base_dir: &Path,
    expected_subdir: &str,
    target: &Path,
    primary_repos: &BTreeSet<PathBuf>,
) -> Result<(), FederationError> {
    let expected_parent = base_dir.join(expected_subdir);
    if target.parent() != Some(expected_parent.as_path()) {
        return Err(FederationError::PrimaryPathViolation {
            path: target.display().to_string(),
        });
    }

    let meta = match fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(FederationError::Io(e)),
    };
    if meta.file_type().is_symlink() {
        return Err(FederationError::PrimaryPathViolation {
            path: target.display().to_string(),
        });
    }

    let canonical_target = target.canonicalize().unwrap_or_else(|_| target.to_path_buf());
    for primary in primary_repos {
        if canonical_target == *primary
            || canonical_target.starts_with(primary)
            || primary.starts_with(&canonical_target)
        {
            return Err(FederationError::PrimaryPathViolation {
                path: target.display().to_string(),
            });
        }
    }

    match fs::remove_dir_all(target) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(FederationError::Io(e)),
    }
}

fn load_metadata(base_dir: &Path) -> PersistedMetadata {
    let path = base_dir.join(METADATA_FILE_NAME);
    let Ok(bytes) = fs::read(path) else {
        return PersistedMetadata::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn persist_metadata(base_dir: &Path, metadata: &PersistedMetadata) -> Result<(), FederationError> {
    let path = base_dir.join(METADATA_FILE_NAME);
    let bytes = serde_json::to_vec_pretty(metadata)?;
    atomic_write_file(&path, &bytes).map_err(|e| match e {
        crate::error::SyncError::Io(io_err) => FederationError::Io(io_err),
        other => FederationError::Io(std::io::Error::other(other.to_string())),
    })
}

#[cfg(unix)]
fn default_host_free_bytes(path: &Path) -> Result<u64, FederationError> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
        FederationError::InvalidRequest(format!("path contains interior NUL: {}", path.display()))
    })?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is a valid NUL-terminated string and `stat` is a valid out-pointer.
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if rc != 0 {
        return Err(FederationError::Io(std::io::Error::last_os_error()));
    }

    #[allow(clippy::unnecessary_cast)]
    let block_size = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    #[allow(clippy::unnecessary_cast)]
    let avail_blocks = stat.f_bavail as u64;
    Ok(avail_blocks.saturating_mul(block_size))
}

#[cfg(windows)]
fn default_host_free_bytes(path: &Path) -> Result<u64, FederationError> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            lpDirectoryName: *const u16,
            lpFreeBytesAvailableToCaller: *mut u64,
            lpTotalNumberOfBytes: *mut u64,
            lpTotalNumberOfFreeBytes: *mut u64,
        ) -> i32;
    }

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_avail = 0u64;
    let mut total_bytes = 0u64;
    let mut total_free = 0u64;
    // SAFETY: `wide` is NUL-terminated UTF-16 and all out pointers reference stack locals.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_avail,
            &mut total_bytes,
            &mut total_free,
        )
    };
    if ok == 0 {
        return Err(FederationError::Io(std::io::Error::last_os_error()));
    }
    Ok(free_avail)
}

#[cfg(not(any(unix, windows)))]
fn default_host_free_bytes(_path: &Path) -> Result<u64, FederationError> {
    Ok(u64::MAX)
}
