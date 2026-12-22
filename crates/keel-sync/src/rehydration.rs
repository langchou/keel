use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::SyncError;
use crate::event::{
    truncate_utf8_bytes, EventPayload, NodeId, SkippedFile, SyncEventLog,
};
use crate::project_key::ProjectKey;

/// Strict hard byte cap for a `ContextRehydrationPack` (`32 KiB`).
pub const MAX_REHYDRATION_PACK_BYTES: usize = 32 * 1024;

/// Strict token budget ceiling (`8,000` tokens ≈ `32,000` bytes at 4 bytes/token).
pub const MAX_REHYDRATION_TOKENS: usize = 8_000;

/// Maximum verbatim tool output size retained per tool invocation (`1 KiB`).
pub const TOOL_OUTPUT_CLAMP_BYTES: usize = 1024;

/// Default number of recent verbatim conversation turns preserved in Section 4.
pub const DEFAULT_VERBATIM_TAIL_TURNS: usize = 4;

/// Section 1: Thread identity and goal metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadIdentitySection {
    pub thread_id: String,
    pub slug: String,
    pub project_key: ProjectKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swarm_goal: Option<String>,
}

/// Section 2: Rolling structured checkpoint summary covering turns before the verbatim tail.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollingSummarySection {
    pub up_to_turn: u64,
    pub summary_text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_todos: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_test_result: Option<String>,
}

/// Resolved product/architecture decision included in Section 3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedDecisionItem {
    pub decision_id: String,
    pub title: String,
    pub option_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    pub resolved_by_node: NodeId,
}

/// Pending (undispatched) inline review note included in Section 3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingNoteItem {
    pub note_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub body: String,
}

/// Tool call summary entry inside a verbatim turn (output ALWAYS clamped to `<= 1 KiB`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolOutputItem {
    pub call_id: String,
    pub tool_name: String,
    pub status: String,
    pub output: String,
}

/// Verbatim conversation turn retained in Section 4.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerbatimTurn {
    pub turn_index: u64,
    pub role: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_outputs: Vec<ToolOutputItem>,
}

/// Section 5: Exact Git snapshot & diff stat + security/size skipped files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSnapshotSection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_commit_oid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wip_commit_oid: Option<String>,
    pub diff_stat: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_files: Vec<SkippedFile>,
}

/// Section 6: Filtered 3-tier memory snippet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySnippet {
    pub memory_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_key: Option<ProjectKey>,
    pub tier: String,
    pub content: String,
}

/// Input specification for deterministically building a 6-section `ContextRehydrationPack`.
#[derive(Debug, Clone)]
pub struct RehydrationInput {
    pub identity: ThreadIdentitySection,
    pub rolling_summary: Option<RollingSummarySection>,
    pub resolved_decisions: Vec<ResolvedDecisionItem>,
    pub pending_notes: Vec<PendingNoteItem>,
    pub all_turns: Vec<VerbatimTurn>,
    pub workspace: WorkspaceSnapshotSection,
    pub memories: Vec<MemorySnippet>,
    /// When `true`, strictly blocks cross-project memories from entering Section 6.
    pub firewall: bool,
    /// Number of recent verbatim turns to retain (default `4`).
    pub verbatim_k: usize,
    /// Hard byte cap (clamped to `<= MAX_REHYDRATION_PACK_BYTES` and `<= 8,000` tokens).
    pub max_bytes: usize,
}

impl RehydrationInput {
    pub fn new(identity: ThreadIdentitySection) -> Self {
        Self {
            identity,
            rolling_summary: None,
            resolved_decisions: Vec::new(),
            pending_notes: Vec::new(),
            all_turns: Vec::new(),
            workspace: WorkspaceSnapshotSection::default(),
            memories: Vec::new(),
            firewall: false,
            verbatim_k: DEFAULT_VERBATIM_TAIL_TURNS,
            max_bytes: MAX_REHYDRATION_PACK_BYTES,
        }
    }
}

