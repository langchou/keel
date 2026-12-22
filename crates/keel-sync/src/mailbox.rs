use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::{Mutex, RwLock};

use crate::crypto::{EncryptedBlob, EncryptedEventBatch};
use crate::error::SyncError;
use crate::event::{atomic_write_file, BlobHash, NodeId, VectorFrontier};
use crate::lease::{
    sanitize_ref_component, validate_cas_transition, LeaseCasOutcome, LeaseCasRequest,
    SingleWriterLease,
};

/// Architectural tier of a `SyncMailbox` backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailboxTier {
    Tier0InMemory,
    Tier1Folder,
    Tier1GitRef,
    Tier2Hub,
}

/// Capabilities advertised by a `SyncMailbox` implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxCapabilities {
    pub tier: MailboxTier,
    /// `true` for linearizable CAS backends (Git `force-with-lease`, S3 `If-Match`, in-memory);
    /// `false` for eventually consistent synced folders (iCloud/Dropbox/WebDAV).
    pub atomic_cas_lease: bool,
    pub supports_blobs: bool,
}

/// Receipt returned after successfully pushing an `EncryptedEventBatch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushReceipt {
    pub batch_id: String,
    pub origin_node_id: NodeId,
    pub seq_start: u64,
    pub seq_end: u64,
}

/// Pluggable, zero-knowledge synchronization mailbox abstraction.
///
/// Implementations store and relay ONLY encrypted `EncryptedEventBatch` / `EncryptedBlob`
/// envelopes and lease coordination records — never plaintext prompts or source code.
#[async_trait]
pub trait SyncMailbox: Send + Sync {
    fn id(&self) -> &str;
    fn capabilities(&self) -> MailboxCapabilities;

    async fn push_events(&self, batch: EncryptedEventBatch) -> Result<PushReceipt, SyncError>;
    async fn pull_events(
        &self,
        frontier: &VectorFrontier,
        limit: usize,
    ) -> Result<Vec<EncryptedEventBatch>, SyncError>;
    async fn put_blob(&self, blob: EncryptedBlob) -> Result<(), SyncError>;
    async fn get_blob(&self, hash: &BlobHash) -> Result<Option<EncryptedBlob>, SyncError>;
    async fn cas_lease(&self, req: LeaseCasRequest) -> Result<LeaseCasOutcome, SyncError>;
    async fn read_lease(&self, thread_id: &str) -> Result<Option<SingleWriterLease>, SyncError>;
}

// ============================================================================
// 1. InMemoryMailbox (Test / Tier 0)
// ============================================================================

#[derive(Default)]
struct InMemoryState {
    batches: BTreeMap<String, EncryptedEventBatch>,
    blobs: HashMap<BlobHash, EncryptedBlob>,
    leases: HashMap<String, SingleWriterLease>,
}

/// Tier 0 in-memory `SyncMailbox` for fast deterministic unit/integration testing and P2P relays.
pub struct InMemoryMailbox {
    id: String,
    state: RwLock<InMemoryState>,
}

impl InMemoryMailbox {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            state: RwLock::new(InMemoryState::default()),
        }
    }
}

#[async_trait]
impl SyncMailbox for InMemoryMailbox {
    fn id(&self) -> &str {
        &self.id
    }

    fn capabilities(&self) -> MailboxCapabilities {
        MailboxCapabilities {
            tier: MailboxTier::Tier0InMemory,
            atomic_cas_lease: true,
            supports_blobs: true,
        }
    }

    async fn push_events(&self, batch: EncryptedEventBatch) -> Result<PushReceipt, SyncError> {
        batch.verify_integrity()?;
        let receipt = PushReceipt {
            batch_id: batch.batch_id.clone(),
            origin_node_id: batch.origin_node_id.clone(),
            seq_start: batch.seq_start,
            seq_end: batch.seq_end,
        };
        let mut guard = self.state.write().await;
        guard
            .batches
            .entry(batch.batch_id.clone())
            .or_insert(batch);
        Ok(receipt)
    }

