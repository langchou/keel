use crate::state::AppState;
use crate::traits::StoreApi;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use tauri::State;

const MAX_RULE_SKILL_BYTES: usize = 1024 * 1024; // 1 MiB
const MAX_RULES_SCAN_DEPTH: usize = 3;
const DEFAULT_HOOK_TIMEOUT_MS: u64 = 10_000;
const MIN_HOOK_TIMEOUT_MS: u64 = 500;
const MAX_HOOK_TIMEOUT_MS: u64 = 300_000;

fn default_true() -> bool {
    true
}

fn default_hook_timeout_ms() -> u64 {
    DEFAULT_HOOK_TIMEOUT_MS
}

fn open_db(data_dir: &Path) -> Result<Connection, String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|e| format!("failed to create data dir {}: {e}", data_dir.display()))?;
    let db_path = data_dir.join("keel.db");
    let conn = Connection::open(&db_path)
        .map_err(|e| format!("failed to open SQLite database {}: {e}", db_path.display()))?;
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        PRAGMA synchronous = NORMAL;
        PRAGMA busy_timeout = 5000;

        CREATE TABLE IF NOT EXISTS lifecycle_hooks (
            id TEXT PRIMARY KEY,
            event TEXT NOT NULL CHECK (event IN ('PreToolUse', 'PostToolUse', 'OnTurnComplete')),
            name TEXT NOT NULL DEFAULT '',
            matcher TEXT NOT NULL DEFAULT '',
            command TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            repo_id TEXT,
            timeout_ms INTEGER NOT NULL DEFAULT 10000,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_lifecycle_hooks_event_repo
            ON lifecycle_hooks(event, repo_id);
        "#,
    )
    .map_err(|e| format!("failed to initialize lifecycle_hooks table: {e}"))?;
    Ok(conn)
}

/* =========================================================================
 * 1. Workspace & Global Rules / Skills Discovery & Confined Read/Write
 * ========================================================================= */

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuleOrSkillEntry {
    pub id: String,
    pub name: String,
    /// `"rule"` | `"skill"`
    pub kind: String,
    /// `"workspace"` | `"global"`
    pub scope: String,
    pub path: String,
    pub relative_path: String,
    pub exists: bool,
    #[serde(default)]
    pub description: Option<String>,
    pub size_bytes: u64,
    #[serde(default)]
    pub modified_at: Option<String>,
    pub source_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RulesAndSkillsInventory {
    pub repo_path: Option<String>,
    pub rules: Vec<RuleOrSkillEntry>,
    pub skills: Vec<RuleOrSkillEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleOrSkillDocument {
    pub path: String,
    pub name: String,
    /// `"rule"` | `"skill"`
    pub kind: String,
    /// `"workspace"` | `"global"`
    pub scope: String,
    pub exists: bool,
    pub content: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub modified_at: Option<String>,
}

#[derive(Debug, Clone)]
struct ValidatedTarget {
    resolved_path: PathBuf,
    kind: &'static str,
    scope: &'static str,
    display_name: String,
}

fn expand_tilde_with_home(raw: &str, home: Option<&Path>) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        if let Some(h) = home {
            let suffix = trimmed
                .trim_start_matches('~')
                .trim_start_matches(['/', '\\']);
            return if suffix.is_empty() {
                h.to_path_buf()
            } else {
                h.join(suffix)
            };
        }
    }
    PathBuf::from(trimmed)
}

fn has_parent_dir_component(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::ParentDir))
}

fn format_modified_at(meta: &std::fs::Metadata) -> Option<String> {
    let modified = meta.modified().ok()?;
    let dt: chrono::DateTime<chrono::Utc> = modified.into();
    Some(dt.to_rfc3339())
}

fn to_slash_relative(root: &Path, target: &Path) -> Option<Vec<String>> {
    let rel = target.strip_prefix(root).ok()?;
    let mut parts = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => parts.push(seg.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(parts)
}

fn is_markdown_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".md") && lower.len() > 3 && !name.starts_with('.')
}