/// Deterministic 6-section ACP Context Rehydration Pack strictly bounded to `<= 32 KiB` (`8,000` tokens).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextRehydrationPack {
    pub identity: ThreadIdentitySection,
    pub rolling_summary: RollingSummarySection,
    pub resolved_decisions: Vec<ResolvedDecisionItem>,
    pub pending_notes: Vec<PendingNoteItem>,
    pub verbatim_turns: Vec<VerbatimTurn>,
    pub workspace: WorkspaceSnapshotSection,
    pub memories: Vec<MemorySnippet>,
    pub rendered_markdown: String,
    pub byte_len: usize,
    pub estimated_tokens: usize,
    pub was_compressed: bool,
}

impl ContextRehydrationPack {
    pub fn render_markdown(&self) -> &str {
        &self.rendered_markdown
    }

    pub fn byte_len(&self) -> usize {
        self.byte_len
    }

    pub fn estimated_tokens(&self) -> usize {
        self.estimated_tokens
    }
}

/// Clamps any raw tool output string to strictly `<= 1 KiB` (`TOOL_OUTPUT_CLAMP_BYTES`) on a valid UTF-8 boundary.
pub fn clamp_tool_output(raw: &str) -> String {
    clamp_with_marker(raw, TOOL_OUTPUT_CLAMP_BYTES)
}

/// Deterministic builder for `ContextRehydrationPack`.
pub struct RehydrationPackBuilder;