    async fn pull_events(
        &self,
        frontier: &VectorFrontier,
        limit: usize,
    ) -> Result<Vec<EncryptedEventBatch>, SyncError> {
        let guard = self.state.read().await;
        let mut results: Vec<EncryptedEventBatch> = guard
            .batches
            .values()
            .filter(|b| b.seq_end > frontier.seq_for(&b.origin_node_id))
            .cloned()
            .collect();
        sort_and_limit_batches(&mut results, limit);
        Ok(results)
    }

    async fn put_blob(&self, blob: EncryptedBlob) -> Result<(), SyncError> {
        let mut guard = self.state.write().await;
        guard.blobs.entry(blob.blob_hash).or_insert(blob);
        Ok(())
    }

    async fn get_blob(&self, hash: &BlobHash) -> Result<Option<EncryptedBlob>, SyncError> {
        let guard = self.state.read().await;
        Ok(guard.blobs.get(hash).cloned())
    }

    async fn cas_lease(&self, req: LeaseCasRequest) -> Result<LeaseCasOutcome, SyncError> {
        let mut guard = self.state.write().await;
        let current = guard.leases.get(&req.thread_id);
        if let Err(reason) = validate_cas_transition(current, &req) {
            return Ok(LeaseCasOutcome::Conflict {
                current: current.cloned(),
                reason,
            });
        }
        let accepted = req.proposed.clone();
        guard.leases.insert(req.thread_id, accepted.clone());
        Ok(LeaseCasOutcome::Accepted { lease: accepted })
    }

    async fn read_lease(&self, thread_id: &str) -> Result<Option<SingleWriterLease>, SyncError> {
        let guard = self.state.read().await;
        Ok(guard.leases.get(thread_id).cloned())
    }
}

// ============================================================================
// 2. FolderMailbox (Tier 1 Encrypted Local / iCloud / Dropbox / WebDAV Folder)
// ============================================================================

/// Tier 1 folder-backed `SyncMailbox` using immutable write-once files and atomic renames
/// so synced cloud directories (iCloud Drive / Dropbox / WebDAV) never suffer in-place corruption.
///
/// Honestly advertises `atomic_cas_lease = false` and stores immutable lease `.claim.json` files
/// with deterministic conflict resolution.
pub struct FolderMailbox {
    id: String,
    root: PathBuf,
    lease_lock: Mutex<()>,
}

impl FolderMailbox {
    pub fn open(id: impl Into<String>, root: impl AsRef<Path>) -> Result<Self, SyncError> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(root.join("events"))?;
        fs::create_dir_all(root.join("blobs"))?;
        fs::create_dir_all(root.join("leases"))?;
        Ok(Self {
            id: id.into(),
            root,
            lease_lock: Mutex::new(()),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Reads all immutable `.claim.json` lease records recorded for `thread_id` (useful for
    /// detecting offline split-brain claims synced via cloud folders).
    pub fn read_all_lease_claims(&self, thread_id: &str) -> Result<Vec<SingleWriterLease>, SyncError> {
        let dir = self
            .root
            .join("leases")
            .join(sanitize_ref_component(thread_id));
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut claims = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".claim.json") {
                continue;
            }
            let bytes = fs::read(&path)?;
            let lease: SingleWriterLease = serde_json::from_slice(&bytes)?;
            claims.push(lease);
        }
        Ok(claims)
    }

    fn select_winning_claim(claims: Vec<SingleWriterLease>) -> Option<SingleWriterLease> {
        claims.into_iter().max_by(|a, b| {
            a.lease_epoch
                .cmp(&b.lease_epoch)
                .then_with(|| a.holder_node_id.cmp(&b.holder_node_id))
                .then_with(|| a.released.cmp(&b.released))
                .then_with(|| a.updated_at.cmp(&b.updated_at))
        })
    }
}

#[async_trait]
impl SyncMailbox for FolderMailbox {
    fn id(&self) -> &str {
        &self.id
    }

    fn capabilities(&self) -> MailboxCapabilities {
        MailboxCapabilities {
            tier: MailboxTier::Tier1Folder,
            atomic_cas_lease: false,
            supports_blobs: true,
        }
    }

