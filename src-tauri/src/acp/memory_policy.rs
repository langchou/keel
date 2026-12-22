use crate::types::{AgentMemoryItem, GlobalAgent, MemoryScope, MemoryTier, RepoWorkspace};
use std::collections::HashSet;

/// Collect normalized (lowercased) repo IDs and names that have `firewall = true`.
pub fn firewalled_repo_set(repos: &[RepoWorkspace]) -> HashSet<String> {
    let mut set = HashSet::new();
    for repo in repos {
        if repo.firewall {
            let id = repo.id.trim().to_lowercase();
            let name = repo.name.trim().to_lowercase();
            if !id.is_empty() {
                set.insert(id);
            }
            if !name.is_empty() {
                set.insert(name);
            }
        }
    }
    set
}

/// Normalize a repo name/id token; returns None for wildcard / global / free-space sentinels.
pub fn normalize_repo_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed == "*"
        || trimmed.eq_ignore_ascii_case("all")
        || trimmed.eq_ignore_ascii_case("free")
        || trimmed.eq_ignore_ascii_case("global")
        || trimmed.eq_ignore_ascii_case("cross-repo")
        || trimmed == "自由空间"
        || trimmed == "全局"
        || trimmed == "全局偏好"
        || trimmed == "全局审美"
        || trimmed == "跨项目"
    {
        return None;
    }
    Some(trimmed.to_lowercase())
}

/// Split a `scope` string on ASCII and Chinese multi-repo separators
/// (`->`, `→`, `↔`, `,`, `，`, `、`, `与`, `和`, `&`) into normalized repo tokens.
pub fn parse_scope_repos(scope: &str) -> Vec<String> {
    let normalized = scope
        .replace("->", ",")
        .replace(['→', '↔', '、', '，', '与', '和', '&'], ",");

    let mut out = Vec::new();
    for part in normalized.split(',') {
        if let Some(norm) = normalize_repo_token(part) {
            if !out.contains(&norm) {
                out.push(norm);
            }
        }
    }
    out
}

/// Extract all concrete repository identifiers referenced by a memory item
/// (`source_repo`, `target_repo`, and repo tokens parsed from `scope`).
pub fn extract_memory_repos(mem: &AgentMemoryItem) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_norm = |raw: &str| {
        if let Some(norm) = normalize_repo_token(raw) {
            if !out.contains(&norm) {
                out.push(norm);
            }
        }
    };

    if let Some(src) = &mem.source_repo {
        push_norm(src);
    }
    if let Some(dst) = &mem.target_repo {
        push_norm(dst);
    }

    for token in parse_scope_repos(&mem.scope) {
        if !out.contains(&token) {
            out.push(token);
        }
    }

    out
}

/// Check if a concrete repo name is marked with `firewall = true`.
pub fn is_repo_firewalled(repo: &str, firewalled: &HashSet<String>) -> bool {
    normalize_repo_token(repo)
        .map(|norm| firewalled.contains(&norm))
        .unwrap_or(false)
}