impl RehydrationPackBuilder {
    /// Builds a deterministic 6-section `ContextRehydrationPack` guaranteed to satisfy:
    /// - Every tool output clamped to `<= 1 KiB`
    /// - Total rendered markdown strictly `<= 32 KiB` (`<= 8,000` estimated tokens)
    /// - Firewall isolation applied to Section 6 memories
    pub fn build(input: RehydrationInput) -> ContextRehydrationPack {
        // Effective hard cap satisfies BOTH `<= 32 KiB` AND `<= 8,000` tokens (at 4 B/token = 32,000 B).
        let hard_upper = MAX_REHYDRATION_PACK_BYTES.min(MAX_REHYDRATION_TOKENS * 4);
        let effective_cap = input.max_bytes.clamp(512, hard_upper);

        // Sort turns deterministically by turn_index and clamp every tool output to <= 1 KiB.
        let mut sorted_turns = input.all_turns;
        sorted_turns.sort_by_key(|t| t.turn_index);
        for turn in &mut sorted_turns {
            for tool in &mut turn.tool_outputs {
                tool.output = clamp_tool_output(&tool.output);
            }
        }

        let k = input.verbatim_k.max(1);
        let split_at = sorted_turns.len().saturating_sub(k);
        let older_turns = &sorted_turns[..split_at];
        let mut verbatim_turns: Vec<VerbatimTurn> = sorted_turns[split_at..].to_vec();

        // Build or synthesize Section 2 (Rolling Summary).
        let mut rolling_summary = match input.rolling_summary {
            Some(existing) if !existing.summary_text.is_empty() => existing,
            Some(mut existing) => {
                existing.summary_text = synthesize_rolling_summary(older_turns);
                existing.up_to_turn = older_turns.last().map(|t| t.turn_index).unwrap_or(0);
                existing
            }
            None => RollingSummarySection {
                up_to_turn: older_turns.last().map(|t| t.turn_index).unwrap_or(0),
                summary_text: synthesize_rolling_summary(older_turns),
                key_files: Vec::new(),
                open_todos: Vec::new(),
                latest_test_result: None,
            },
        };

        let mut resolved_decisions = input.resolved_decisions;
        let mut pending_notes = input.pending_notes;
        let mut workspace = input.workspace;

        // Enforce firewall policy on Section 6 memory snippets.
        let mut memories: Vec<MemorySnippet> = input
            .memories
            .into_iter()
            .filter(|m| {
                if !input.firewall {
                    return true;
                }
                match &m.project_key {
                    Some(pk) => pk == &input.identity.project_key,
                    None => true,
                }
            })
            .collect();

        let mut was_compressed = false;
        let mut rendered = render_all_sections(
            &input.identity,
            &rolling_summary,
            &resolved_decisions,
            &pending_notes,
            &verbatim_turns,
            &workspace,
            &memories,
        );

        // Progressive deterministic budget compression passes if initial render exceeds hard cap.
        if rendered.len() > effective_cap {
            was_compressed = true;

            // Pass 1: Bound Section 6 (Memories) to <= 12% of budget.
            compress_memories(&mut memories, effective_cap / 8);
            rendered = render_all_sections(
                &input.identity,
                &rolling_summary,
                &resolved_decisions,
                &pending_notes,
                &verbatim_turns,
                &workspace,
                &memories,
            );
        }

        if rendered.len() > effective_cap {
            // Pass 2: Bound Section 4 (Verbatim turns) per-turn content & tool outputs.
            let target_tail_budget = (effective_cap * 38) / 100;
            compress_verbatim_turns(&mut verbatim_turns, target_tail_budget);
            rendered = render_all_sections(
                &input.identity,
                &rolling_summary,
                &resolved_decisions,
                &pending_notes,
                &verbatim_turns,
                &workspace,
                &memories,
            );
        }

        if rendered.len() > effective_cap {
            // Pass 3: Bound Section 5 (Diff stat, preserving skipped_files warnings).
            compress_workspace(&mut workspace, effective_cap / 6);
            rendered = render_all_sections(
                &input.identity,
                &rolling_summary,
                &resolved_decisions,
                &pending_notes,
                &verbatim_turns,
                &workspace,
                &memories,
            );
        }

        if rendered.len() > effective_cap {
            // Pass 4: Bound Section 3 (Decisions & Pending Notes).
            compress_decisions_and_notes(&mut resolved_decisions, &mut pending_notes, effective_cap / 6);
            rendered = render_all_sections(
                &input.identity,
                &rolling_summary,
                &resolved_decisions,
                &pending_notes,
                &verbatim_turns,
                &workspace,
                &memories,
            );
        }

        if rendered.len() > effective_cap {
            // Pass 5: Bound Section 2 (Rolling Summary).
            compress_rolling_summary(&mut rolling_summary, effective_cap / 6);
            rendered = render_all_sections(
                &input.identity,
                &rolling_summary,
                &resolved_decisions,
                &pending_notes,
                &verbatim_turns,
                &workspace,
                &memories,
            );
        }

        if rendered.len() > effective_cap {
            // Pass 6: Final trim across verbatim turns & memories, then absolute byte clamp.
            memories.truncate(2);
            if verbatim_turns.len() > 2 {
                let keep_from = verbatim_turns.len() - 2;
                verbatim_turns = verbatim_turns.split_off(keep_from);
            }
            compress_verbatim_turns(&mut verbatim_turns, effective_cap / 4);
            rendered = render_all_sections(
                &input.identity,
                &rolling_summary,
                &resolved_decisions,
                &pending_notes,
                &verbatim_turns,
                &workspace,
                &memories,
            );
            if rendered.len() > effective_cap {
                rendered = clamp_with_marker(&rendered, effective_cap);
            }
        }

        let byte_len = rendered.len();
        let estimated_tokens = byte_len.div_ceil(4);

        ContextRehydrationPack {
            identity: input.identity,
            rolling_summary,
            resolved_decisions,
            pending_notes,
            verbatim_turns,
            workspace,
            memories,
            rendered_markdown: rendered,
            byte_len,
            estimated_tokens,
            was_compressed,
        }
    }