    async fn push_events(&self, batch: EncryptedEventBatch) -> Result<PushReceipt, SyncError> {
        batch.verify_integrity()?;
        let node_dir = self
            .root
            .join("events")
            .join(sanitize_ref_component(batch.origin_node_id.as_str()));
        fs::create_dir_all(&node_dir)?;

        let hash_prefix = &batch.batch_blake3.to_hex()[..16];
        let file_name = format!(
            "{:020}-{:020}-{}.kenc.json",
            batch.seq_start, batch.seq_end, hash_prefix
        );
        let file_path = node_dir.join(file_name);
        if !file_path.exists() {
            let encoded = serde_json::to_vec(&batch)?;
            atomic_write_file(&file_path, &encoded)?;
        }

        Ok(PushReceipt {
            batch_id: batch.batch_id,
            origin_node_id: batch.origin_node_id,
            seq_start: batch.seq_start,
            seq_end: batch.seq_end,
        })
    }

    async fn pull_events(
        &self,
        frontier: &VectorFrontier,
        limit: usize,
    ) -> Result<Vec<EncryptedEventBatch>, SyncError> {
        let events_root = self.root.join("events");
        if !events_root.exists() {
            return Ok(Vec::new());
        }

        let mut dedup: BTreeMap<String, EncryptedEventBatch> = BTreeMap::new();
        for node_entry in fs::read_dir(&events_root)? {
            let node_entry = node_entry?;
            let node_path = node_entry.path();
            if !node_path.is_dir() {
                continue;
            }
            for seg_entry in fs::read_dir(&node_path)? {
                let seg_entry = seg_entry?;
                let seg_path = seg_entry.path();
                if !seg_path.is_file() {
                    continue;
                }
                let Some(name) = seg_path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !name.ends_with(".kenc.json") {
                    continue;
                }
                let raw = fs::read(&seg_path)?;
                let batch: EncryptedEventBatch = serde_json::from_slice(&raw)?;
                batch.verify_integrity()?;
                if batch.seq_end > frontier.seq_for(&batch.origin_node_id) {
                    dedup.entry(batch.batch_id.clone()).or_insert(batch);
                }
            }
        }

        let mut results: Vec<EncryptedEventBatch> = dedup.into_values().collect();
        sort_and_limit_batches(&mut results, limit);
        Ok(results)
    }

    async fn put_blob(&self, blob: EncryptedBlob) -> Result<(), SyncError> {
        let hex_hash = blob.blob_hash.to_hex();
        let path = self
            .root
            .join("blobs")
            .join(&hex_hash[0..2])
            .join(format!("{hex_hash}.kenc.json"));
        if !path.exists() {
            let bytes = serde_json::to_vec(&blob)?;
            atomic_write_file(&path, &bytes)?;
        }
        Ok(())
    }

    async fn get_blob(&self, hash: &BlobHash) -> Result<Option<EncryptedBlob>, SyncError> {
        let hex_hash = hash.to_hex();
        let path = self
            .root
            .join("blobs")
            .join(&hex_hash[0..2])
            .join(format!("{hex_hash}.kenc.json"));
        if !path.exists() {
            return Ok(None);
        }
        let bytes = fs::read(&path)?;
        let blob: EncryptedBlob = serde_json::from_slice(&bytes)?;
        if blob.blob_hash != *hash {
            return Err(SyncError::BlobIntegrityMismatch {
                expected: hash.to_hex(),
                actual: blob.blob_hash.to_hex(),
            });
        }
        Ok(Some(blob))
    }

