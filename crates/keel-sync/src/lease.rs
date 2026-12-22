use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::SyncError;
use crate::event::{NodeId, SkippedFile};
use crate::mailbox::SyncMailbox;
use crate::shadow_wip::ShadowWipEngine;

/// Single-writer execution lease for a logical thread.
///
/// At most one node may hold an active write lease for a given `thread_id` at a given
/// monotonically increasing `lease_epoch`. All execution mutations present `fencing_token`
/// so stale writers are fenced before touching shared state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SingleWriterLease {
    pub thread_id: String,
    pub holder_node_id: NodeId,
    pub lease_epoch: u64,
    pub fencing_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wip_commit_oid: Option<String>,
    #[serde(default)]
    pub released: bool,
    pub updated_at: DateTime<Utc>,
}

impl SingleWriterLease {
    /// Creates a new active lease with a deterministically derived fencing token.
    pub fn new(
        thread_id: impl Into<String>,
        holder_node_id: NodeId,
        lease_epoch: u64,
        wip_commit_oid: Option<String>,
    ) -> Self {
        let thread_id = thread_id.into();
        let fencing_token =
            Self::compute_fencing_token(&thread_id, lease_epoch, &holder_node_id);
        Self {
            thread_id,
            holder_node_id,
            lease_epoch,
            fencing_token,
            wip_commit_oid,
            released: false,
            updated_at: Utc::now(),
        }
    }

    /// Computes a deterministic fencing token binding `(thread_id, lease_epoch, holder_node_id)`.
    pub fn compute_fencing_token(
        thread_id: &str,
        lease_epoch: u64,
        holder_node_id: &NodeId,
    ) -> String {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"keel.sync.v1.fencing-token\0");
        hasher.update(thread_id.as_bytes());
        hasher.update(b"\0");
        hasher.update(&lease_epoch.to_le_bytes());
        hasher.update(b"\0");
        hasher.update(holder_node_id.as_str().as_bytes());
        let tag = hex::encode(&hasher.finalize().as_bytes()[..8]);
        format!("fence:e{lease_epoch}:{holder_node_id}:{tag}")
    }

    /// Returns a released copy of this lease at the same epoch with the final Shadow WIP OID.
    pub fn into_released(mut self, final_wip_oid: Option<String>) -> Self {
        self.released = true;
        if final_wip_oid.is_some() {
            self.wip_commit_oid = final_wip_oid;
        }
        self.updated_at = Utc::now();
        self
    }

    /// Validates that a presented `(epoch, fencing_token)` is still valid against this active lease.
    pub fn verify_fencing(
        &self,
        presented_epoch: u64,
        presented_token: &str,
    ) -> Result<(), SyncError> {
        if presented_epoch < self.lease_epoch {
            return Err(SyncError::LeaseFenced {
                thread_id: self.thread_id.clone(),
                local_epoch: presented_epoch,
                observed_epoch: self.lease_epoch,
            });
        }
        if presented_epoch != self.lease_epoch || presented_token != self.fencing_token {
            return Err(SyncError::LeaseConflict {
                thread_id: self.thread_id.clone(),
                reason: format!(
                    "fencing token mismatch: presented epoch={presented_epoch} token=`{presented_token}`, active epoch={} token=`{}`",
                    self.lease_epoch, self.fencing_token
                ),
            });
        }
        Ok(())
    }
}

/// Compare-and-swap request submitted to a `SyncMailbox`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaseCasRequest {
    pub thread_id: String,
    /// `None` asserts no lease currently exists (initial acquire at epoch 1);
    /// `Some(e)` asserts the remote lease is currently at epoch `e`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_holder: Option<NodeId>,
    pub proposed: SingleWriterLease,
}

/// Result of a mailbox CAS lease operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LeaseCasOutcome {
    Accepted {
        lease: SingleWriterLease,
    },
    Conflict {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current: Option<SingleWriterLease>,
        reason: String,
    },
}

/// Local view of a thread's single-writer lease state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseState {
    Unclaimed,
    ActiveLocal,
    ActiveRemote,
    FencedStale,
    SplitBrainConflict,
}