    /// Projects a thread's causal events from a `SyncEventLog` directly into a
    /// deterministic `<= 32 KiB` `ContextRehydrationPack`.
    pub fn from_event_log(
        log: &SyncEventLog,
        thread_id: &str,
        fallback_project_key: ProjectKey,
        firewall: bool,
        extra_memories: Vec<MemorySnippet>,
    ) -> Result<ContextRehydrationPack, SyncError> {
        let events = log.events_for_aggregate(thread_id)?;

        let mut identity = ThreadIdentitySection {
            thread_id: thread_id.to_string(),
            slug: thread_id.to_string(),
            project_key: fallback_project_key,
            title: None,
            branch_name: None,
            pr_url: None,
            swarm_goal: None,
        };
        let mut rolling_summary: Option<RollingSummarySection> = None;
        let mut decision_titles: BTreeMap<String, String> = BTreeMap::new();
        let mut resolved_decisions: BTreeMap<String, ResolvedDecisionItem> = BTreeMap::new();
        let mut pending_notes: BTreeMap<String, PendingNoteItem> = BTreeMap::new();
        let mut turns: Vec<VerbatimTurn> = Vec::new();
        let mut workspace = WorkspaceSnapshotSection::default();
        let mut memories = extra_memories;

        for ev in events {
            match ev.payload {
                EventPayload::ThreadCreated {
                    slug,
                    project_key,
                    title,
                    branch_name,
                    swarm_goal,
                    ..
                } => {
                    identity.slug = slug;
                    identity.project_key = project_key;
                    if title.is_some() {
                        identity.title = title;
                    }
                    if branch_name.is_some() {
                        identity.branch_name = branch_name;
                    }
                    if swarm_goal.is_some() {
                        identity.swarm_goal = swarm_goal;
                    }
                }
                EventPayload::ThreadUpdated {
                    slug,
                    title,
                    branch_name,
                    pr_url,
                    swarm_goal,
                    ..
                } => {
                    if let Some(s) = slug {
                        identity.slug = s;
                    }
                    if let Some(t) = title {
                        identity.title = Some(t);
                    }
                    if let Some(b) = branch_name {
                        identity.branch_name = Some(b);
                    }
                    if let Some(p) = pr_url {
                        identity.pr_url = Some(p);
                    }
                    if let Some(g) = swarm_goal {
                        identity.swarm_goal = Some(g);
                    }
                }
                EventPayload::MessageAppended {
                    role,
                    content_inline,
                    content_blob,
                    turn_index,
                    ..
                } => {
                    let content = content_inline.unwrap_or_else(|| {
                        content_blob
                            .as_ref()
                            .and_then(|b| b.inline_preview.clone())
                            .unwrap_or_else(|| {
                                content_blob
                                    .as_ref()
                                    .map(|b| format!("[offloaded blob {} ({} bytes)]", b.uri(), b.size_bytes))
                                    .unwrap_or_default()
                            })
                    });
                    turns.push(VerbatimTurn {
                        turn_index,
                        role,
                        content,
                        tool_outputs: Vec::new(),
                    });
                }
                EventPayload::ToolSummary {
                    call_id,
                    tool_name,
                    status,
                    summary_inline,
                    ..
                } => {
                    let tool_item = ToolOutputItem {
                        call_id,
                        tool_name,
                        status,
                        output: clamp_tool_output(&summary_inline),
                    };
                    if let Some(last_turn) = turns.last_mut() {
                        last_turn.tool_outputs.push(tool_item);
                    } else {
                        turns.push(VerbatimTurn {
                            turn_index: 0,
                            role: "assistant".to_string(),
                            content: String::new(),
                            tool_outputs: vec![tool_item],
                        });
                    }
                }
                EventPayload::DecisionProposed {
                    decision_id, title, ..
                } => {
                    decision_titles.insert(decision_id, title);
                }
                EventPayload::DecisionResolved {
                    decision_id,
                    option_id,
                    rationale,
                    resolved_by_node,
                    ..
                } => {
                    let title = decision_titles
                        .get(&decision_id)
                        .cloned()
                        .unwrap_or_else(|| decision_id.clone());
                    resolved_decisions.insert(
                        decision_id.clone(),
                        ResolvedDecisionItem {
                            decision_id,
                            title,
                            option_id,
                            rationale,
                            resolved_by_node,
                        },
                    );
                }
                EventPayload::InlineNoteAdded {
                    note_id,
                    file_path,
                    line,
                    body,
                    dispatched,
                    ..
                } => {
                    if !dispatched {
                        pending_notes.insert(
                            note_id.clone(),
                            PendingNoteItem {
                                note_id,
                                file_path,
                                line,
                                body,
                            },
                        );
                    } else {
                        pending_notes.remove(&note_id);
                    }
                }
                EventPayload::WipCheckpoint {
                    base_commit_oid,
                    wip_commit_oid,
                    diff_stat,
                    skipped_files,
                    ..
                } => {
                    workspace.base_commit_oid = Some(base_commit_oid);
                    workspace.wip_commit_oid = Some(wip_commit_oid);
                    workspace.diff_stat = diff_stat;
                    workspace.skipped_files = skipped_files;
                }
                EventPayload::RehydrationCheckpoint {
                    up_to_turn,
                    summary_text,
                    key_files,
                    open_todos,
                    latest_test_result,
                    ..
                } => {
                    rolling_summary = Some(RollingSummarySection {
                        up_to_turn,
                        summary_text,
                        key_files,
                        open_todos,
                        latest_test_result,
                    });
                }
                EventPayload::MemoryUpserted {
                    memory_id,
                    project_key,
                    tier,
                    content,
                    enabled: true,
                } => {
                    memories.push(MemorySnippet {
                        memory_id,
                        project_key,
                        tier,
                        content,
                    });
                }
                _ => {}
            }
        }

        let mut input = RehydrationInput::new(identity);
        input.rolling_summary = rolling_summary;
        input.resolved_decisions = resolved_decisions.into_values().collect();
        input.pending_notes = pending_notes.into_values().collect();
        input.all_turns = turns;
        input.workspace = workspace;
        input.memories = memories;
        input.firewall = firewall;

        Ok(Self::build(input))
    }
}