    async fn cas_lease(&self, req: LeaseCasRequest) -> Result<LeaseCasOutcome, SyncError> {
        let _guard = self.lease_lock.lock().await;
        let current = Self::select_winning_claim(self.read_all_lease_claims(&req.thread_id)?);
        if let Err(reason) = validate_cas_transition(current.as_ref(), &req) {
            return Ok(LeaseCasOutcome::Conflict { current, reason });
        }

        let thread_dir = self
            .root
            .join("leases")
            .join(sanitize_ref_component(&req.thread_id));
        fs::create_dir_all(&thread_dir)?;

        let state_label = if req.proposed.released {
            "released"
        } else {
            "active"
        };
        let claim_name = format!(
            "e{:020}-{}-{}.claim.json",
            req.proposed.lease_epoch,
            sanitize_ref_component(req.proposed.holder_node_id.as_str()),
            state_label
        );
        let claim_path = thread_dir.join(claim_name);
        let bytes = serde_json::to_vec_pretty(&req.proposed)?;
        atomic_write_file(&claim_path, &bytes)?;

        Ok(LeaseCasOutcome::Accepted {
            lease: req.proposed,
        })
    }

    async fn read_lease(&self, thread_id: &str) -> Result<Option<SingleWriterLease>, SyncError> {
        let claims = self.read_all_lease_claims(thread_id)?;
        Ok(Self::select_winning_claim(claims))
    }
}

// ============================================================================
// 3. GitRefMailbox (Tier 1 Zero-VPS Git Hidden Ref Store + force-with-lease CAS)
// ============================================================================

/// Tier 1 zero-VPS Git hidden ref `SyncMailbox`.
///
/// Stores encrypted objects strictly under private hidden refs (never `refs/heads/*`):
/// - `refs/keel/events/<node_id>`: per-node single-writer append-only encrypted batch chain
/// - `refs/keel/leases/<thread_id>`: linearizable atomic CAS via `git push --force-with-lease`
/// - `refs/keel/blobs/<hh>/<hash>`: content-addressed encrypted blobs
pub struct GitRefMailbox {
    id: String,
    remote_url: String,
    local_git_dir: PathBuf,
    op_lock: Mutex<()>,
}

impl GitRefMailbox {
    /// Opens or initializes a local bare staging Git directory pointing at `remote_url`.
    ///
    /// `local_git_dir` MUST be dedicated to the sync mailbox (never the user's code checkout).
    pub async fn open(
        id: impl Into<String>,
        remote_url: impl Into<String>,
        local_git_dir: impl AsRef<Path>,
    ) -> Result<Self, SyncError> {
        let local_git_dir = local_git_dir.as_ref().to_path_buf();
        let remote_url = remote_url.into();
        fs::create_dir_all(&local_git_dir)?;

        let mailbox = Self {
            id: id.into(),
            remote_url: remote_url.clone(),
            local_git_dir,
            op_lock: Mutex::new(()),
        };

        if !mailbox.local_git_dir.join("HEAD").exists() {
            mailbox
                .git_checked(&["init", "--bare", mailbox.local_git_dir.to_string_lossy().as_ref()], None)
                .await?;
        }

        // Ensure remote `origin` points to `remote_url`.
        let get_url = mailbox.git_raw(&["remote", "get-url", "origin"], None).await?;
        if get_url.status.success() {
            let current = String::from_utf8_lossy(&get_url.stdout).trim().to_string();
            if current != remote_url {
                mailbox
                    .git_checked(&["remote", "set-url", "origin", &remote_url], None)
                    .await?;
            }
        } else {
            mailbox
                .git_checked(&["remote", "add", "origin", &remote_url], None)
                .await?;
        }

        Ok(mailbox)
    }

    pub fn remote_url(&self) -> &str {
        &self.remote_url
    }

    pub fn local_git_dir(&self) -> &Path {
        &self.local_git_dir
    }

    pub fn event_ref_name(node_id: &NodeId) -> String {
        format!("refs/keel/events/{}", sanitize_ref_component(node_id.as_str()))
    }

    pub fn lease_ref_name(thread_id: &str) -> String {
        format!("refs/keel/leases/{}", sanitize_ref_component(thread_id))
    }

    pub fn blob_ref_name(hash: &BlobHash) -> String {
        let hex_hash = hash.to_hex();
        format!("refs/keel/blobs/{}/{}", &hex_hash[0..2], hex_hash)
    }