/// Result of comparing a local lease against an observed remote lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FencingEvaluation {
    Valid,
    FencedStale {
        local_epoch: u64,
        observed_lease: SingleWriterLease,
    },
    SplitBrain {
        winner: SingleWriterLease,
        loser: SingleWriterLease,
        local_won: bool,
    },
}

/// Outcome of `LeaseCoordinator::take_over_locally`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeoverResult {
    pub previous: Option<SingleWriterLease>,
    pub lease: SingleWriterLease,
}

/// Outcome of non-destructive split-brain resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitBrainResolution {
    pub winner: SingleWriterLease,
    pub loser_node_id: NodeId,
    pub local_won: bool,
    /// Preserved diverged ref `refs/keel/diverged/<thread_id>/<node_id>` when local dirty state
    /// was captured non-destructively.
    pub diverged_ref: Option<String>,
    pub diverged_commit_oid: Option<String>,
    pub skipped_files: Vec<SkippedFile>,
}

/// Sanitizes an identifier so it is always a valid, safe Git ref path component.
pub fn sanitize_ref_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    while out.contains("..") {
        out = out.replace("..", "__");
    }
    let trimmed = out.trim_matches('.');
    let mut sanitized = if trimmed.is_empty() {
        "unnamed".to_string()
    } else {
        trimmed.to_string()
    };
    if sanitized.ends_with(".lock") {
        sanitized.push_str("_ref");
    }
    sanitized
}

/// Returns the canonical hidden Git ref for preserving non-destructive split-brain edits:
/// `refs/keel/diverged/<thread_id>/<node_id>`.
pub fn diverged_ref_name(thread_id: &str, node_id: &NodeId) -> String {
    format!(
        "refs/keel/diverged/{}/{}",
        sanitize_ref_component(thread_id),
        sanitize_ref_component(node_id.as_str())
    )
}

/// Deterministically evaluates a local lease against an observed remote lease.
///
/// - Higher `lease_epoch` strictly wins (`FencedStale` if remote > local).
/// - On equal `lease_epoch` with different holders (offline split-brain), the higher
///   `holder_node_id` lexicographically wins deterministically across all nodes.
pub fn evaluate_fencing(
    local: &SingleWriterLease,
    remote: &SingleWriterLease,
) -> FencingEvaluation {
    if remote.lease_epoch > local.lease_epoch {
        return FencingEvaluation::FencedStale {
            local_epoch: local.lease_epoch,
            observed_lease: remote.clone(),
        };
    }

    if remote.lease_epoch == local.lease_epoch && remote.holder_node_id != local.holder_node_id {
        if local.holder_node_id > remote.holder_node_id {
            return FencingEvaluation::SplitBrain {
                winner: local.clone(),
                loser: remote.clone(),
                local_won: true,
            };
        } else {
            return FencingEvaluation::SplitBrain {
                winner: remote.clone(),
                loser: local.clone(),
                local_won: false,
            };
        }
    }

    FencingEvaluation::Valid
}