fn synthesize_rolling_summary(older_turns: &[VerbatimTurn]) -> String {
    if older_turns.is_empty() {
        return "No earlier turns before the verbatim window.".to_string();
    }
    let first = older_turns.first().map(|t| t.turn_index).unwrap_or(0);
    let last = older_turns.last().map(|t| t.turn_index).unwrap_or(0);
    let mut out = format!(
        "Compressed summary of {} earlier turns (turns {}..={}):\n",
        older_turns.len(),
        first,
        last
    );

    // Deterministically sample key turns (first 2, middle 2, last 4) so summary stays concise.
    let total = older_turns.len();
    let sample_indices: Vec<usize> = if total <= 8 {
        (0..total).collect()
    } else {
        let mut idx = vec![0, 1, total / 2 - 1, total / 2, total - 4, total - 3, total - 2, total - 1];
        idx.sort_unstable();
        idx.dedup();
        idx
    };

    for i in sample_indices {
        let t = &older_turns[i];
        let one_line = t.content.replace('\n', " ");
        let snippet = clamp_with_marker(&one_line, 160);
        out.push_str(&format!("- [turn {} | {}] {}\n", t.turn_index, t.role, snippet));
    }
    out
}

fn render_all_sections(
    identity: &ThreadIdentitySection,
    rolling: &RollingSummarySection,
    decisions: &[ResolvedDecisionItem],
    notes: &[PendingNoteItem],
    verbatim: &[VerbatimTurn],
    workspace: &WorkspaceSnapshotSection,
    memories: &[MemorySnippet],
) -> String {
    let mut s = String::with_capacity(8192);

    // Section 1: Thread Identity
    s.push_str("# Keel Context Rehydration Pack\n\n");
    s.push_str("## 1. Thread Identity\n");
    s.push_str(&format!("- thread_id: {}\n", identity.thread_id));
    s.push_str(&format!("- slug: {}\n", identity.slug));
    s.push_str(&format!("- project_key: {}\n", identity.project_key));
    if let Some(ref title) = identity.title {
        s.push_str(&format!("- title: {title}\n"));
    }
    if let Some(ref branch) = identity.branch_name {
        s.push_str(&format!("- branch: {branch}\n"));
    }
    if let Some(ref pr) = identity.pr_url {
        s.push_str(&format!("- pr_url: {pr}\n"));
    }
    if let Some(ref goal) = identity.swarm_goal {
        s.push_str(&format!("- goal: {goal}\n"));
    }

    // Section 2: Rolling Summary
    s.push_str("\n## 2. Rolling Summary\n");
    s.push_str(&format!("(up_to_turn={})\n", rolling.up_to_turn));
    s.push_str(&rolling.summary_text);
    if !rolling.summary_text.ends_with('\n') {
        s.push('\n');
    }
    if !rolling.key_files.is_empty() {
        s.push_str(&format!("- key_files: {}\n", rolling.key_files.join(", ")));
    }
    if !rolling.open_todos.is_empty() {
        s.push_str("- open_todos:\n");
        for todo in &rolling.open_todos {
            s.push_str(&format!("  - {todo}\n"));
        }
    }
    if let Some(ref test_res) = rolling.latest_test_result {
        s.push_str(&format!("- latest_test_result: {test_res}\n"));
    }

    // Section 3: Resolved Decisions & Pending Inline Notes
    s.push_str("\n## 3. Resolved Decisions & Pending Notes\n");
    if decisions.is_empty() && notes.is_empty() {
        s.push_str("(none)\n");
    } else {
        for d in decisions {
            s.push_str(&format!(
                "- [decision {}] {}: chosen `{}` (by {})\n",
                d.decision_id, d.title, d.option_id, d.resolved_by_node
            ));
            if let Some(ref rationale) = d.rationale {
                s.push_str(&format!("  rationale: {rationale}\n"));
            }
        }
        for n in notes {
            let loc = match (&n.file_path, n.line) {
                (Some(p), Some(l)) => format!("{p}:{l}"),
                (Some(p), None) => p.clone(),
                _ => "general".to_string(),
            };
            s.push_str(&format!("- [note {} @ {}] {}\n", n.note_id, loc, n.body));
        }
    }

    // Section 4: Recent Verbatim Turns (with <= 1 KiB clamped tool outputs)
    s.push_str("\n## 4. Recent Verbatim Turns\n");
    if verbatim.is_empty() {
        s.push_str("(none)\n");
    } else {
        for t in verbatim {
            s.push_str(&format!("### Turn {} ({})\n", t.turn_index, t.role));
            s.push_str(&t.content);
            if !t.content.ends_with('\n') {
                s.push('\n');
            }
            for tool in &t.tool_outputs {
                let clamped = clamp_tool_output(&tool.output);
                s.push_str(&format!(
                    "- tool `{}` [{} | {}]: {}\n",
                    tool.tool_name, tool.call_id, tool.status, clamped
                ));
            }
        }
    }

    // Section 5: Workspace Snapshot & Diff Stat + Skipped Files
    s.push_str("\n## 5. Workspace Snapshot & Diff Stat\n");
    if let Some(ref base) = workspace.base_commit_oid {
        s.push_str(&format!("- base_commit_oid: {base}\n"));
    }
    if let Some(ref wip) = workspace.wip_commit_oid {
        s.push_str(&format!("- wip_commit_oid: {wip}\n"));
    }
    if workspace.diff_stat.trim().is_empty() {
        s.push_str("- diff_stat: (clean)\n");
    } else {
        s.push_str("```diff\n");
        s.push_str(&workspace.diff_stat);
        if !workspace.diff_stat.ends_with('\n') {
            s.push('\n');
        }
        s.push_str("```\n");
    }
    if !workspace.skipped_files.is_empty() {
        s.push_str("- skipped_files (intentionally omitted by Shadow WIP guard):\n");
        for sf in &workspace.skipped_files {
            s.push_str(&format!("  - `{}` ({:?})\n", sf.path, sf.reason));
        }
    }

    // Section 6: Memory Snippets
    s.push_str("\n## 6. Relevant Memory Snippets\n");
    if memories.is_empty() {
        s.push_str("(none)\n");
    } else {
        for m in memories {
            s.push_str(&format!("- [{} | {}] {}\n", m.tier, m.memory_id, m.content));
        }
    }

    s
}