/// Determine whether `mem` is permitted to be read/injected in `current_repo` for `agent`,
/// enforcing:
/// 1. `RepoWorkspace.firewall`: content from any firewalled repo NEVER flows outside that repo
///    (overrides EVERY agent setting, including `MemoryScope::Global` + `MemoryProjects::All`).
/// 2. `GlobalAgent.memory_scope`:
///    - `Off` => never inject any memory.
///    - `Project` => only L3 memory strictly scoped to `current_repo`.
///    - `Global` => L1 personal prefs + L2/L3 allowed by `agent.memory_projects` and not firewalled.
pub fn is_memory_allowed_for_read(
    mem: &AgentMemoryItem,
    current_repo: Option<&str>,
    agent: Option<&GlobalAgent>,
    firewalled: &HashSet<String>,
) -> bool {
    if !mem.enabled {
        return false;
    }

    let curr_norm = current_repo.and_then(normalize_repo_token);
    let mem_repos = extract_memory_repos(mem);

    // Rule 1 (Hard Firewall): Any memory referencing a firewalled repo can ONLY be read inside
    // that exact firewalled repo as repo-local L3 (never cross-project, never L1/L2, never in another repo or free space).
    for mr in &mem_repos {
        if firewalled.contains(mr) {
            let same_single_repo_l3 = mem.tier == MemoryTier::L3
                && mem_repos.len() == 1
                && curr_norm.as_deref() == Some(mr.as_str());
            if !same_single_repo_l3 {
                return false;
            }
        }
    }

    // Rule 2 (Per-agent MemoryScope & MemoryProjects):
    if let Some(agent) = agent {
        match agent.memory_scope {
            MemoryScope::Off => return false,
            MemoryScope::Project => {
                let Some(curr) = curr_norm.as_deref() else {
                    return false;
                };
                if mem.tier != MemoryTier::L3 {
                    return false;
                }
                return !mem_repos.is_empty() && mem_repos.iter().all(|r| r == curr);
            }
            MemoryScope::Global => {
                match mem.tier {
                    MemoryTier::L1 => {
                        // Global personal preference (already verified not referencing any firewalled repo)
                        return true;
                    }
                    MemoryTier::L2 => {
                        // Every repo participating in the cross-repo fact must be allowed by memory_projects
                        if mem_repos.is_empty() {
                            return agent.memory_projects.is_all();
                        }
                        return mem_repos.iter().all(|r| {
                            !firewalled.contains(r) && allows_repo_ci(&agent.memory_projects, r)
                        });
                    }
                    MemoryTier::L3 => {
                        // Same-repo L3 is always allowed within the current repo; cross-repo L3 must
                        // be permitted by memory_projects and non-firewalled.
                        if mem_repos.is_empty() {
                            return false;
                        }
                        if let Some(curr) = curr_norm.as_deref() {
                            if mem_repos.iter().all(|r| r == curr) {
                                return true;
                            }
                        }
                        return mem_repos.iter().all(|r| {
                            !firewalled.contains(r) && allows_repo_ci(&agent.memory_projects, r)
                        });
                    }
                }
            }
        }
    }

    // General lead-agent (no specific GlobalAgent override):
    // Firewall rule 1 already guaranteed zero leakage from firewalled repos.
    // For L3 memories outside the current repo, allow same-repo L3 or L1/L2 global context.
    match mem.tier {
        MemoryTier::L1 | MemoryTier::L2 => true,
        MemoryTier::L3 => {
            if let Some(curr) = curr_norm.as_deref() {
                mem_repos.is_empty() || mem_repos.iter().any(|r| r == curr)
            } else {
                true
            }
        }
    }
}

fn allows_repo_ci(projects: &crate::types::MemoryProjects, repo_lower: &str) -> bool {
    match projects {
        crate::types::MemoryProjects::All(_) => true,
        crate::types::MemoryProjects::Repos(list) => list
            .iter()
            .any(|r| r.trim().eq_ignore_ascii_case(repo_lower)),
    }
}