    async fn git_raw(
        &self,
        args: &[&str],
        stdin_bytes: Option<&[u8]>,
    ) -> Result<std::process::Output, SyncError> {
        let mut cmd = Command::new("git");
        cmd.arg("--git-dir").arg(&self.local_git_dir);
        cmd.args(args);
        cmd.env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_COMMON_DIR")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "Keel Sync")
            .env("GIT_AUTHOR_EMAIL", "sync@keel.local")
            .env("GIT_COMMITTER_NAME", "Keel Sync")
            .env("GIT_COMMITTER_EMAIL", "sync@keel.local")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(input) = stdin_bytes {
            cmd.stdin(Stdio::piped());
            let mut child = cmd.spawn()?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(input).await?;
                stdin.shutdown().await?;
            }
            Ok(child.wait_with_output().await?)
        } else {
            cmd.stdin(Stdio::null());
            Ok(cmd.output().await?)
        }
    }

    async fn git_checked(
        &self,
        args: &[&str],
        stdin_bytes: Option<&[u8]>,
    ) -> Result<String, SyncError> {
        let output = self.git_raw(args, stdin_bytes).await?;
        if !output.status.success() {
            return Err(SyncError::GitCommandFailed {
                command: format!("git {}", args.join(" ")),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    async fn ls_remote_refs(&self, pattern: &str) -> Result<Vec<(String, String)>, SyncError> {
        let out = self
            .git_checked(&["ls-remote", "origin", pattern], None)
            .await?;
        let mut refs = Vec::new();
        for line in out.lines() {
            let mut parts = line.split_whitespace();
            if let (Some(oid), Some(ref_name)) = (parts.next(), parts.next()) {
                refs.push((oid.to_string(), ref_name.to_string()));
            }
        }
        Ok(refs)
    }

    async fn ls_remote_single(&self, ref_name: &str) -> Result<Option<String>, SyncError> {
        let refs = self.ls_remote_refs(ref_name).await?;
        Ok(refs
            .into_iter()
            .find(|(_, name)| name == ref_name)
            .map(|(oid, _)| oid))
    }

    async fn create_single_file_commit(
        &self,
        file_name: &str,
        content: &[u8],
        parent_oid: Option<&str>,
        commit_message: &str,
    ) -> Result<String, SyncError> {
        let blob_oid = self
            .git_checked(&["hash-object", "-w", "--stdin"], Some(content))
            .await?;
        let tree_spec = format!("100644 blob {blob_oid}\t{file_name}\n");
        let tree_oid = self
            .git_checked(&["mktree"], Some(tree_spec.as_bytes()))
            .await?;

        let mut commit_args = vec!["commit-tree", tree_oid.as_str()];
        if let Some(parent) = parent_oid {
            commit_args.push("-p");
            commit_args.push(parent);
        }
        commit_args.push("-m");
        commit_args.push(commit_message);

        self.git_checked(&commit_args, None).await
    }

    async fn read_lease_unlocked(
        &self,
        thread_id: &str,
    ) -> Result<Option<(String, SingleWriterLease)>, SyncError> {
        let ref_name = Self::lease_ref_name(thread_id);
        let Some(remote_oid) = self.ls_remote_single(&ref_name).await? else {
            return Ok(None);
        };
        let fetch_spec = format!("+{ref_name}:{ref_name}");
        self.git_checked(&["fetch", "--quiet", "origin", &fetch_spec], None)
            .await?;
        let show_spec = format!("{remote_oid}:lease.json");
        let raw_json = self.git_checked(&["show", &show_spec], None).await?;
        let lease: SingleWriterLease = serde_json::from_str(&raw_json)?;
        Ok(Some((remote_oid, lease)))
    }
}

#[async_trait]
impl SyncMailbox for GitRefMailbox {
    fn id(&self) -> &str {
        &self.id
    }

    fn capabilities(&self) -> MailboxCapabilities {
        MailboxCapabilities {
            tier: MailboxTier::Tier1GitRef,
            atomic_cas_lease: true,
            supports_blobs: true,
        }
    }

    async fn push_events(&self, batch: EncryptedEventBatch) -> Result<PushReceipt, SyncError> {
        batch.verify_integrity()?;
        let _guard = self.op_lock.lock().await;

        let ref_name = Self::event_ref_name(&batch.origin_node_id);
        let remote_oid = self.ls_remote_single(&ref_name).await?;

        if let Some(ref oid) = remote_oid {
            let fetch_spec = format!("+{ref_name}:{ref_name}");
            self.git_checked(&["fetch", "--quiet", "origin", &fetch_spec], None)
                .await?;
            // Idempotency check: skip creating duplicate commit if this batch_id is already on chain.
            let log_out = self
                .git_checked(&["log", "--format=%s", oid.as_str()], None)
                .await?;
            let needle = format!("batch_id={}", batch.batch_id);
            if log_out.lines().any(|line| line.contains(&needle)) {
                return Ok(PushReceipt {
                    batch_id: batch.batch_id,
                    origin_node_id: batch.origin_node_id,
                    seq_start: batch.seq_start,
                    seq_end: batch.seq_end,
                });
            }
        }

        let payload_bytes = serde_json::to_vec(&batch)?;
        let commit_msg = format!(
            "keel-events seq={}..{} batch_id={}",
            batch.seq_start, batch.seq_end, batch.batch_id
        );
        let commit_oid = self
            .create_single_file_commit(
                "batch.kenc.json",
                &payload_bytes,
                remote_oid.as_deref(),
                &commit_msg,
            )
            .await?;

        let push_spec = format!("{commit_oid}:{ref_name}");
        self.git_checked(&["push", "--quiet", "origin", &push_spec], None)
            .await?;
        self.git_checked(&["update-ref", &ref_name, &commit_oid], None)
            .await?;

        Ok(PushReceipt {
            batch_id: batch.batch_id,
            origin_node_id: batch.origin_node_id,
            seq_start: batch.seq_start,
            seq_end: batch.seq_end,
        })
    }

    async fn pull_events(
        &self,
        frontier: &VectorFrontier,
        limit: usize,
    ) -> Result<Vec<EncryptedEventBatch>, SyncError> {
        let _guard = self.op_lock.lock().await;

        let remote_refs = self.ls_remote_refs("refs/keel/events/*").await?;
        if remote_refs.is_empty() {
            return Ok(Vec::new());
        }

        self.git_checked(
            &[
                "fetch",
                "--quiet",
                "origin",
                "+refs/keel/events/*:refs/keel/events/*",
            ],
            None,
        )
        .await?;

        let mut dedup: BTreeMap<String, EncryptedEventBatch> = BTreeMap::new();
        for (tip_oid, _ref_name) in remote_refs {
            let commits_out = self
                .git_checked(&["rev-list", "--reverse", tip_oid.as_str()], None)
                .await?;
            for commit_oid in commits_out.lines().map(str::trim).filter(|s| !s.is_empty()) {
                let spec = format!("{commit_oid}:batch.kenc.json");
                let raw = self.git_checked(&["show", &spec], None).await?;
                let batch: EncryptedEventBatch = serde_json::from_str(&raw)?;
                batch.verify_integrity()?;
                if batch.seq_end > frontier.seq_for(&batch.origin_node_id) {
                    dedup.entry(batch.batch_id.clone()).or_insert(batch);
                }
            }
        }

        let mut results: Vec<EncryptedEventBatch> = dedup.into_values().collect();
        sort_and_limit_batches(&mut results, limit);
        Ok(results)
    }

    async fn put_blob(&self, blob: EncryptedBlob) -> Result<(), SyncError> {
        let _guard = self.op_lock.lock().await;
        let ref_name = Self::blob_ref_name(&blob.blob_hash);
        if self.ls_remote_single(&ref_name).await?.is_some() {
            return Ok(());
        }

        let payload_bytes = serde_json::to_vec(&blob)?;
        let commit_msg = format!("keel-blob {}", blob.blob_hash);
        let commit_oid = self
            .create_single_file_commit("blob.kenc.json", &payload_bytes, None, &commit_msg)
            .await?;

        let push_spec = format!("{commit_oid}:{ref_name}");
        self.git_checked(&["push", "--quiet", "origin", &push_spec], None)
            .await?;
        self.git_checked(&["update-ref", &ref_name, &commit_oid], None)
            .await?;
        Ok(())
    }

    async fn get_blob(&self, hash: &BlobHash) -> Result<Option<EncryptedBlob>, SyncError> {
        let _guard = self.op_lock.lock().await;
        let ref_name = Self::blob_ref_name(hash);
        let Some(remote_oid) = self.ls_remote_single(&ref_name).await? else {
            return Ok(None);
        };
        let fetch_spec = format!("+{ref_name}:{ref_name}");
        self.git_checked(&["fetch", "--quiet", "origin", &fetch_spec], None)
            .await?;
        let spec = format!("{remote_oid}:blob.kenc.json");
        let raw = self.git_checked(&["show", &spec], None).await?;
        let blob: EncryptedBlob = serde_json::from_str(&raw)?;
        if blob.blob_hash != *hash {
            return Err(SyncError::BlobIntegrityMismatch {
                expected: hash.to_hex(),
                actual: blob.blob_hash.to_hex(),
            });
        }
        Ok(Some(blob))
    }

    async fn cas_lease(&self, req: LeaseCasRequest) -> Result<LeaseCasOutcome, SyncError> {
        let _guard = self.op_lock.lock().await;
        let ref_name = Self::lease_ref_name(&req.thread_id);
        let existing = self.read_lease_unlocked(&req.thread_id).await?;
        let (old_oid, current_lease) = match existing {
            Some((oid, lease)) => (Some(oid), Some(lease)),
            None => (None, None),
        };

        if let Err(reason) = validate_cas_transition(current_lease.as_ref(), &req) {
            return Ok(LeaseCasOutcome::Conflict {
                current: current_lease,
                reason,
            });
        }

        let payload_bytes = serde_json::to_vec_pretty(&req.proposed)?;
        let commit_msg = format!(
            "keel-lease thread={} epoch={} holder={} released={}",
            req.thread_id,
            req.proposed.lease_epoch,
            req.proposed.holder_node_id,
            req.proposed.released
        );
        let new_commit_oid = self
            .create_single_file_commit(
                "lease.json",
                &payload_bytes,
                old_oid.as_deref(),
                &commit_msg,
            )
            .await?;

        // Linearizable atomic CAS via Git's native `--force-with-lease=<ref>:<expected_oid>`.
        // Empty expected_oid asserts that the remote ref does not yet exist!
        let lease_flag = format!(
            "--force-with-lease={}:{}",
            ref_name,
            old_oid.as_deref().unwrap_or("")
        );
        let push_spec = format!("{new_commit_oid}:{ref_name}");
        let push_out = self
            .git_raw(&["push", &lease_flag, "origin", &push_spec], None)
            .await?;

        if push_out.status.success() {
            self.git_checked(&["update-ref", &ref_name, &new_commit_oid], None)
                .await?;
            Ok(LeaseCasOutcome::Accepted {
                lease: req.proposed,
            })
        } else {
            let stderr = String::from_utf8_lossy(&push_out.stderr).trim().to_string();
            let fresh = self
                .read_lease_unlocked(&req.thread_id)
                .await?
                .map(|(_, lease)| lease);
            Ok(LeaseCasOutcome::Conflict {
                current: fresh,
                reason: format!("git force-with-lease CAS rejected: {stderr}"),
            })
        }
    }

    async fn read_lease(&self, thread_id: &str) -> Result<Option<SingleWriterLease>, SyncError> {
        let _guard = self.op_lock.lock().await;
        Ok(self
            .read_lease_unlocked(thread_id)
            .await?
            .map(|(_, lease)| lease))
    }
}

fn sort_and_limit_batches(batches: &mut Vec<EncryptedEventBatch>, limit: usize) {
    batches.sort_by(|a, b| {
        a.origin_node_id
            .cmp(&b.origin_node_id)
            .then_with(|| a.seq_start.cmp(&b.seq_start))
            .then_with(|| a.batch_id.cmp(&b.batch_id))
    });
    if limit > 0 && batches.len() > limit {
        batches.truncate(limit);
    }
}