fn compress_memories(memories: &mut Vec<MemorySnippet>, budget_bytes: usize) {
    let mut used = 0usize;
    let mut kept = Vec::new();
    let per_item_cap = (budget_bytes / 4).max(160);
    for mut m in memories.drain(..) {
        m.content = clamp_with_marker(&m.content, per_item_cap);
        let cost = m.content.len() + m.memory_id.len() + m.tier.len() + 16;
        if used + cost > budget_bytes {
            break;
        }
        used += cost;
        kept.push(m);
    }
    *memories = kept;
}

fn compress_verbatim_turns(turns: &mut [VerbatimTurn], budget_bytes: usize) {
    if turns.is_empty() {
        return;
    }
    let per_turn_cap = (budget_bytes / turns.len()).max(256);
    for turn in turns.iter_mut() {
        // Reserve room for clamped tool outputs while keeping turn body concise.
        let tool_cap_each = if turn.tool_outputs.is_empty() {
            0
        } else {
            (per_turn_cap / 3 / turn.tool_outputs.len())
                .clamp(96, TOOL_OUTPUT_CLAMP_BYTES)
        };
        if turn.tool_outputs.len() > 4 {
            turn.tool_outputs.truncate(4);
        }
        let mut tool_bytes = 0usize;
        for tool in &mut turn.tool_outputs {
            tool.output = clamp_with_marker(&tool.output, tool_cap_each.min(TOOL_OUTPUT_CLAMP_BYTES));
            tool_bytes += tool.output.len() + 48;
        }
        let body_budget = per_turn_cap.saturating_sub(tool_bytes).max(160);
        turn.content = clamp_with_marker(&turn.content, body_budget);
    }
}