/// Validate a memory write (`memory_remember`) against `RepoWorkspace.firewall` and optional agent scope.
/// Returns `Err(reason)` if a firewalled repository's content would be carried into cross-project memory,
/// or if the specified agent has `MemoryScope::Off`.
pub fn validate_memory_write(
    tier: &MemoryTier,
    scope: &str,
    source_repo: Option<&str>,
    target_repo: Option<&str>,
    active_thread_repo: Option<&str>,
    agent: Option<&GlobalAgent>,
    firewalled: &HashSet<String>,
) -> std::result::Result<(), String> {
    if let Some(agent) = agent {
        if agent.memory_scope == MemoryScope::Off {
            return Err(format!(
                "memory_remember blocked: specialist '@{}' has memory_scope='off'",
                agent.handle.trim_start_matches('@')
            ));
        }
        if agent.memory_scope == MemoryScope::Project && *tier != MemoryTier::L3 {
            return Err(format!(
                "memory_remember blocked: specialist '@{}' has memory_scope='project' and cannot write cross-project {:?} memory",
                agent.handle.trim_start_matches('@'),
                tier
            ));
        }
    }

    let active_norm = active_thread_repo.and_then(normalize_repo_token);
    let src_norm = source_repo.and_then(normalize_repo_token);
    let dst_norm = target_repo.and_then(normalize_repo_token);

    let scope_repos = parse_scope_repos(scope);

    // Collect every firewalled repo touched by either the active thread or the write payload
    let mut touched_firewalled: Vec<String> = Vec::new();
    for cand in active_norm
        .iter()
        .chain(src_norm.iter())
        .chain(dst_norm.iter())
        .chain(scope_repos.iter())
    {
        if firewalled.contains(cand) && !touched_firewalled.contains(cand) {
            touched_firewalled.push(cand.clone());
        }
    }

    if let Some(fw_repo) = touched_firewalled.first() {
        // A firewalled repo may NEVER write L1 or L2 cross-project memory, nor target another repo,
        // nor write wildcard scope "*".
        let is_strictly_local_l3 = *tier == MemoryTier::L3
            && dst_norm.is_none()
            && scope_repos.len() == 1
            && scope_repos[0] == *fw_repo
            && src_norm.as_deref().map(|s| s == fw_repo).unwrap_or(true)
            && active_norm.as_deref().map(|a| a == fw_repo).unwrap_or(true);

        if !is_strictly_local_l3 {
            return Err(format!(
                "memory_remember blocked: repository '{fw_repo}' has memory firewall enabled; its content cannot enter cross-project memory"
            ));
        }
    }

    Ok(())
}

/// Validate a memory write (`memory_remember`) enforcing both repository firewall rules and
/// external-extension / thread-level `firewall_tainted` isolation (Spec 4.5.3).
#[allow(clippy::too_many_arguments)]
pub fn validate_memory_write_with_taint(
    tier: &MemoryTier,
    scope: &str,
    source_repo: Option<&str>,
    target_repo: Option<&str>,
    active_thread_repo: Option<&str>,
    agent: Option<&GlobalAgent>,
    firewalled: &HashSet<String>,
    thread_firewall_tainted: bool,
) -> std::result::Result<(), String> {
    validate_memory_write(
        tier,
        scope,
        source_repo,
        target_repo,
        active_thread_repo,
        agent,
        firewalled,
    )?;

    if !thread_firewall_tainted {
        return Ok(());
    }

    if *tier == MemoryTier::L1 || *tier == MemoryTier::L2 {
        return Err(
            "memory_remember blocked: current turn/thread is firewall-tainted by external extension data; cross-project L1/L2 memory writes are prohibited"
                .to_string(),
        );
    }

    // `*tier == MemoryTier::L3`: allowed ONLY when strictly scoped to a single firewalled repo
    // with no `target_repo`, matching `active_thread_repo` (if set) and `source_repo` (if set).
    let has_target_repo = target_repo.map(str::trim).is_some_and(|s| !s.is_empty());
    let scope_repos = parse_scope_repos(scope);
    let active_norm = active_thread_repo.and_then(normalize_repo_token);
    let src_norm = source_repo.and_then(normalize_repo_token);

    let allowed_firewalled_l3 = !has_target_repo
        && scope_repos.len() == 1
        && firewalled.contains(&scope_repos[0])
        && active_norm
            .as_deref()
            .map(|a| a == scope_repos[0])
            .unwrap_or(true)
        && src_norm
            .as_deref()
            .map(|s| s == scope_repos[0])
            .unwrap_or(true);

    if !allowed_firewalled_l3 {
        return Err(
            "memory_remember blocked: firewall-tainted turn can only write L3 memory scoped to a firewalled repository"
                .to_string(),
        );
    }

    Ok(())
}

/// Runtime memory injection & sanitization policy derived from live [`crate::commands::permissions_mcp::ExtendedAppSettings`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryPolicyRuntimeConfig {
    pub inject_l1: bool,
    pub inject_l2: bool,
    pub inject_l3: bool,
    pub cross_project_isolation_guard: bool,
    pub auto_redact_secrets_in_memory: bool,
}

