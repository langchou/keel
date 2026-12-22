use crate::types::{
    AgentMemoryItem, GlobalAgent, KeelExtension, ProjectRun, RepoWorkspace,
};

/// Fresh ADE startup has ZERO pre-seeded fake repositories.
/// Users open their own real local project directories.
pub fn seed_repos() -> Vec<RepoWorkspace> {
    Vec::new()
}

/// Fresh ADE startup has ZERO pre-seeded default bots/agents.
/// Users create their own Bots on demand in Keel -> Bots (or add `~/.keel/agents/*.toml`).
pub fn seed_global_agents() -> (Vec<GlobalAgent>, Vec<AgentMemoryItem>) {
    (Vec::new(), Vec::new())
}

/// Only real working built-in ADE panels are seeded.
/// Additional user extensions are discovered from `~/.keel/extensions/*.toml`.
pub fn seed_extensions() -> Vec<KeelExtension> {
    vec![
        KeelExtension {
            id: "swarm-orchestrator".into(),
            name: "Swarm 多智能体协同".into(),
            category: "ADE 扩展".into(),
            author: "keel".into(),
            desc: "按隔离 Worktree 并行调度多个 ACP 智能体并在共享留言板协同".into(),
            installed: true,
            connected: None,
            panel_enabled: Some(true),
            vendor_logo: None,
        },
    ]
}

/// Fresh ADE startup has ZERO pre-seeded fake conversations.
pub fn seed_threads() -> Vec<ProjectRun> {
    Vec::new()
}