/// Verifies `candidate` stays strictly within `canonical_root` with no symlink escapes,
/// even when the target file or intermediate directories do not exist yet.
fn resolve_confined_under_root(
    canonical_root: &Path,
    candidate: &Path,
) -> Result<PathBuf, String> {
    if has_parent_dir_component(candidate) {
        return Err("path confinement blocked: parent directory traversal ('..') is forbidden".to_string());
    }

    // Check direct symlink metadata on the target first (catches dangling symlinks too).
    if let Ok(sym_meta) = std::fs::symlink_metadata(candidate) {
        if sym_meta.file_type().is_symlink() {
            let canonical_target = std::fs::canonicalize(candidate).map_err(|_| {
                format!(
                    "path confinement blocked: cannot resolve symlink '{}'",
                    candidate.display()
                )
            })?;
            if !canonical_target.starts_with(canonical_root) {
                return Err(format!(
                    "path confinement blocked: symlink escapes allowed root ({})",
                    canonical_target.display()
                ));
            }
            if canonical_target.is_dir() {
                return Err(format!(
                    "path confinement blocked: target is a directory ({})",
                    canonical_target.display()
                ));
            }
            return Ok(canonical_target);
        }
    }

    if candidate.exists() {
        let canonical_target = std::fs::canonicalize(candidate)
            .map_err(|e| format!("failed to canonicalize {}: {e}", candidate.display()))?;
        if !canonical_target.starts_with(canonical_root) {
            return Err(format!(
                "path confinement blocked: target escapes allowed root ({})",
                canonical_target.display()
            ));
        }
        if canonical_target.is_dir() {
            return Err(format!(
                "path confinement blocked: target is a directory ({})",
                canonical_target.display()
            ));
        }
        return Ok(canonical_target);
    }

    // Target does not exist yet: walk up to the deepest existing ancestor, canonicalize it,
    // verify it stays inside `canonical_root`, and re-append only normal path components.
    let mut missing_tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = candidate;
    let canonical_existing = loop {
        if let Ok(sym_meta) = std::fs::symlink_metadata(cursor) {
            if sym_meta.file_type().is_symlink() {
                let resolved = std::fs::canonicalize(cursor).map_err(|_| {
                    format!(
                        "path confinement blocked: broken ancestor symlink '{}'",
                        cursor.display()
                    )
                })?;
                break resolved;
            }
        }
        if cursor.exists() {
            break std::fs::canonicalize(cursor)
                .map_err(|e| format!("failed to canonicalize ancestor {}: {e}", cursor.display()))?;
        }
        let Some(name) = cursor.file_name() else {
            return Err("path confinement blocked: cannot resolve ancestor directory".to_string());
        };
        missing_tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            return Err("path confinement blocked: invalid parent path".to_string());
        };
        cursor = parent;
    };

    if !canonical_existing.starts_with(canonical_root) {
        return Err(format!(
            "path confinement blocked: ancestor escapes allowed root ({})",
            canonical_existing.display()
        ));
    }

    let mut rebuilt = canonical_existing;
    for seg in missing_tail.into_iter().rev() {
        rebuilt.push(seg);
    }
    Ok(rebuilt)
}

/// Matches a relative path (as slash segments) against allowed workspace rule/skill locations:
/// - `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`
/// - `.agents/rules/<...>/<name>.md`
/// - `.agents/skills/<skill_name>/SKILL.md`
fn classify_workspace_rel(parts: &[String]) -> Option<(&'static str, String)> {
    match parts {
        [file] if matches!(file.as_str(), "AGENTS.md" | "CLAUDE.md" | "GEMINI.md") => {
            Some(("rule", file.clone()))
        }
        [dot_agents, rules, rest @ ..]
            if dot_agents == ".agents" && rules == "rules" && !rest.is_empty() && rest.len() <= MAX_RULES_SCAN_DEPTH + 1 =>
        {
            let filename = rest.last()?;
            if is_markdown_filename(filename) && rest.iter().all(|s| !s.is_empty() && s != "." && s != "..") {
                Some(("rule", rest.join("/")))
            } else {
                None
            }
        }
        [dot_dir, skills, skill_dir, file]
            if (dot_dir == ".agents" || dot_dir == ".claude")
                && skills == "skills"
                && !skill_dir.is_empty()
                && !skill_dir.starts_with('.')
                && file == "SKILL.md" =>
        {
            Some(("skill", skill_dir.clone()))
        }
        _ => None,
    }
}

/// Matches a relative path under `$HOME` against allowed global rule/skill locations:
/// - `.gemini/GEMINI.md`
/// - `.claude/CLAUDE.md`
/// - `.agents/AGENTS.md`
/// - `.agents/rules/<...>/<name>.md`
/// - `.gemini/skills/<skill_name>/SKILL.md`
/// - `.gemini/config/skills/<skill_name>/SKILL.md`
/// - `.agents/skills/<skill_name>/SKILL.md`
fn classify_global_rel(parts: &[String]) -> Option<(&'static str, String)> {
    match parts {
        [dir, file] if dir == ".gemini" && file == "GEMINI.md" => {
            Some(("rule", "~/.gemini/GEMINI.md".to_string()))
        }
        [dir, file] if dir == ".claude" && file == "CLAUDE.md" => {
            Some(("rule", "~/.claude/CLAUDE.md".to_string()))
        }
        [dir, file] if dir == ".agents" && file == "AGENTS.md" => {
            Some(("rule", "~/.agents/AGENTS.md".to_string()))
        }
        [dot_agents, rules, rest @ ..]
            if dot_agents == ".agents" && rules == "rules" && !rest.is_empty() && rest.len() <= MAX_RULES_SCAN_DEPTH + 1 =>
        {
            let filename = rest.last()?;
            if is_markdown_filename(filename) && rest.iter().all(|s| !s.is_empty() && s != "." && s != "..") {
                Some(("rule", format!("~/.agents/rules/{}", rest.join("/"))))
            } else {
                None
            }
        }
        [dir, skills, skill_dir, file]
            if (dir == ".gemini" || dir == ".agents" || dir == ".claude")
                && skills == "skills"
                && !skill_dir.is_empty()
                && !skill_dir.starts_with('.')
                && file == "SKILL.md" =>
        {
            Some(("skill", skill_dir.clone()))
        }
        [gemini, config, skills, skill_dir, file]
            if gemini == ".gemini"
                && config == "config"
                && skills == "skills"
                && !skill_dir.is_empty()
                && !skill_dir.starts_with('.')
                && file == "SKILL.md" =>
        {
            Some(("skill", skill_dir.clone()))
        }
        _ => None,
    }
}