/// Validates a CAS lease state transition identically across all `SyncMailbox` backends.
pub fn validate_cas_transition(
    current: Option<&SingleWriterLease>,
    req: &LeaseCasRequest,
) -> Result<(), String> {
    if req.proposed.thread_id != req.thread_id {
        return Err(format!(
            "proposed thread_id `{}` != request thread_id `{}`",
            req.proposed.thread_id, req.thread_id
        ));
    }
    if req.proposed.lease_epoch == 0 {
        return Err("lease_epoch must be >= 1".to_string());
    }
    let expected_token = SingleWriterLease::compute_fencing_token(
        &req.proposed.thread_id,
        req.proposed.lease_epoch,
        &req.proposed.holder_node_id,
    );
    if req.proposed.fencing_token != expected_token {
        return Err("proposed fencing_token does not match canonical token".to_string());
    }

    match current {
        None => {
            if req.expected_epoch.is_some() {
                return Err(format!(
                    "expected existing epoch {:?}, but thread `{}` has no lease",
                    req.expected_epoch, req.thread_id
                ));
            }
            if req.expected_holder.is_some() {
                return Err(format!(
                    "expected existing holder {:?}, but thread `{}` has no lease",
                    req.expected_holder, req.thread_id
                ));
            }
            if req.proposed.lease_epoch != 1 {
                return Err(format!(
                    "initial lease acquisition must start at epoch 1, got {}",
                    req.proposed.lease_epoch
                ));
            }
            Ok(())
        }
        Some(cur) => {
            if req.expected_epoch != Some(cur.lease_epoch) {
                return Err(format!(
                    "expected epoch {:?}, but current lease epoch is {} (held by {})",
                    req.expected_epoch, cur.lease_epoch, cur.holder_node_id
                ));
            }
            if let Some(ref exp_holder) = req.expected_holder {
                if exp_holder != &cur.holder_node_id {
                    return Err(format!(
                        "expected holder `{}`, but current holder is `{}`",
                        exp_holder, cur.holder_node_id
                    ));
                }
            }
            if req.proposed.holder_node_id == cur.holder_node_id {
                if req.proposed.lease_epoch < cur.lease_epoch
                    || req.proposed.lease_epoch > cur.lease_epoch + 1
                {
                    return Err(format!(
                        "same-holder update must keep epoch {} or advance to {}, got {}",
                        cur.lease_epoch,
                        cur.lease_epoch + 1,
                        req.proposed.lease_epoch
                    ));
                }
            } else if req.proposed.lease_epoch != cur.lease_epoch + 1 {
                return Err(format!(
                    "takeover by `{}` must advance epoch from {} to {}, got {}",
                    req.proposed.holder_node_id,
                    cur.lease_epoch,
                    cur.lease_epoch + 1,
                    req.proposed.lease_epoch
                ));
            }
            Ok(())
        }
    }
}

/// High-level coordinator for CAS lease acquisition, `Take Over Locally`, graceful release,
/// and non-destructive split-brain `diverged` ref preservation.
pub struct LeaseCoordinator;

impl LeaseCoordinator {
    /// Acquires epoch 1 for a brand-new unclaimed thread.
    pub async fn acquire_initial(
        mailbox: &dyn SyncMailbox,
        thread_id: &str,
        self_node: &NodeId,
        wip_commit_oid: Option<String>,
    ) -> Result<SingleWriterLease, SyncError> {
        let proposed =
            SingleWriterLease::new(thread_id, self_node.clone(), 1, wip_commit_oid);
        let req = LeaseCasRequest {
            thread_id: thread_id.to_string(),
            expected_epoch: None,
            expected_holder: None,
            proposed,
        };
        match mailbox.cas_lease(req).await? {
            LeaseCasOutcome::Accepted { lease } => Ok(lease),
            LeaseCasOutcome::Conflict { reason, .. } => Err(SyncError::LeaseConflict {
                thread_id: thread_id.to_string(),
                reason,
            }),
        }
    }

    /// Executes `Take Over Locally` via CAS:
    /// - Reads the current lease from the mailbox.
    /// - Advances `lease_epoch` (`None -> 1` or `E -> E + 1`) atomically with `cas_lease`.
    pub async fn take_over_locally(
        mailbox: &dyn SyncMailbox,
        thread_id: &str,
        self_node: &NodeId,
        new_wip_commit_oid: Option<String>,
    ) -> Result<TakeoverResult, SyncError> {
        let current = mailbox.read_lease(thread_id).await?;
        let (expected_epoch, expected_holder, next_epoch, carried_wip) = match &current {
            None => (None, None, 1u64, new_wip_commit_oid),
            Some(cur) => (
                Some(cur.lease_epoch),
                Some(cur.holder_node_id.clone()),
                cur.lease_epoch + 1,
                new_wip_commit_oid.or_else(|| cur.wip_commit_oid.clone()),
            ),
        };

        let proposed =
            SingleWriterLease::new(thread_id, self_node.clone(), next_epoch, carried_wip);
        let req = LeaseCasRequest {
            thread_id: thread_id.to_string(),
            expected_epoch,
            expected_holder,
            proposed,
        };

        match mailbox.cas_lease(req).await? {
            LeaseCasOutcome::Accepted { lease } => Ok(TakeoverResult {
                previous: current,
                lease,
            }),
            LeaseCasOutcome::Conflict { reason, .. } => Err(SyncError::LeaseConflict {
                thread_id: thread_id.to_string(),
                reason,
            }),
        }
    }