impl Default for MemoryPolicyRuntimeConfig {
    fn default() -> Self {
        Self {
            inject_l1: true,
            inject_l2: true,
            inject_l3: true,
            cross_project_isolation_guard: true,
            auto_redact_secrets_in_memory: true,
        }
    }
}

impl From<&crate::commands::permissions_mcp::ExtendedAppSettings> for MemoryPolicyRuntimeConfig {
    fn from(ext: &crate::commands::permissions_mcp::ExtendedAppSettings) -> Self {
        Self::from_extended_settings(ext)
    }
}

impl MemoryPolicyRuntimeConfig {
    /// Builds a runtime memory policy snapshot from persisted [`crate::commands::permissions_mcp::ExtendedAppSettings`].
    /// Safety invariants (`cross_project_isolation_guard` and `auto_redact_secrets_in_memory`)
    /// are unconditionally locked to `true`.
    pub fn from_extended_settings(
        ext: &crate::commands::permissions_mcp::ExtendedAppSettings,
    ) -> Self {
        Self {
            inject_l1: ext.inject_l1,
            inject_l2: ext.inject_l2,
            inject_l3: ext.inject_l3,
            cross_project_isolation_guard: true,
            auto_redact_secrets_in_memory: true,
        }
    }

    /// Returns whether the given [`MemoryTier`] is enabled for prompt injection.
    pub fn allows_tier(&self, tier: &MemoryTier) -> bool {
        match tier {
            MemoryTier::L1 => self.inject_l1,
            MemoryTier::L2 => self.inject_l2,
            MemoryTier::L3 => self.inject_l3,
        }
    }
}

/// Collects normalized tokens matching `active_repo` (both direct token and any matching
/// `RepoWorkspace.id` / `RepoWorkspace.name` alias).
fn active_repo_aliases(repos: &[RepoWorkspace], active_repo: Option<&str>) -> HashSet<String> {
    let mut aliases = HashSet::new();
    let Some(curr) = active_repo.and_then(normalize_repo_token) else {
        return aliases;
    };
    aliases.insert(curr.clone());
    for repo in repos {
        let id = repo.id.trim().to_lowercase();
        let name = repo.name.trim().to_lowercase();
        if id == curr || name == curr {
            if !id.is_empty() {
                aliases.insert(id);
            }
            if !name.is_empty() {
                aliases.insert(name);
            }
        }
    }
    aliases
}

/// Applies optional secret redaction to a memory text body per [`MemoryPolicyRuntimeConfig`].
pub fn sanitize_memory_text_with_config(text: &str, cfg: &MemoryPolicyRuntimeConfig) -> String {
    if cfg.auto_redact_secrets_in_memory {
        crate::security::redact_secrets(text).redacted_text
    } else {
        text.to_string()
    }
}

/// Filters and optionally redacts candidate memories according to:
/// 1. `inject_l1` / `inject_l2` / `inject_l3` tier toggles
/// 2. Hard per-repo `RepoWorkspace.firewall` and per-agent `memory_scope` / `memory_projects`
/// 3. `cross_project_isolation_guard` (when enabled, prevents repo-scoped L3 memories from flowing
///    into another repository or free-space session)
/// 4. `auto_redact_secrets_in_memory` (when enabled, scrubs secrets via `crate::security::redact_secrets`)
pub fn filter_memories_with_config(
    memories: &[AgentMemoryItem],
    repos: &[RepoWorkspace],
    active_repo: Option<&str>,
    agent: Option<&GlobalAgent>,
    cfg: &MemoryPolicyRuntimeConfig,
) -> Vec<AgentMemoryItem> {
    let firewalled = firewalled_repo_set(repos);
    let active_aliases = active_repo_aliases(repos, active_repo);
    let mut out = Vec::with_capacity(memories.len());

    for mem in memories {
        if !cfg.allows_tier(&mem.tier) {
            continue;
        }
        if !is_memory_allowed_for_read(mem, active_repo, agent, &firewalled) {
            continue;
        }

        // Cross-project isolation guard: repo-scoped L3 details stay strictly inside that repo.
        if cfg.cross_project_isolation_guard && mem.tier == MemoryTier::L3 {
            let mem_repos = extract_memory_repos(mem);
            if !mem_repos.is_empty() {
                let strictly_in_active_repo = !active_aliases.is_empty()
                    && mem_repos.iter().all(|r| active_aliases.contains(r));
                if !strictly_in_active_repo {
                    continue;
                }
            }
        }

        let mut item = mem.clone();
        if cfg.auto_redact_secrets_in_memory {
            item.text = crate::security::redact_secrets(&item.text).redacted_text;
        }
        out.push(item);
    }

    out
}