fn validate_allowed_rule_or_skill_path(
    raw_path: &str,
    repo_roots: &[PathBuf],
    home_dir: Option<&Path>,
) -> Result<ValidatedTarget, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("rule or skill path must not be empty".to_string());
    }
    if trimmed.contains('\0') {
        return Err("rule or skill path contains invalid NUL byte".to_string());
    }

    let expanded = expand_tilde_with_home(trimmed, home_dir);
    if has_parent_dir_component(&expanded) {
        return Err(
            "path confinement blocked: parent directory traversal ('..') is not allowed".to_string(),
        );
    }

    // 1. Check workspace roots first (supports both relative paths under primary repo_root and absolute paths).
    for root in repo_roots {
        let Ok(canonical_root) = std::fs::canonicalize(root) else {
            continue;
        };
        if !canonical_root.is_dir() {
            continue;
        }
        let candidate = if expanded.is_absolute() {
            expanded.clone()
        } else {
            canonical_root.join(&expanded)
        };
        // Fast pre-check before touching filesystem errors for unrelated roots.
        let Ok(resolved) = resolve_confined_under_root(&canonical_root, &candidate) else {
            continue;
        };
        let Some(parts) = to_slash_relative(&canonical_root, &resolved) else {
            continue;
        };
        if let Some((kind, display_name)) = classify_workspace_rel(&parts) {
            return Ok(ValidatedTarget {
                resolved_path: resolved,
                kind,
                scope: "workspace",
                display_name,
            });
        }
    }

    // 2. Check global allowed paths under `$HOME`.
    if let Some(home) = home_dir {
        if let Ok(canonical_home) = std::fs::canonicalize(home) {
            if expanded.is_absolute() {
                if let Ok(resolved) = resolve_confined_under_root(&canonical_home, &expanded) {
                    if let Some(parts) = to_slash_relative(&canonical_home, &resolved) {
                        if let Some((kind, display_name)) = classify_global_rel(&parts) {
                            return Ok(ValidatedTarget {
                                resolved_path: resolved,
                                kind,
                                scope: "global",
                                display_name,
                            });
                        }
                    }
                }
            }
        }
    }

    Err(format!(
        "path confinement blocked: '{}' is not an allowed workspace or global rule/skill file",
        trimmed
    ))
}

fn parse_skill_frontmatter(content: &str) -> (Option<String>, Option<String>) {
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;

    let trimmed = content.trim_start();
    if let Some(rest) = trimmed.strip_prefix("---") {
        if let Some(end_idx) = rest.find("\n---") {
            let fm = &rest[..end_idx];
            for line in fm.lines() {
                let l = line.trim();
                if let Some(val) = l.strip_prefix("name:") {
                    let cleaned = val.trim().trim_matches(|c| c == '"' || c == '\'').trim();
                    if !cleaned.is_empty() {
                        name = Some(cleaned.to_string());
                    }
                } else if let Some(val) = l.strip_prefix("description:") {
                    let cleaned = val.trim().trim_matches(|c| c == '"' || c == '\'').trim();
                    if !cleaned.is_empty() {
                        description = Some(cleaned.to_string());
                    }
                }
            }
        }
    }

    if description.is_none() {
        for line in content.lines() {
            let l = line.trim();
            if l.is_empty() || l == "---" || l.starts_with('#') || l.starts_with("name:") {
                continue;
            }
            if l.starts_with("description:") {
                continue;
            }
            let summary: String = l.chars().take(160).collect();
            if !summary.is_empty() {
                description = Some(summary);
                break;
            }
        }
    }

    (name, description)
}

fn read_first_summary_line(path: &Path) -> Option<String> {
    let content = std::fs::read_to_string(path).ok()?;
    for line in content.lines() {
        let l = line.trim().trim_start_matches('#').trim();
        if !l.is_empty() && l != "---" {
            return Some(l.chars().take(160).collect());
        }
    }
    None
}

fn make_rule_entry(
    id: String,
    name: String,
    scope: &str,
    path: PathBuf,
    relative_path: String,
    source_label: &str,
) -> RuleOrSkillEntry {
    let meta = std::fs::metadata(&path).ok();
    let exists = meta.as_ref().map(|m| m.is_file()).unwrap_or(false);
    let size_bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let modified_at = meta.as_ref().and_then(format_modified_at);
    let description = if exists {
        read_first_summary_line(&path)
    } else {
        None
    };

    RuleOrSkillEntry {
        id,
        name,
        kind: "rule".to_string(),
        scope: scope.to_string(),
        path: path.display().to_string(),
        relative_path,
        exists,
        description,
        size_bytes,
        modified_at,
        source_label: source_label.to_string(),
    }
}

