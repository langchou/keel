use crate::cert::NodePlatform;
use crate::error::{MeshError, MeshResult};
use crate::identity::{Blake3Hash, NodeId};
use crate::scope::{MeshScope, NodeRole, ScopeSet};
use crate::telemetry::PathKind;
use serde::{Deserialize, Serialize};

const GIB: u64 = 1024 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;

/// Per-node SSD protection budget for ephemeral borrowed worktrees and content-addressed blob cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeDiskBudget {
    pub max_ephemeral_bytes: u64,
    pub used_ephemeral_bytes: u64,
    pub max_blob_cache_bytes: u64,
    pub used_blob_cache_bytes: u64,
    pub host_free_bytes: u64,
    pub host_free_floor_bytes: u64,
    pub per_task_cap_bytes: u64,
}

impl Default for NodeDiskBudget {
    fn default() -> Self {
        Self::for_role(NodeRole::Workstation)
    }
}

impl NodeDiskBudget {
    pub fn for_role(role: NodeRole) -> Self {
        match role {
            NodeRole::Mobile => Self {
                max_ephemeral_bytes: 0,
                used_ephemeral_bytes: 0,
                max_blob_cache_bytes: 128 * MIB,
                used_blob_cache_bytes: 0,
                host_free_bytes: 2 * GIB,
                host_free_floor_bytes: 512 * MIB,
                per_task_cap_bytes: 0,
            },
            NodeRole::SuperNode | NodeRole::Runner => Self {
                max_ephemeral_bytes: 32 * GIB,
                used_ephemeral_bytes: 0,
                max_blob_cache_bytes: 10 * GIB,
                used_blob_cache_bytes: 0,
                host_free_bytes: 100 * GIB,
                host_free_floor_bytes: 10 * GIB,
                per_task_cap_bytes: 8 * GIB,
            },
            NodeRole::Admin | NodeRole::Workstation => Self {
                max_ephemeral_bytes: 8 * GIB,
                used_ephemeral_bytes: 0,
                max_blob_cache_bytes: GIB,
                used_blob_cache_bytes: 0,
                host_free_bytes: 64 * GIB,
                host_free_floor_bytes: 10 * GIB,
                per_task_cap_bytes: 4 * GIB,
            },
        }
    }

    pub fn remaining_ephemeral_bytes(&self) -> u64 {
        let budget_rem = self.max_ephemeral_bytes.saturating_sub(self.used_ephemeral_bytes);
        let host_rem = self.host_free_bytes.saturating_sub(self.host_free_floor_bytes);
        budget_rem.min(host_rem)
    }

    pub fn can_reserve(&self, requested_bytes: u64) -> bool {
        if requested_bytes > self.per_task_cap_bytes && self.per_task_cap_bytes > 0 {
            return false;
        }
        requested_bytes <= self.remaining_ephemeral_bytes()
    }

    pub fn reserve(&mut self, requested_bytes: u64) -> MeshResult<()> {
        let available = self.remaining_ephemeral_bytes();
        if !self.can_reserve(requested_bytes) {
            return Err(MeshError::DiskBudgetExceeded {
                requested: requested_bytes,
                available,
            });
        }
        self.used_ephemeral_bytes = self.used_ephemeral_bytes.saturating_add(requested_bytes);
        Ok(())
    }

    pub fn release(&mut self, released_bytes: u64) {
        self.used_ephemeral_bytes = self.used_ephemeral_bytes.saturating_sub(released_bytes);
    }

    pub fn free_disk_mb(&self) -> u64 {
        self.remaining_ephemeral_bytes() / MIB
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopMediaCaps {
    pub can_capture_screen: bool,
    pub can_inject_input: bool,
    #[serde(default)]
    pub video_codecs: Vec<String>,
    pub max_fps: u16,
}

/// Heterogeneous node capability manifest broadcast over `keel/ctrl/1` when its digest changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeCapabilityManifest {
    pub node_id: NodeId,
    pub role: NodeRole,
    pub platform: NodePlatform,
    pub os: String,
    pub arch: String,
    pub hostname: String,
    pub cpu_cores: u16,
    pub total_ram_mb: u64,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub engines: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub bound_repos: Vec<String>,
    pub disk_budget: NodeDiskBudget,
    #[serde(default)]
    pub desktop_media: DesktopMediaCaps,
    #[serde(default)]
    pub forwardable_ports: Vec<u16>,
    pub probed_at_unix_ms: i64,
}

impl NodeCapabilityManifest {
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t.eq_ignore_ascii_case(tag))
            || self.tools.iter().any(|t| t.eq_ignore_ascii_case(tag))
            || self.engines.iter().any(|t| t.eq_ignore_ascii_case(tag))
    }

    pub fn has_primary_repo(&self, project_key: &str) -> bool {
        self.bound_repos.iter().any(|r| r == project_key)
    }

    pub fn capability_digest(&self) -> MeshResult<Blake3Hash> {
        let mut clone = self.clone();
        clone.probed_at_unix_ms = 0;
        let bytes = postcard::to_stdvec(&clone)
            .map_err(|e| MeshError::Serialization(format!("postcard capability manifest: {e}")))?;
        Ok(Blake3Hash::of(&bytes))
    }
}