/// Convenience wrapper filtering and redacting memories directly from live
/// [`crate::commands::permissions_mcp::ExtendedAppSettings`].
pub fn filter_memories_with_settings(
    memories: &[AgentMemoryItem],
    repos: &[RepoWorkspace],
    active_repo: Option<&str>,
    agent: Option<&GlobalAgent>,
    ext: &crate::commands::permissions_mcp::ExtendedAppSettings,
) -> Vec<AgentMemoryItem> {
    let cfg = MemoryPolicyRuntimeConfig::from(ext);
    filter_memories_with_config(memories, repos, active_repo, agent, &cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::permissions_mcp::ExtendedAppSettings;
    use crate::types::{EngineId, MemoryProjects};

    fn sample_repo(id: &str, name: &str, firewall: bool) -> RepoWorkspace {
        RepoWorkspace {
            id: id.to_string(),
            short: name.chars().next().unwrap_or('R').to_string(),
            name: name.to_string(),
            path: format!("/tmp/{name}"),
            accent: "var(--accent-ink)".to_string(),
            default_branch: Some("main".to_string()),
            firewall,
            created_at: None,
        }
    }

    fn sample_mem(
        id: &str,
        tier: MemoryTier,
        scope: &str,
        source_repo: Option<&str>,
        text: &str,
    ) -> AgentMemoryItem {
        AgentMemoryItem {
            id: id.to_string(),
            agent_id: None,
            tier,
            scope: scope.to_string(),
            text: text.to_string(),
            tags: vec![],
            source_repo: source_repo.map(str::to_string),
            target_repo: None,
            enabled: true,
            created_at: None,
            updated_at: None,
        }
    }

    fn global_agent_all() -> GlobalAgent {
        GlobalAgent {
            id: "agent-arch".to_string(),
            handle: "@arch".to_string(),
            name: "架构师".to_string(),
            engine: EngineId::Agy,
            role: "Architect".to_string(),
            instructions: "Review carefully".to_string(),
            auto_trigger: None,
            skills: vec![],
            global_memory_enabled: true,
            memory_scope: MemoryScope::Global,
            memory_projects: MemoryProjects::All("all".to_string()),
            memory_items: vec![],
        }
    }

    #[test]
    fn filter_memories_respects_l1_l2_l3_toggles() {
        let repos = vec![sample_repo("keel-core", "keel-core", false)];
        let memories = vec![
            sample_mem("m-l1", MemoryTier::L1, "全局偏好", None, "Prefer concise Chinese"),
            sample_mem(
                "m-l2",
                MemoryTier::L2,
                "keel-core",
                Some("keel-core"),
                "Uses Tauri v2 + Rust backend",
            ),
            sample_mem(
                "m-l3",
                MemoryTier::L3,
                "keel-core",
                Some("keel-core"),
                "Fix cargo clippy warnings before merge",
            ),
        ];

        let mut ext = ExtendedAppSettings::default();
        let all = filter_memories_with_settings(&memories, &repos, Some("keel-core"), None, &ext);
        assert_eq!(all.len(), 3);

        ext.inject_l1 = false;
        let no_l1 = filter_memories_with_settings(&memories, &repos, Some("keel-core"), None, &ext);
        assert_eq!(
            no_l1.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["m-l2", "m-l3"]
        );

        ext.inject_l1 = true;
        ext.inject_l2 = false;
        ext.inject_l3 = false;
        let only_l1 =
            filter_memories_with_settings(&memories, &repos, Some("keel-core"), None, &ext);
        assert_eq!(
            only_l1.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["m-l1"]
        );
    }

    #[test]
    fn filter_memories_enforces_cross_project_isolation_guard_and_hard_firewall() {
        let repos = vec![
            sample_repo("repo-a", "repo-a", false),
            sample_repo("repo-b", "repo-b", false),
            sample_repo("secret-corp", "secret-corp", true),
        ];
        let memories = vec![
            sample_mem("l3-a", MemoryTier::L3, "repo-a", Some("repo-a"), "Repo A detail"),
            sample_mem("l3-b", MemoryTier::L3, "repo-b", Some("repo-b"), "Repo B detail"),
            sample_mem(
                "l3-fw",
                MemoryTier::L3,
                "secret-corp",
                Some("secret-corp"),
                "Firewalled detail",
            ),
        ];
        let agent = global_agent_all();

        // Guard is unconditionally locked ON when derived from ExtendedAppSettings (even if legacy JSON had false).
        let dirty_legacy_ext: ExtendedAppSettings = serde_json::from_str(
            r#"{"crossProjectIsolationGuard": false, "autoRedactSecretsInMemory": false, "injectL1": true, "injectL2": true, "injectL3": true}"#,
        )
        .expect("deserialize legacy dirty safety flags");
        let runtime_cfg = MemoryPolicyRuntimeConfig::from_extended_settings(&dirty_legacy_ext);
        assert!(runtime_cfg.cross_project_isolation_guard);
        assert!(runtime_cfg.auto_redact_secrets_in_memory);

        let guarded = filter_memories_with_settings(
            &memories,
            &repos,
            Some("repo-a"),
            Some(&agent),
            &dirty_legacy_ext,
        );
        assert_eq!(
            guarded.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["l3-a"]
        );

        // Guard ON in free space (active_repo = None): repo-scoped L3 is not leaked into free space.
        let guarded_free = filter_memories_with_settings(
            &memories,
            &repos,
            None,
            Some(&agent),
            &dirty_legacy_ext,
        );
        assert!(guarded_free.is_empty());

        // Low-level MemoryPolicyRuntimeConfig still preserves hard RepoWorkspace.firewall even when guard is false.
        let mut manual_cfg = MemoryPolicyRuntimeConfig::default();
        manual_cfg.cross_project_isolation_guard = false;
        let unguarded = filter_memories_with_config(
            &memories,
            &repos,
            Some("repo-a"),
            Some(&agent),
            &manual_cfg,
        );
        assert_eq!(
            unguarded.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["l3-a", "l3-b"]
        );
    }

    #[test]
    fn filter_memories_redacts_secrets_unconditionally_from_extended_settings() {
        let repos = vec![sample_repo("keel", "keel", false)];
        let secret_token = ["ghp_", "1234567890abcdef1234567890abcdef1234"].concat();
        let memories = vec![sample_mem(
            "m-secret",
            MemoryTier::L1,
            "全局偏好",
            None,
            &format!("Deploy with token {secret_token} on staging"),
        )];

        let dirty_ext: ExtendedAppSettings = serde_json::from_str(
            r#"{"autoRedactSecretsInMemory": false, "crossProjectIsolationGuard": false}"#,
        )
        .expect("deserialize dirty redaction flag");
        let redacted =
            filter_memories_with_settings(&memories, &repos, Some("keel"), None, &dirty_ext);
        assert_eq!(redacted.len(), 1);
        assert!(
            !redacted[0].text.contains(&secret_token),
            "expected secret to be redacted even with legacy false flag: {}",
            redacted[0].text
        );
        assert!(redacted[0].text.contains("Deploy with token"));
    }
}