fn scan_markdown_rules_dir(
    root_for_rel: &Path,
    dir: &Path,
    depth: usize,
    scope: &str,
    source_label: &str,
    seen_paths: &mut HashSet<PathBuf>,
    out: &mut Vec<RuleOrSkillEntry>,
) {
    if depth > MAX_RULES_SCAN_DEPTH || !dir.is_dir() {
        return;
    }
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<std::fs::DirEntry> = read_dir.flatten().collect();
    entries.sort_by_key(|e| e.file_name().to_string_lossy().to_ascii_lowercase());

    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            scan_markdown_rules_dir(
                root_for_rel,
                &path,
                depth + 1,
                scope,
                source_label,
                seen_paths,
                out,
            );
        } else if ft.is_file() && is_markdown_filename(&name) {
            let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if !seen_paths.insert(canonical.clone()) {
                continue;
            }
            let rel = to_slash_relative(root_for_rel, &canonical)
                .map(|parts| parts.join("/"))
                .unwrap_or_else(|| name.clone());
            out.push(make_rule_entry(
                format!("{scope}:rule:{rel}"),
                name,
                scope,
                canonical,
                rel,
                source_label,
            ));
        }
    }
}

fn scan_skills_dir(
    skills_root: &Path,
    scope: &str,
    source_label: &str,
    seen_paths: &mut HashSet<PathBuf>,
    out: &mut Vec<RuleOrSkillEntry>,
) {
    let Ok(canonical_skills_root) = std::fs::canonicalize(skills_root) else {
        return;
    };
    if !canonical_skills_root.is_dir() {
        return;
    }
    let Ok(read_dir) = std::fs::read_dir(&canonical_skills_root) else {
        return;
    };
    let mut children: Vec<std::fs::DirEntry> = read_dir.flatten().collect();
    children.sort_by_key(|e| e.file_name().to_string_lossy().to_ascii_lowercase());

    for entry in children {
        let dir_name = entry.file_name().to_string_lossy().into_owned();
        if dir_name.is_empty() || dir_name.starts_with('.') {
            continue;
        }
        let child_path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        let skill_file = child_path.join("SKILL.md");
        if !skill_file.is_file() {
            continue;
        }
        if std::fs::symlink_metadata(&skill_file)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            continue;
        }
        let Ok(canonical_file) = std::fs::canonicalize(&skill_file) else {
            continue;
        };
        if !canonical_file.starts_with(&canonical_skills_root) {
            continue;
        }
        if !seen_paths.insert(canonical_file.clone()) {
            continue;
        }

        let meta = std::fs::metadata(&canonical_file).ok();
        let size_bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let modified_at = meta.as_ref().and_then(format_modified_at);
        let content = std::fs::read_to_string(&canonical_file).unwrap_or_default();
        let (fm_name, description) = parse_skill_frontmatter(&content);
        let display_name = fm_name.unwrap_or_else(|| dir_name.clone());

        out.push(RuleOrSkillEntry {
            id: format!("{scope}:skill:{source_label}:{dir_name}"),
            name: display_name,
            kind: "skill".to_string(),
            scope: scope.to_string(),
            path: canonical_file.display().to_string(),
            relative_path: format!("{dir_name}/SKILL.md"),
            exists: true,
            description,
            size_bytes,
            modified_at,
            source_label: source_label.to_string(),
        });
    }
}

pub fn list_rules_and_skills_in(
    repo_path: Option<&str>,
    home_dir: Option<&Path>,
) -> Result<RulesAndSkillsInventory, String> {
    let mut rules = Vec::new();
    let mut skills = Vec::new();
    let mut seen_rule_paths: HashSet<PathBuf> = HashSet::new();
    let mut seen_skill_paths: HashSet<PathBuf> = HashSet::new();
    let mut canonical_repo_str: Option<String> = None;

    // 1. Workspace rules & skills
    if let Some(raw_repo) = repo_path.map(str::trim).filter(|s| !s.is_empty()) {
        let expanded = expand_tilde_with_home(raw_repo, home_dir);
        if let Ok(canonical_repo) = std::fs::canonicalize(&expanded) {
            if canonical_repo.is_dir() {
                canonical_repo_str = Some(canonical_repo.display().to_string());

                for file_name in ["AGENTS.md", "CLAUDE.md", "GEMINI.md"] {
                    let p = canonical_repo.join(file_name);
                    let dedup_key = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
                    seen_rule_paths.insert(dedup_key);
                    rules.push(make_rule_entry(
                        format!("workspace:rule:{file_name}"),
                        file_name.to_string(),
                        "workspace",
                        p,
                        file_name.to_string(),
                        "Workspace Root",
                    ));
                }

                let ws_rules_dir = canonical_repo.join(".agents").join("rules");
                scan_markdown_rules_dir(
                    &canonical_repo,
                    &ws_rules_dir,
                    0,
                    "workspace",
                    ".agents/rules",
                    &mut seen_rule_paths,
                    &mut rules,
                );

                let ws_skills_dir = canonical_repo.join(".agents").join("skills");
                scan_skills_dir(
                    &ws_skills_dir,
                    "workspace",
                    ".agents/skills",
                    &mut seen_skill_paths,
                    &mut skills,
                );

                let ws_claude_skills_dir = canonical_repo.join(".claude").join("skills");
                scan_skills_dir(
                    &ws_claude_skills_dir,
                    "workspace",
                    ".claude/skills",
                    &mut seen_skill_paths,
                    &mut skills,
                );
            }
        }
    }

    // 2. Global rules & skills
    if let Some(home) = home_dir {
        let gemini_md = home.join(".gemini").join("GEMINI.md");
        rules.push(make_rule_entry(
            "global:rule:gemini".to_string(),
            "GEMINI.md".to_string(),
            "global",
            gemini_md,
            "~/.gemini/GEMINI.md".to_string(),
            "~/.gemini",
        ));

        let claude_md = home.join(".claude").join("CLAUDE.md");
        rules.push(make_rule_entry(
            "global:rule:claude".to_string(),
            "CLAUDE.md".to_string(),
            "global",
            claude_md,
            "~/.claude/CLAUDE.md".to_string(),
            "~/.claude",
        ));

        let global_agents_md = home.join(".agents").join("AGENTS.md");
        if global_agents_md.is_file() {
            rules.push(make_rule_entry(
                "global:rule:agents".to_string(),
                "AGENTS.md".to_string(),
                "global",
                global_agents_md,
                "~/.agents/AGENTS.md".to_string(),
                "~/.agents",
            ));
        }

        let global_rules_dir = home.join(".agents").join("rules");
        scan_markdown_rules_dir(
            home,
            &global_rules_dir,
            0,
            "global",
            "~/.agents/rules",
            &mut seen_rule_paths,
            &mut rules,
        );

        let global_skill_roots = [
            (home.join(".gemini").join("skills"), "~/.gemini/skills"),
            (
                home.join(".gemini").join("config").join("skills"),
                "~/.gemini/config/skills",
            ),
            (home.join(".agents").join("skills"), "~/.agents/skills"),
            (home.join(".claude").join("skills"), "~/.claude/skills"),
        ];
        for (dir, label) in global_skill_roots {
            scan_skills_dir(&dir, "global", label, &mut seen_skill_paths, &mut skills);
        }
    }

    Ok(RulesAndSkillsInventory {
        repo_path: canonical_repo_str,
        rules,
        skills,
    })
}