/// Constraint query used to route tasks/builds to the optimal heterogeneous peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityQuery {
    #[serde(default)]
    pub project_key: Option<String>,
    #[serde(default)]
    pub required_tags: Vec<String>,
    #[serde(default)]
    pub preferred_tags: Vec<String>,
    pub required_scope: MeshScope,
    pub min_free_disk_mb: u64,
    #[serde(default)]
    pub max_rtt_ms: Option<u32>,
    pub allow_ephemeral_borrow: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityMatchScore {
    pub node_id: NodeId,
    pub score: i64,
    pub has_primary_repo: bool,
    pub path_kind: PathKind,
    pub rtt_ms: Option<u32>,
}

/// Ranks candidate nodes matching `CapabilityQuery`:
/// 1. Hard filter: required scope, required tags, RTT cap, disk budget, primary repo or ephemeral borrow.
/// 2. Data locality bonus (node already holding primary repo scores highest).
/// 3. Path quality (`LanDirect > WanDirect > PrivateRelay > PublicRelay`) & lower RTT.
/// 4. Preferred tags and free disk headroom.
pub fn rank_candidates(
    query: &CapabilityQuery,
    candidates: &[(&NodeCapabilityManifest, ScopeSet, PathKind, Option<u32>)],
) -> Vec<CapabilityMatchScore> {
    let mut matches = Vec::new();
    for &(manifest, effective_scopes, path_kind, rtt_ms) in candidates {
        if path_kind == PathKind::Offline {
            continue;
        }
        if !effective_scopes.contains(query.required_scope) {
            continue;
        }
        if !query.required_tags.iter().all(|t| manifest.has_tag(t)) {
            continue;
        }
        if let (Some(max_rtt), Some(actual_rtt)) = (query.max_rtt_ms, rtt_ms) {
            if actual_rtt > max_rtt {
                continue;
            }
        }
        let has_primary = query
            .project_key
            .as_deref()
            .map(|k| manifest.has_primary_repo(k))
            .unwrap_or(false);
        if query.project_key.is_some() && !has_primary && !query.allow_ephemeral_borrow {
            continue;
        }
        if !has_primary && manifest.disk_budget.free_disk_mb() < query.min_free_disk_mb {
            continue;
        }

        let mut score: i64 = 0;
        if has_primary {
            score += 10_000;
        }
        score += i64::from(path_kind.quality_rank()) * 1_000;
        if let Some(rtt) = rtt_ms {
            score -= i64::from(rtt.min(1000));
        }
        for pref in &query.preferred_tags {
            if manifest.has_tag(pref) {
                score += 250;
            }
        }
        score += (manifest.disk_budget.free_disk_mb() / 512).min(200) as i64;

        matches.push(CapabilityMatchScore {
            node_id: manifest.node_id,
            score,
            has_primary_repo: has_primary,
            path_kind,
            rtt_ms,
        });
    }

    matches.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.node_id.cmp(&b.node_id)));
    matches
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::DeviceKeypair;

    #[test]
    fn capability_ranking_prefers_locality_and_enforces_disk_budget() {
        let kp_mac = DeviceKeypair::generate();
        let kp_win = DeviceKeypair::generate();

        let mac = NodeCapabilityManifest {
            node_id: kp_mac.node_id(),
            role: NodeRole::Admin,
            platform: NodePlatform::MacOs,
            os: "macos".to_string(),
            arch: "arm64".to_string(),
            hostname: "macbook".to_string(),
            cpu_cores: 12,
            total_ram_mb: 36_864,
            tools: vec!["xcodebuild".to_string(), "cargo".to_string()],
            engines: vec!["claude".to_string()],
            tags: vec!["os:macos".to_string(), "arch:arm64".to_string()],
            bound_repos: vec!["git:example.com/dev/keel".to_string()],
            disk_budget: NodeDiskBudget::for_role(NodeRole::Admin),
            desktop_media: DesktopMediaCaps::default(),
            forwardable_ports: vec![5173],
            probed_at_unix_ms: 0,
        };
        let win = NodeCapabilityManifest {
            node_id: kp_win.node_id(),
            role: NodeRole::Workstation,
            platform: NodePlatform::Windows,
            os: "windows".to_string(),
            arch: "x86_64".to_string(),
            hostname: "winbox".to_string(),
            cpu_cores: 16,
            total_ram_mb: 65_536,
            tools: vec!["cargo".to_string()],
            engines: vec!["codex".to_string()],
            tags: vec!["os:windows".to_string(), "cuda-gpu".to_string()],
            bound_repos: vec![],
            disk_budget: NodeDiskBudget::for_role(NodeRole::Workstation),
            desktop_media: DesktopMediaCaps::default(),
            forwardable_ports: vec![],
            probed_at_unix_ms: 0,
        };

        let q = CapabilityQuery {
            project_key: Some("git:example.com/dev/keel".to_string()),
            required_tags: vec!["os:macos".to_string(), "xcodebuild".to_string()],
            preferred_tags: vec!["arch:arm64".to_string()],
            required_scope: MeshScope::Exec,
            min_free_disk_mb: 1024,
            max_rtt_ms: Some(100),
            allow_ephemeral_borrow: true,
        };

        let ranked = rank_candidates(
            &q,
            &[
                (&mac, NodeRole::Admin.default_scopes(), PathKind::LanDirect, Some(2)),
                (&win, NodeRole::Workstation.default_scopes(), PathKind::LanDirect, Some(1)),
            ],
        );
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].node_id, kp_mac.node_id());
        assert!(ranked[0].has_primary_repo);
    }
}