fn compress_workspace(workspace: &mut WorkspaceSnapshotSection, budget_bytes: usize) {
    let skipped_reserve = (workspace.skipped_files.len() * 48).min(budget_bytes / 2);
    let diff_budget = budget_bytes.saturating_sub(skipped_reserve).max(256);
    if workspace.diff_stat.len() > diff_budget {
        workspace.diff_stat = clamp_with_marker(&workspace.diff_stat, diff_budget);
    }
    if workspace.skipped_files.len() > 32 {
        workspace.skipped_files.truncate(32);
    }
}

fn compress_decisions_and_notes(
    decisions: &mut Vec<ResolvedDecisionItem>,
    notes: &mut Vec<PendingNoteItem>,
    budget_bytes: usize,
) {
    let half = (budget_bytes / 2).max(256);
    if decisions.len() > 16 {
        let keep_from = decisions.len() - 16;
        *decisions = decisions.split_off(keep_from);
    }
    let dec_cap = (half / decisions.len().max(1)).max(96);
    for d in decisions.iter_mut() {
        d.title = clamp_with_marker(&d.title, dec_cap / 2);
        if let Some(ref mut r) = d.rationale {
            *r = clamp_with_marker(r, dec_cap / 2);
        }
    }

    if notes.len() > 16 {
        let keep_from = notes.len() - 16;
        *notes = notes.split_off(keep_from);
    }
    let note_cap = (half / notes.len().max(1)).max(96);
    for n in notes.iter_mut() {
        n.body = clamp_with_marker(&n.body, note_cap);
    }
}

fn compress_rolling_summary(rolling: &mut RollingSummarySection, budget_bytes: usize) {
    rolling.summary_text = clamp_with_marker(&rolling.summary_text, budget_bytes.max(256));
    if rolling.key_files.len() > 16 {
        rolling.key_files.truncate(16);
    }
    if rolling.open_todos.len() > 10 {
        rolling.open_todos.truncate(10);
    }
    if let Some(ref mut test_res) = rolling.latest_test_result {
        *test_res = clamp_with_marker(test_res, 256);
    }
}

/// Truncates `text` to strictly `<= max_bytes` UTF-8 bytes with a clear truncation marker.
fn clamp_with_marker(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let omitted = text.len().saturating_sub(max_bytes);
    let marker = format!(" [... truncated {omitted} bytes]");
    if max_bytes <= marker.len() {
        return truncate_utf8_bytes(text, max_bytes);
    }
    let keep = max_bytes - marker.len();
    let prefix = truncate_utf8_bytes(text, keep);
    let mut result = format!("{prefix}{marker}");
    if result.len() > max_bytes {
        result = truncate_utf8_bytes(&result, max_bytes);
    }
    result
}