pub fn read_rule_or_skill_in(
    path: &str,
    repo_roots: &[PathBuf],
    home_dir: Option<&Path>,
) -> Result<RuleOrSkillDocument, String> {
    let target = validate_allowed_rule_or_skill_path(path, repo_roots, home_dir)?;
    if !target.resolved_path.exists() {
        return Ok(RuleOrSkillDocument {
            path: target.resolved_path.display().to_string(),
            name: target.display_name,
            kind: target.kind.to_string(),
            scope: target.scope.to_string(),
            exists: false,
            content: String::new(),
            size_bytes: 0,
            modified_at: None,
        });
    }

    let meta = std::fs::metadata(&target.resolved_path)
        .map_err(|e| format!("failed to stat {}: {e}", target.resolved_path.display()))?;
    if meta.len() as usize > MAX_RULE_SKILL_BYTES {
        return Err(format!(
            "file exceeds maximum allowed size ({} bytes > {} bytes)",
            meta.len(),
            MAX_RULE_SKILL_BYTES
        ));
    }

    let content = std::fs::read_to_string(&target.resolved_path)
        .map_err(|e| format!("failed to read {}: {e}", target.resolved_path.display()))?;

    Ok(RuleOrSkillDocument {
        path: target.resolved_path.display().to_string(),
        name: target.display_name,
        kind: target.kind.to_string(),
        scope: target.scope.to_string(),
        exists: true,
        size_bytes: meta.len(),
        modified_at: format_modified_at(&meta),
        content,
    })
}

pub fn save_rule_or_skill_in(
    path: &str,
    content: &str,
    repo_roots: &[PathBuf],
    home_dir: Option<&Path>,
) -> Result<RuleOrSkillDocument, String> {
    if content.len() > MAX_RULE_SKILL_BYTES {
        return Err(format!(
            "content exceeds maximum allowed size ({} bytes > {} bytes)",
            content.len(),
            MAX_RULE_SKILL_BYTES
        ));
    }

    let target = validate_allowed_rule_or_skill_path(path, repo_roots, home_dir)?;
    if let Some(parent) = target.resolved_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            format!(
                "failed to create directory {} for rule/skill: {e}",
                parent.display()
            )
        })?;
    }

    // Re-verify confinement right before writing (prevents TOCTOU / symlink swaps).
    let rechecked = validate_allowed_rule_or_skill_path(
        &target.resolved_path.to_string_lossy(),
        repo_roots,
        home_dir,
    )?;

    std::fs::write(&rechecked.resolved_path, content.as_bytes()).map_err(|e| {
        format!(
            "failed to write rule/skill file {}: {e}",
            rechecked.resolved_path.display()
        )
    })?;

    let meta = std::fs::metadata(&rechecked.resolved_path).ok();
    Ok(RuleOrSkillDocument {
        path: rechecked.resolved_path.display().to_string(),
        name: rechecked.display_name,
        kind: rechecked.kind.to_string(),
        scope: rechecked.scope.to_string(),
        exists: true,
        size_bytes: content.len() as u64,
        modified_at: meta.as_ref().and_then(format_modified_at),
        content: content.to_string(),
    })
}