    /// Gracefully releases an active lease held by the local node, recording `final_wip_oid`.
    pub async fn release_lease(
        mailbox: &dyn SyncMailbox,
        current: &SingleWriterLease,
        final_wip_oid: Option<String>,
    ) -> Result<SingleWriterLease, SyncError> {
        let proposed = current.clone().into_released(final_wip_oid);
        let req = LeaseCasRequest {
            thread_id: current.thread_id.clone(),
            expected_epoch: Some(current.lease_epoch),
            expected_holder: Some(current.holder_node_id.clone()),
            proposed,
        };
        match mailbox.cas_lease(req).await? {
            LeaseCasOutcome::Accepted { lease } => Ok(lease),
            LeaseCasOutcome::Conflict { reason, .. } => Err(SyncError::LeaseConflict {
                thread_id: current.thread_id.clone(),
                reason,
            }),
        }
    }

    /// Non-destructively resolves a stale-lease or split-brain collision by capturing local
    /// uncommitted edits into `refs/keel/diverged/<thread_id>/<node_id>` (and optionally pushing
    /// that ref to `push_remote`) without ever running `git reset --hard`.
    pub fn resolve_split_brain_non_destructive(
        repo_path: &Path,
        local_lease: &SingleWriterLease,
        remote_lease: &SingleWriterLease,
        shadow_engine: &ShadowWipEngine,
        push_remote: Option<&str>,
    ) -> Result<SplitBrainResolution, SyncError> {
        match evaluate_fencing(local_lease, remote_lease) {
            FencingEvaluation::Valid => Ok(SplitBrainResolution {
                winner: local_lease.clone(),
                loser_node_id: remote_lease.holder_node_id.clone(),
                local_won: true,
                diverged_ref: None,
                diverged_commit_oid: None,
                skipped_files: Vec::new(),
            }),
            FencingEvaluation::FencedStale { observed_lease, .. } => {
                let div_ref =
                    diverged_ref_name(&local_lease.thread_id, &local_lease.holder_node_id);
                let snap = shadow_engine.snapshot_to_ref(
                    repo_path,
                    &local_lease.thread_id,
                    local_lease.lease_epoch,
                    &local_lease.holder_node_id,
                    &div_ref,
                )?;
                if let Some(remote) = push_remote {
                    shadow_engine.push_ref(repo_path, remote, &div_ref)?;
                }
                Ok(SplitBrainResolution {
                    winner: observed_lease,
                    loser_node_id: local_lease.holder_node_id.clone(),
                    local_won: false,
                    diverged_ref: Some(div_ref),
                    diverged_commit_oid: Some(snap.wip_commit_oid),
                    skipped_files: snap.skipped_files,
                })
            }
            FencingEvaluation::SplitBrain {
                winner,
                loser,
                local_won,
            } => {
                if local_won {
                    // Local node deterministically won; keep local state active while remote's
                    // diverged ref preserves remote edits.
                    Ok(SplitBrainResolution {
                        winner,
                        loser_node_id: loser.holder_node_id,
                        local_won: true,
                        diverged_ref: None,
                        diverged_commit_oid: None,
                        skipped_files: Vec::new(),
                    })
                } else {
                    let div_ref =
                        diverged_ref_name(&local_lease.thread_id, &local_lease.holder_node_id);
                    let snap = shadow_engine.snapshot_to_ref(
                        repo_path,
                        &local_lease.thread_id,
                        local_lease.lease_epoch,
                        &local_lease.holder_node_id,
                        &div_ref,
                    )?;
                    if let Some(remote) = push_remote {
                        shadow_engine.push_ref(repo_path, remote, &div_ref)?;
                    }
                    Ok(SplitBrainResolution {
                        winner,
                        loser_node_id: loser.holder_node_id,
                        local_won: false,
                        diverged_ref: Some(div_ref),
                        diverged_commit_oid: Some(snap.wip_commit_oid),
                        skipped_files: snap.skipped_files,
                    })
                }
            }
        }
    }
}