fn collect_repo_roots(
    explicit_repo_path: Option<&str>,
    registered_repo_paths: Vec<String>,
    home_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut seen = HashSet::new();
    if let Some(rp) = explicit_repo_path.map(str::trim).filter(|s| !s.is_empty()) {
        let p = expand_tilde_with_home(rp, home_dir);
        if seen.insert(p.clone()) {
            roots.push(p);
        }
    }
    for rp in registered_repo_paths {
        let trimmed = rp.trim();
        if trimmed.is_empty() {
            continue;
        }
        let p = expand_tilde_with_home(trimmed, home_dir);
        if seen.insert(p.clone()) {
            roots.push(p);
        }
    }
    roots
}

#[tauri::command]
pub async fn list_rules_and_skills(
    repo_path: Option<String>,
) -> Result<RulesAndSkillsInventory, String> {
    tokio::task::spawn_blocking(move || {
        let home = dirs::home_dir();
        list_rules_and_skills_in(repo_path.as_deref(), home.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn read_rule_or_skill(
    state: State<'_, AppState>,
    path: String,
    repo_path: Option<String>,
) -> Result<RuleOrSkillDocument, String> {
    let registered: Vec<String> = state
        .store
        .list_repos()
        .map(|repos| repos.into_iter().map(|r| r.path).collect())
        .unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        let home = dirs::home_dir();
        let roots = collect_repo_roots(repo_path.as_deref(), registered, home.as_deref());
        read_rule_or_skill_in(&path, &roots, home.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn save_rule_or_skill(
    state: State<'_, AppState>,
    path: String,
    content: String,
    repo_path: Option<String>,
) -> Result<RuleOrSkillDocument, String> {
    let registered: Vec<String> = state
        .store
        .list_repos()
        .map(|repos| repos.into_iter().map(|r| r.path).collect())
        .unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        let home = dirs::home_dir();
        let roots = if repo_path.as_deref().map(str::trim).filter(|s| !s.is_empty()).is_some() {
            // When explicit `repo_path` is provided, confine workspace writes strictly to that repo.
            collect_repo_roots(repo_path.as_deref(), Vec::new(), home.as_deref())
        } else {
            collect_repo_roots(None, registered, home.as_deref())
        };
        save_rule_or_skill_in(&path, &content, &roots, home.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
}

/* =========================================================================
 * 2. Lifecycle Hooks Persistence (`PreToolUse`, `PostToolUse`, `OnTurnComplete`)
 * ========================================================================= */

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleHookRecord {
    pub id: String,
    /// `"PreToolUse"` | `"PostToolUse"` | `"OnTurnComplete"`
    pub event: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub matcher: String,
    pub command: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub repo_id: Option<String>,
    #[serde(default = "default_hook_timeout_ms")]
    pub timeout_ms: u64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertLifecycleHookRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub event: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub matcher: String,
    pub command: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub repo_id: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

pub(crate) fn normalize_hook_event(raw: &str) -> Result<&'static str, String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match cleaned.as_str() {
        "pretooluse" => Ok("PreToolUse"),
        "posttooluse" => Ok("PostToolUse"),
        "onturncomplete" => Ok("OnTurnComplete"),
        _ => Err(format!(
            "invalid lifecycle hook event '{}': expected 'PreToolUse', 'PostToolUse', or 'OnTurnComplete'",
            raw.trim()
        )),
    }
}

fn map_lifecycle_hook_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LifecycleHookRecord> {
    let enabled_int: i64 = row.get(5)?;
    let timeout_int: i64 = row.get(7)?;
    Ok(LifecycleHookRecord {
        id: row.get(0)?,
        event: row.get(1)?,
        name: row.get(2)?,
        matcher: row.get(3)?,
        command: row.get(4)?,
        enabled: enabled_int != 0,
        repo_id: row.get(6)?,
        timeout_ms: timeout_int.max(0) as u64,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

pub fn list_lifecycle_hooks_in_dir(
    data_dir: &Path,
    repo_id: Option<&str>,
) -> Result<Vec<LifecycleHookRecord>, String> {
    let conn = open_db(data_dir)?;
    let normalized_repo = repo_id.map(str::trim).filter(|s| !s.is_empty());

    let mut out = Vec::new();
    if let Some(rid) = normalized_repo {
        let mut stmt = conn
            .prepare(
                "SELECT id, event, name, matcher, command, enabled, repo_id, timeout_ms, created_at, updated_at
                 FROM lifecycle_hooks
                 WHERE repo_id IS NULL OR repo_id = '' OR repo_id = ?1
                 ORDER BY event ASC, created_at DESC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![rid], map_lifecycle_hook_row)
            .map_err(|e| e.to_string())?;
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT id, event, name, matcher, command, enabled, repo_id, timeout_ms, created_at, updated_at
                 FROM lifecycle_hooks
                 ORDER BY event ASC, created_at DESC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], map_lifecycle_hook_row)
            .map_err(|e| e.to_string())?;
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
    }
    Ok(out)
}

pub fn enabled_lifecycle_hooks(
    data_dir: &Path,
    event: &str,
    repo_id: Option<&str>,
) -> Result<Vec<LifecycleHookRecord>, String> {
    let canonical_event = normalize_hook_event(event)?;
    let hooks = list_lifecycle_hooks_in_dir(data_dir, repo_id)?;
    Ok(hooks
        .into_iter()
        .filter(|h| h.enabled && h.event == canonical_event)
        .collect())
}

pub fn upsert_lifecycle_hook_in_dir(
    data_dir: &Path,
    req: UpsertLifecycleHookRequest,
) -> Result<LifecycleHookRecord, String> {
    let event = normalize_hook_event(&req.event)?;
    let command = req.command.trim().to_string();
    if command.is_empty() {
        return Err("lifecycle hook command must not be empty".to_string());
    }
    let name = req.name.trim().to_string();
    let matcher = req.matcher.trim().to_string();
    let repo_id = req
        .repo_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let timeout_ms = req
        .timeout_ms
        .unwrap_or(DEFAULT_HOOK_TIMEOUT_MS)
        .clamp(MIN_HOOK_TIMEOUT_MS, MAX_HOOK_TIMEOUT_MS);

    let id = req
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("hook-{}", uuid::Uuid::new_v4()));

    let now = chrono::Utc::now().to_rfc3339();
    let conn = open_db(data_dir)?;
    let existing_created_at: Option<String> = conn
        .query_row(
            "SELECT created_at FROM lifecycle_hooks WHERE id = ?1",
            params![&id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let created_at = existing_created_at.unwrap_or_else(|| now.clone());

    conn.execute(
        r#"
        INSERT INTO lifecycle_hooks (
            id, event, name, matcher, command, enabled, repo_id, timeout_ms, created_at, updated_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
        ON CONFLICT(id) DO UPDATE SET
            event = excluded.event,
            name = excluded.name,
            matcher = excluded.matcher,
            command = excluded.command,
            enabled = excluded.enabled,
            repo_id = excluded.repo_id,
            timeout_ms = excluded.timeout_ms,
            updated_at = excluded.updated_at
        "#,
        params![
            &id,
            event,
            &name,
            &matcher,
            &command,
            if req.enabled { 1i64 } else { 0i64 },
            &repo_id,
            timeout_ms as i64,
            &created_at,
            &now,
        ],
    )
    .map_err(|e| format!("failed to persist lifecycle hook: {e}"))?;

    crate::acp::policy_cache::invalidate_lifecycle_hooks(data_dir);

    Ok(LifecycleHookRecord {
        id,
        event: event.to_string(),
        name,
        matcher,
        command,
        enabled: req.enabled,
        repo_id,
        timeout_ms,
        created_at,
        updated_at: now,
    })
}

pub fn delete_lifecycle_hook_in_dir(data_dir: &Path, id: &str) -> Result<bool, String> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    let conn = open_db(data_dir)?;
    let affected = conn
        .execute("DELETE FROM lifecycle_hooks WHERE id = ?1", params![trimmed])
        .map_err(|e| format!("failed to delete lifecycle hook: {e}"))?;
    crate::acp::policy_cache::invalidate_lifecycle_hooks(data_dir);
    Ok(affected > 0)
}

#[tauri::command]
pub async fn list_lifecycle_hooks(
    state: State<'_, AppState>,
    repo_id: Option<String>,
) -> Result<Vec<LifecycleHookRecord>, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || list_lifecycle_hooks_in_dir(&data_dir, repo_id.as_deref()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn upsert_lifecycle_hook(
    state: State<'_, AppState>,
    req: UpsertLifecycleHookRequest,
) -> Result<LifecycleHookRecord, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || upsert_lifecycle_hook_in_dir(&data_dir, req))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn delete_lifecycle_hook(
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || delete_lifecycle_hook_in_dir(&data_dir, &id))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_rule_and_skill_discovery_and_path_confinement() {
        let tmp = TempDir::new().expect("temp dir");
        let repo = tmp.path().join("workspace");
        let home = tmp.path().join("home");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(repo.join(".agents/rules")).unwrap();
        std::fs::create_dir_all(repo.join(".agents/skills/rust-check")).unwrap();
        std::fs::create_dir_all(home.join(".gemini/config/skills/perf-audit")).unwrap();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        std::fs::write(repo.join("AGENTS.md"), "# Repo Agents\nFollow strict rules.\n").unwrap();
        std::fs::write(repo.join(".agents/rules/security.md"), "# Security\nNo secrets.\n").unwrap();
        std::fs::write(
            repo.join(".agents/skills/rust-check/SKILL.md"),
            "---\nname: rust-check\ndescription: Run clippy and tests\n---\nBody\n",
        )
        .unwrap();
        std::fs::write(
            home.join(".gemini/config/skills/perf-audit/SKILL.md"),
            "---\nname: perf-audit\ndescription: Profile hot loops\n---\n",
        )
        .unwrap();
        std::fs::write(home.join(".claude/CLAUDE.md"), "# Global Claude Rules\n").unwrap();
        std::fs::write(repo.join(".env"), "SECRET=123\n").unwrap();
        std::fs::write(outside.join("secret.md"), "TOP SECRET\n").unwrap();

        let inv = list_rules_and_skills_in(Some(&repo.to_string_lossy()), Some(&home))
            .expect("list rules and skills");
        assert!(inv.rules.iter().any(|r| r.name == "AGENTS.md" && r.exists));
        assert!(inv.rules.iter().any(|r| r.name == "security.md" && r.scope == "workspace"));
        assert!(inv.rules.iter().any(|r| r.name == "CLAUDE.md" && r.scope == "global" && r.exists));
        assert_eq!(inv.skills.len(), 2);
        assert!(inv.skills.iter().any(|s| s.name == "rust-check" && s.scope == "workspace"));
        assert!(inv.skills.iter().any(|s| s.name == "perf-audit" && s.scope == "global"));

        let roots = vec![repo.clone()];

        // Allowed workspace rule write & read
        let saved = save_rule_or_skill_in(
            &repo.join(".agents/rules/style.md").to_string_lossy(),
            "# Style Guide\nUse rustfmt.\n",
            &roots,
            Some(&home),
        )
        .expect("save allowed rule");
        assert!(saved.exists);
        assert_eq!(saved.scope, "workspace");
        assert_eq!(saved.kind, "rule");

        let read_back = read_rule_or_skill_in(
            &repo.join(".agents/rules/style.md").to_string_lossy(),
            &roots,
            Some(&home),
        )
        .expect("read back rule");
        assert_eq!(read_back.content, "# Style Guide\nUse rustfmt.\n");

        // Allowed global rule write (creates ~/.gemini dir if needed)
        let saved_global = save_rule_or_skill_in(
            "~/.gemini/GEMINI.md",
            "# Global Gemini\n",
            &roots,
            Some(&home),
        )
        .expect("save global GEMINI.md");
        assert_eq!(saved_global.scope, "global");

        // Disallowed paths MUST be rejected!
        for blocked in [
            repo.join(".env").to_string_lossy().to_string(),
            repo.join("src/lib.rs").to_string_lossy().to_string(),
            repo.join(".agents/rules/../../outside/secret.md")
                .to_string_lossy()
                .to_string(),
            outside.join("secret.md").to_string_lossy().to_string(),
            home.join(".ssh/id_rsa").to_string_lossy().to_string(),
            home.join(".claude.json").to_string_lossy().to_string(),
            "../outside/secret.md".to_string(),
            repo.join(".agents/rules/not-markdown.txt")
                .to_string_lossy()
                .to_string(),
        ] {
            assert!(
                read_rule_or_skill_in(&blocked, &roots, Some(&home)).is_err(),
                "expected read to be blocked for '{blocked}'"
            );
            assert!(
                save_rule_or_skill_in(&blocked, "malicious", &roots, Some(&home)).is_err(),
                "expected save to be blocked for '{blocked}'"
            );
        }

        // Symlink escape inside `.agents/rules` MUST also be rejected on Unix
        #[cfg(unix)]
        {
            let link_path = repo.join(".agents/rules/escape.md");
            std::os::unix::fs::symlink(outside.join("secret.md"), &link_path).unwrap();
            assert!(read_rule_or_skill_in(&link_path.to_string_lossy(), &roots, Some(&home)).is_err());
            assert!(
                save_rule_or_skill_in(&link_path.to_string_lossy(), "overwrite", &roots, Some(&home))
                    .is_err()
            );
        }
    }

    #[test]
    fn test_lifecycle_hooks_crud_and_filtering() {
        let tmp = TempDir::new().expect("temp dir");
        let dir = tmp.path();

        let h1 = upsert_lifecycle_hook_in_dir(
            dir,
            UpsertLifecycleHookRequest {
                id: None,
                event: "PreToolUse".to_string(),
                name: "Audit shell commands".to_string(),
                matcher: "bash".to_string(),
                command: "echo pre-tool".to_string(),
                enabled: true,
                repo_id: None,
                timeout_ms: Some(5000),
            },
        )
        .expect("insert global hook");

        let h2 = upsert_lifecycle_hook_in_dir(
            dir,
            UpsertLifecycleHookRequest {
                id: None,
                event: "on_turn_complete".to_string(),
                name: "Format check".to_string(),
                matcher: String::new(),
                command: "cargo fmt --check".to_string(),
                enabled: true,
                repo_id: Some("keel".to_string()),
                timeout_ms: None,
            },
        )
        .expect("insert repo hook");
        assert_eq!(h2.event, "OnTurnComplete");

        let keel_hooks = list_lifecycle_hooks_in_dir(dir, Some("keel")).expect("list keel hooks");
        assert_eq!(keel_hooks.len(), 2);

        let other_hooks = list_lifecycle_hooks_in_dir(dir, Some("other")).expect("list other hooks");
        assert_eq!(other_hooks.len(), 1);
        assert_eq!(other_hooks[0].id, h1.id);

        let active_turn =
            enabled_lifecycle_hooks(dir, "OnTurnComplete", Some("keel")).expect("active hooks");
        assert_eq!(active_turn.len(), 1);
        assert_eq!(active_turn[0].command, "cargo fmt --check");

        // Reject invalid event
        assert!(upsert_lifecycle_hook_in_dir(
            dir,
            UpsertLifecycleHookRequest {
                id: None,
                event: "UnknownEvent".to_string(),
                name: String::new(),
                matcher: String::new(),
                command: "echo hi".to_string(),
                enabled: true,
                repo_id: None,
                timeout_ms: None,
            }
        )
        .is_err());

        assert!(delete_lifecycle_hook_in_dir(dir, &h1.id).expect("delete"));
        assert_eq!(list_lifecycle_hooks_in_dir(dir, None).unwrap().len(), 1);
    }
}
