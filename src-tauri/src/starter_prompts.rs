//! Dynamic Context-Aware Starter Prompts Engine.
//!
//! Replaces static hardcoded welcome questions with live, real-time suggestions
//! synthesized in milliseconds (`< 40ms`, zero LLM token cost) from:
//! - Live Git workspace state (conflicts, uncommitted files, branch ahead/behind,
//!   recent commits, stashes, and `TODO`/`FIXME` markers in recently touched files)
//! - Project tech stack & runnable manifests (`package.json`, `Cargo.toml`,
//!   `pyproject.toml`, `go.mod`, `Makefile`)
//! - Keel SQLite database context (pending decisions/questions, undismissed AI
//!   review findings, recent threads, project memories, Bot runs, Mascot profile,
//!   specialist `@handles`, and multi-repo activity in Global Space)
//! - Category-diverse selection with `seed` + `exclude_ids` anti-repetition rotation.

use crate::mascot::{self, NATIVE_MASCOT_BOT_ID};
use crate::store::Store;
use crate::traits::StoreApi;
use crate::types::RepoWorkspace;
use crate::workspace::git::expand_tilde;
use chrono::{DateTime, Local, Timelike, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const GLOBAL_SPACE_ID: &str = "__global__";
const BOT_META_MARKER_PREFIX: &str = "<!--keel-orca-bot:v1:";
const MAX_TODO_FILES_SCAN: usize = 8;
const MAX_TODO_FILE_BYTES: u64 = 64 * 1024;
const MAX_GLOBAL_REPO_SCANS: usize = 5;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetStarterPromptsRequest {
    /// Active repository ID (`"__global__"` for Global Space or concrete repo ID)
    #[serde(default)]
    pub repo_id: String,
    /// Optional explicit workspace path override (e.g., active worktree path)
    #[serde(default)]
    pub repo_path: Option<String>,
    /// Optional active Bot ID when viewing a 1-on-1 Bot chat empty state
    #[serde(default)]
    pub bot_id: Option<String>,
    /// Monotonic rotation seed (incremented on refresh / new chat)
    #[serde(default)]
    pub seed: u64,
    /// Starter IDs currently or recently displayed (deprioritized on refresh)
    #[serde(default)]
    pub exclude_ids: Vec<String>,
    /// Max number of starter items to return (default 4, clamped to 1..=6)
    #[serde(default)]
    pub limit: Option<usize>,
    /// Count of ready ACP engines (used in Global Space to surface setup only when needed)
    #[serde(default)]
    pub ready_engine_count: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarterPromptItem {
    pub id: String,
    /// Compact monospace tag on the left (e.g., "审查", "冲突", "TODO", "分支", "keel")
    pub tag: String,
    /// Concise, context-grounded starter label
    pub title: String,
    /// Optional quiet secondary telemetry (e.g., "4 个文件 · main", "2 小时前")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<String>,
    /// Action kind:
    /// `"send_prompt"` | `"fill_composer"` | `"open_thread"` | `"open_bot_chat"` |
    /// `"open_repo_modal"` | `"open_settings_providers"` | `"open_bots"`
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_repo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_bot_id: Option<String>,
    /// Signal category for diversity enforcement
    pub category: String,
    /// Base relevance score
    pub score: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarterPromptsResponse {
    /// Quiet one-line live context summary shown above the starter list
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_hint: Option<String>,
    pub items: Vec<StarterPromptItem>,
    pub total_candidates: usize,
    pub generated_at: String,
}

/* =========================================================================
 * 1. Public Entrypoint
 * ========================================================================= */

pub fn build_starter_prompts(
    store: &Store,
    req: &GetStarterPromptsRequest,
) -> StarterPromptsResponse {
    let limit = req.limit.unwrap_or(4).clamp(1, 6);
    let data_dir = store.data_dir();
    let repos = store.list_repos().unwrap_or_default();
    let conn = open_readonly_db(data_dir);

    let (context_hint, candidates) = if let Some(bot_id) = req
        .bot_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        build_bot_chat_candidates(store, conn.as_ref(), &repos, bot_id)
    } else if req.repo_id.trim().is_empty() || req.repo_id == GLOBAL_SPACE_ID {
        build_global_space_candidates(conn.as_ref(), &repos, req.ready_engine_count)
    } else {
        build_repo_candidates(conn.as_ref(), &repos, req)
    };

    let deduped = deduplicate_candidates(candidates);
    let total_candidates = deduped.len();
    let items = select_diverse_starters(deduped, limit, req.seed, &req.exclude_ids);

    StarterPromptsResponse {
        context_hint,
        items,
        total_candidates,
        generated_at: Utc::now().to_rfc3339(),
    }
}

/* =========================================================================
 * 2. Mode A: Project Repository Dynamic Starters
 * ========================================================================= */

fn build_repo_candidates(
    conn: Option<&Connection>,
    repos: &[RepoWorkspace],
    req: &GetStarterPromptsRequest,
) -> (Option<String>, Vec<StarterPromptItem>) {
    let repo_rec = repos.iter().find(|r| r.id == req.repo_id);
    let repo_name = repo_rec
        .map(|r| r.name.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| req.repo_id.clone());
    let default_branch = repo_rec
        .and_then(|r| r.default_branch.clone())
        .filter(|s| !s.trim().is_empty());

    let raw_path = req
        .repo_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| repo_rec.map(|r| r.path.as_str()).filter(|s| !s.trim().is_empty()));

    let resolved_path = raw_path.map(expand_tilde).filter(|p| p.exists());

    let git = resolved_path
        .as_deref()
        .map(inspect_git_snapshot)
        .unwrap_or_default();

    let stack = resolved_path
        .as_deref()
        .map(inspect_project_stack)
        .unwrap_or_default();

    // Pick recently touched files for a bounded TODO/FIXME scan
    let todo_scan_files: Vec<String> = if git.total_dirty() > 0 {
        git.prioritized_dirty_files()
    } else {
        git.head_touched_files.clone()
    };
    let todo_hits = resolved_path
        .as_deref()
        .map(|p| scan_recent_todos(p, &todo_scan_files))
        .unwrap_or_default();

    let db_ctx = conn
        .map(|c| inspect_repo_db_context(c, &req.repo_id, &repo_name))
        .unwrap_or_default();

    // Build quiet one-line live context summary
    let mut hint_parts: Vec<String> = Vec::new();
    if let Some(ref br) = git.branch {
        hint_parts.push(br.clone());
    }
    if !git.conflict_files.is_empty() {
        hint_parts.push(format!("{} 个冲突文件", git.conflict_files.len()));
    } else if git.total_dirty() > 0 {
        hint_parts.push(format!("{} 个未提交改动", git.total_dirty()));
    } else if git.ahead > 0 {
        hint_parts.push(format!("领先远端 {} 提交", git.ahead));
    } else if git.behind > 0 {
        hint_parts.push(format!("落后远端 {} 提交", git.behind));
    } else if git.is_git_repo {
        hint_parts.push("工作区干净".to_string());
    }
    if !stack.stack_tags.is_empty() && hint_parts.len() < 3 {
        hint_parts.push(stack.stack_tags.iter().take(2).cloned().collect::<Vec<_>>().join(" · "));
    }
    let context_hint = if hint_parts.is_empty() {
        None
    } else {
        Some(hint_parts.join(" · "))
    };

    let mut out: Vec<StarterPromptItem> = Vec::new();
    let stack_meta = if stack.stack_tags.is_empty() {
        None
    } else {
        Some(stack.stack_tags.iter().take(2).cloned().collect::<Vec<_>>().join(" · "))
    };

    // 1. Merge conflicts (highest priority)
    if !git.conflict_files.is_empty() {
        let preview = format_file_list_short(&git.conflict_files, 2);
        let full_list = git
            .conflict_files
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join("、");
        out.push(StarterPromptItem {
            id: format!("repo:conflict:{}", git.conflict_files[0]),
            tag: "冲突".to_string(),
            title: format!("排查并解决 {preview} 的合并冲突"),
            meta: Some(format!("{} 个冲突文件", git.conflict_files.len())),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "当前仓库存在合并冲突文件：{full_list}。请逐一分析冲突双方的改动意图，给出安全无回归的合并解决方案，并在解决后验证编译或测试。"
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "git_conflict".to_string(),
            score: 100,
        });
    }

    // 2. Blocked thread / pending structured question in this repo
    if let Some(ref blocked) = db_ctx.blocked_thread {
        out.push(StarterPromptItem {
            id: format!("repo:blocked:{}", blocked.id),
            tag: "待确认".to_string(),
            title: format!("回到「{}」处理等待中的事项", truncate_chars(&blocked.slug, 24)),
            meta: format_relative_time(&blocked.updated_at),
            action: "open_thread".to_string(),
            prompt: None,
            target_repo_id: Some(req.repo_id.clone()),
            target_thread_id: Some(blocked.id.clone()),
            target_bot_id: None,
            category: "pending_attention".to_string(),
            score: 96,
        });
    }

    // 3. Uncommitted local changes -> Review, Commit Prep, Regression Tests
    let total_dirty = git.total_dirty();
    if total_dirty > 0 {
        let prioritized = git.prioritized_dirty_files();
        let short_files = format_file_list_short(&prioritized, 2);
        let prompt_files = prioritized
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join("、");

        let dirty_meta = if !git.staged_files.is_empty() && !git.modified_files.is_empty() {
            format!("{} 暂存 · {} 修改", git.staged_files.len(), git.modified_files.len())
        } else {
            format!("{total_dirty} 个文件变动")
        };

        out.push(StarterPromptItem {
            id: format!("repo:dirty-review:{total_dirty}"),
            tag: "审查".to_string(),
            title: format!("审查 {short_files} 的未提交改动与回归风险"),
            meta: Some(dirty_meta.clone()),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "请结合 git diff 仔细审查当前仓库的未提交改动（重点关注 {prompt_files}），指出潜在 bug、边界条件遗漏、回归风险以及可改进点。"
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "git_dirty_review".to_string(),
            score: 92,
        });

        let commit_title = if !git.staged_files.is_empty() {
            format!("为已暂存的 {} 个文件整理提交说明", git.staged_files.len())
        } else {
            format!("梳理当前 {total_dirty} 处改动并规划清晰 Commit")
        };
        out.push(StarterPromptItem {
            id: format!("repo:dirty-commit:{total_dirty}"),
            tag: "提交".to_string(),
            title: commit_title,
            meta: Some(dirty_meta),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "请查看当前仓库的 git status 和 diff（涉及 {prompt_files}），帮我总结核心改动要点；如果包含多个独立关注点，请建议如何合理拆分 commits，并起草简洁规范的 commit message。"
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "git_dirty_commit".to_string(),
            score: 76,
        });

        let primary_file = prioritized
            .first()
            .map(|f| short_basename(f))
            .unwrap_or_else(|| "当前改动".to_string());
        out.push(StarterPromptItem {
            id: format!("repo:dirty-test:{primary_file}"),
            tag: "测试".to_string(),
            title: format!("为 {primary_file} 等本次改动补充针对性测试"),
            meta: stack.test_or_check_cmd.clone(),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "请检查当前未提交的代码改动（尤其是 {prompt_files}），识别核心分支与边界条件，补充或完善相应的单元测试并运行验证。"
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "git_dirty_test".to_string(),
            score: 73,
        });
    }

    // 4. Undismissed AI Review findings in this repo
    if !db_ctx.undismissed_findings.is_empty() {
        let top = &db_ctx.undismissed_findings[0];
        let count = db_ctx.undismissed_findings.len();
        let top_file = short_basename(&top.file);
        let findings_bullet = db_ctx
            .undismissed_findings
            .iter()
            .take(5)
            .map(|f| format!("- [{}] {}:{} {}", f.severity, f.file, f.line, f.title))
            .collect::<Vec<_>>()
            .join("\n");
        out.push(StarterPromptItem {
            id: format!("repo:review-findings:{count}"),
            tag: "缺陷".to_string(),
            title: format!("修复 {count} 条待处理的 AI 审查发现（{top_file} 等）"),
            meta: Some(format!("{} · {}:{}", top.severity, top_file, top.line)),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "当前仓库仍有 {count} 条未关闭的 AI 代码审查发现：\n{findings_bullet}\n请逐项核实是否为真实问题，并直接给出最小化修复方案与验证。"
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "review_finding".to_string(),
            score: 88,
        });
    }

    // 5. Branch behind / ahead / PR preparation
    if git.behind > 0 {
        let br = git.branch.as_deref().unwrap_or("当前分支");
        out.push(StarterPromptItem {
            id: format!("repo:git-behind:{br}:{}", git.behind),
            tag: "同步".to_string(),
            title: format!("分支 {br} 落后远端 {} 个提交，评估同步风险", git.behind),
            meta: git.upstream.clone(),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "当前分支 {br} 落后上游 {} 个提交。请先查看上游新增提交的变更内容，检查与本地改动是否存在冲突，再给出安全的 pull/rebase 同步建议。",
                git.behind
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "git_branch".to_string(),
            score: 84,
        });
    }

    if let Some(ref br) = git.branch {
        let is_feature_branch = !is_default_branch_name(br, default_branch.as_deref());
        if git.ahead > 0 || (is_feature_branch && !git.recent_commits.is_empty()) {
            let meta = if git.ahead > 0 {
                Some(format!("领先 {} 提交", git.ahead))
            } else {
                Some(br.clone())
            };
            let title = if is_feature_branch {
                format!("总结 {br} 分支改动并起草 PR 说明")
            } else {
                format!("复核 {br} 上待推送的 {} 个本地提交", git.ahead)
            };
            let prompt = if is_feature_branch {
                format!(
                    "请对比当前分支 {br} 相对主分支的改动，总结变更动机、核心改动面、潜在风险与测试清单，并起草一份结构清晰的 PR 描述。"
                )
            } else {
                format!(
                    "请复核当前分支 {br} 尚未推送到远端的 {} 个本地提交（git log @{{u}}..HEAD），检查是否存在遗漏、调试代码或提交信息问题。",
                    git.ahead
                )
            };
            out.push(StarterPromptItem {
                id: format!("repo:git-branch:{br}:{}", git.ahead),
                tag: "分支".to_string(),
                title,
                meta,
                action: "send_prompt".to_string(),
                prompt: Some(prompt),
                target_repo_id: None,
                target_thread_id: None,
                target_bot_id: None,
                category: "git_branch".to_string(),
                score: 81,
            });
        }
    }

    // 6. Real TODO / FIXME markers in recently touched files
    if !todo_hits.is_empty() {
        let first = &todo_hits[0];
        let first_base = short_basename(&first.file);
        let todo_lines = todo_hits
            .iter()
            .take(5)
            .map(|h| format!("- {}:{}  {}", h.file, h.line, h.text))
            .collect::<Vec<_>>()
            .join("\n");
        out.push(StarterPromptItem {
            id: format!("repo:todo:{}:{}", first_base, todo_hits.len()),
            tag: "TODO".to_string(),
            title: format!("处理 {first_base} 等文件中的 {} 处 TODO / FIXME", todo_hits.len()),
            meta: Some(truncate_chars(&first.text, 28)),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "在近期改动的文件中扫描到以下待办标记：\n{todo_lines}\n请逐一判断这些 TODO/FIXME 的优先级，帮我解决当前应该处理的部分。"
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "todo".to_string(),
            score: 79,
        });
    }

    // 7. Recent Bot Run targeting this repo
    if let Some(ref bot_run) = db_ctx.recent_bot_run {
        let is_err = bot_run.status.eq_ignore_ascii_case("error")
            || bot_run.status.eq_ignore_ascii_case("failed");
        let title = if is_err {
            format!("排查 {} 最近一次运行异常", bot_run.bot_name)
        } else {
            format!("跟进 {} 的最新巡检结果", bot_run.bot_name)
        };
        let summary_excerpt = truncate_chars(bot_run.output_summary.trim(), 120);
        out.push(StarterPromptItem {
            id: format!("repo:bot-run:{}", bot_run.id),
            tag: "Bot".to_string(),
            title,
            meta: format_relative_time(&bot_run.started_at),
            action: "send_prompt".to_string(),
            prompt: Some(if summary_excerpt.is_empty() {
                format!(
                    "请帮我查看 {} 在 {repo_name} 最近的运行情况与可能的问题，并给出下一步处理建议。",
                    bot_run.bot_name
                )
            } else {
                format!(
                    "我的 Bot「{}」在 {repo_name} 最近一次运行输出摘要如下：\n{}\n请结合当前代码库核实并帮我跟进其中最关键的事项。",
                    bot_run.bot_name, summary_excerpt
                )
            }),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "bot".to_string(),
            score: if is_err { 83 } else { 66 },
        });
    }

    // 8. Recent commit review & recent commit series digest
    if let Some(latest_commit) = git.recent_commits.first() {
        let subj = truncate_chars(&latest_commit.subject, 24);
        out.push(StarterPromptItem {
            id: format!("repo:recent-commit:{}", latest_commit.short_hash),
            tag: "近期".to_string(),
            title: format!("复盘最近提交「{subj}」的边界与测试覆盖"),
            meta: Some(format!("{} · {}", latest_commit.short_hash, latest_commit.rel_time)),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "请查看最近提交 {}（{}）的详细变更，排查是否存在边界条件遗漏、错误处理隐患，并评估是否需要补充测试。",
                latest_commit.short_hash, latest_commit.subject
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "git_commit".to_string(),
            score: 71,
        });
    }

    if git.recent_commits.len() >= 3 {
        let count = git.recent_commits.len();
        let subjects = git
            .recent_commits
            .iter()
            .map(|c| format!("- {} {}", c.short_hash, c.subject))
            .collect::<Vec<_>>()
            .join("\n");
        out.push(StarterPromptItem {
            id: format!("repo:commit-series:{count}"),
            tag: "脉络".to_string(),
            title: format!("梳理近 {count} 次提交的演进脉络与待收尾事项"),
            meta: git.recent_commits.first().map(|c| c.rel_time.clone()),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "以下是 {repo_name} 最近的 {count} 次提交：\n{subjects}\n请结合这些改动总结近期开发主线、可能遗留的技术债或值得顺手收尾的优化点。"
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "git_series".to_string(),
            score: 57,
        });
    }

    // 9. Git Stashes
    if !git.stashes.is_empty() {
        let top_stash = truncate_chars(&git.stashes[0], 24);
        out.push(StarterPromptItem {
            id: format!("repo:stash:{}", git.stashes.len()),
            tag: "暂存".to_string(),
            title: format!("整理 {} 条 git stash（{top_stash}）", git.stashes.len()),
            meta: Some(format!("{} 条暂存", git.stashes.len())),
            action: "send_prompt".to_string(),
            prompt: Some(
                "请检查当前仓库的 git stash list 及其 diff 摘要，帮我梳理每条暂存的意图，判断哪些需要恢复、哪些已过时可以安全清理。"
                    .to_string(),
            ),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "git_stash".to_string(),
            score: 69,
        });
    }

    // 10. Active extra worktrees
    if git.extra_worktree_count > 0 {
        out.push(StarterPromptItem {
            id: format!("repo:worktrees:{}", git.extra_worktree_count),
            tag: "分支树".to_string(),
            title: format!("盘点当前 {} 个并行 Worktree 的进度与合并状态", git.extra_worktree_count),
            meta: Some(format!("{} 个 worktree", git.extra_worktree_count)),
            action: "send_prompt".to_string(),
            prompt: Some(
                "请列出当前仓库所有 git worktree 的分支、未提交改动与相对主分支的提交进度，帮我判断哪些可以合并回主干或清理。"
                    .to_string(),
            ),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "git_worktree".to_string(),
            score: 63,
        });
    }

    // 11. Recent Threads in this repo (continue or jump back)
    if let Some(latest_thread) = db_ctx.recent_threads.first() {
        let slug = truncate_chars(&latest_thread.slug, 24);
        out.push(StarterPromptItem {
            id: format!("repo:thread-continue:{}", latest_thread.id),
            tag: "延续".to_string(),
            title: format!("围绕近期「{slug}」检查现状与下一步"),
            meta: format_relative_time(&latest_thread.updated_at),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "结合仓库近期围绕「{}」的相关代码改动，请检查目前实现是否完整、有没有遗留边界问题，并给出下一步最值得做的改进。",
                latest_thread.slug
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "recent_thread".to_string(),
            score: 67,
        });
    }
    if let Some(prev_thread) = db_ctx.recent_threads.get(1).or_else(|| db_ctx.recent_threads.first()) {
        let slug = truncate_chars(&prev_thread.slug, 24);
        out.push(StarterPromptItem {
            id: format!("repo:thread-open:{}", prev_thread.id),
            tag: "回到".to_string(),
            title: format!("打开上次对话「{slug}」"),
            meta: format_relative_time(&prev_thread.updated_at),
            action: "open_thread".to_string(),
            prompt: None,
            target_repo_id: Some(req.repo_id.clone()),
            target_thread_id: Some(prev_thread.id.clone()),
            target_bot_id: None,
            category: "open_thread".to_string(),
            score: 58,
        });
    }

    // 12. Real runnable build / test / check script from project manifest
    if let Some(ref check_cmd) = stack.test_or_check_cmd {
        out.push(StarterPromptItem {
            id: format!("repo:check-cmd:{check_cmd}"),
            tag: "体检".to_string(),
            title: format!("运行 {check_cmd} 并排查告警与失败项"),
            meta: stack_meta.clone(),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "请在当前仓库运行 `{check_cmd}`，汇总编译、类型检查、测试结果或关键警告；如果有失败项请直接定位根因并提出修复方案。"
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "stack_check".to_string(),
            score: 65,
        });
    }

    // 13. Repo-scoped memory audit
    if let Some(mem) = db_ctx.repo_memories.first() {
        let excerpt = truncate_chars(mem, 24);
        out.push(StarterPromptItem {
            id: format!("repo:memory:{}", simple_hash(mem)),
            tag: "约定".to_string(),
            title: format!("核对代码是否落实记忆「{excerpt}」"),
            meta: Some("项目记忆".to_string()),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "请对照我之前保存的项目记忆/约定：「{mem}」，检查当前代码库近期改动是否存在偏离或遗漏的地方。"
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "memory".to_string(),
            score: 61,
        });
    }

    // 14. Specialist Agent summon (only if user configured global agents)
    if let Some(agent) = db_ctx.global_agents.first() {
        out.push(StarterPromptItem {
            id: format!("repo:agent:{}", agent.handle),
            tag: agent.handle.clone(),
            title: format!("召唤 {} 协助分析 {repo_name}", agent.name),
            meta: Some(truncate_chars(&agent.role, 20)),
            action: "fill_composer".to_string(),
            prompt: Some(format!("{} ", agent.handle)),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "agent".to_string(),
            score: 54,
        });
    }

    // 15. Architecture overview (high priority ONLY for brand-new repos with 0 threads; low rotation item for seasoned repos!)
    out.push(StarterPromptItem {
        id: format!("repo:arch:{repo_name}"),
        tag: "架构".to_string(),
        title: format!("梳理 {repo_name} 核心模块边界、入口与数据流"),
        meta: stack_meta.clone(),
        action: "send_prompt".to_string(),
        prompt: Some(format!(
            "请快速梳理 {repo_name} 的目录结构、核心入口、关键模块之间的调用关系，以及日常开发构建和测试命令。"
        )),
        target_repo_id: None,
        target_thread_id: None,
        target_bot_id: None,
        category: "architecture".to_string(),
        score: if db_ctx.thread_count == 0 { 78 } else { 44 },
    });

    // 16. Stack-aware performance & robustness deep dives (give "换一批" rich, engineering-grade variety)
    let stack_desc = stack_meta.as_deref().unwrap_or("当前项目");
    out.push(StarterPromptItem {
        id: format!("repo:perf:{repo_name}"),
        tag: "性能".to_string(),
        title: format!("排查 {repo_name} 关键路径的性能瓶颈与资源开销"),
        meta: stack_meta.clone(),
        action: "send_prompt".to_string(),
        prompt: Some(format!(
            "请结合 {repo_name}（{stack_desc}）的核心代码路径，排查可能的性能瓶颈、重复计算/渲染、阻塞 I/O 或内存开销，按性价比排序给出优化建议。"
        )),
        target_repo_id: None,
        target_thread_id: None,
        target_bot_id: None,
        category: "performance".to_string(),
        score: 52,
    });

    out.push(StarterPromptItem {
        id: format!("repo:robustness:{repo_name}"),
        tag: "健壮".to_string(),
        title: format!("巡检 {repo_name} 的错误处理、边界校验与安全隐患"),
        meta: stack_meta,
        action: "send_prompt".to_string(),
        prompt: Some(format!(
            "请对 {repo_name} 的关键入口和状态流转做一次轻量健壮性巡检，重点关注静默吞错、空值/越界边界、并发竞争以及输入校验风险。"
        )),
        target_repo_id: None,
        target_thread_id: None,
        target_bot_id: None,
        category: "robustness".to_string(),
        score: 49,
    });

    // 17. /swarm parallel orchestration (kept in candidate pool, NOT permanently pinned!)
    out.push(StarterPromptItem {
        id: "repo:swarm".to_string(),
        tag: "/swarm".to_string(),
        title: format!("拆分子任务并用多智能体并行推进 {repo_name}"),
        meta: Some("填充指令".to_string()),
        action: "fill_composer".to_string(),
        prompt: Some("/swarm ".to_string()),
        target_repo_id: None,
        target_thread_id: None,
        target_bot_id: None,
        category: "swarm".to_string(),
        score: 46,
    });

    (context_hint, out)
}

/* =========================================================================
 * 3. Mode B: Global Space Dynamic Starters
 * ========================================================================= */

fn build_global_space_candidates(
    conn: Option<&Connection>,
    repos: &[RepoWorkspace],
    ready_engine_count: Option<usize>,
) -> (Option<String>, Vec<StarterPromptItem>) {
    let mut out: Vec<StarterPromptItem> = Vec::new();

    // Only surface setup starters when actually unconfigured!
    if ready_engine_count == Some(0) {
        out.push(StarterPromptItem {
            id: "global:setup-providers".to_string(),
            tag: "供应商".to_string(),
            title: "配置本机可用 AI 供应商以开始对话".to_string(),
            meta: Some("尚未就绪".to_string()),
            action: "open_settings_providers".to_string(),
            prompt: None,
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "setup".to_string(),
            score: 100,
        });
    }

    if repos.is_empty() {
        out.push(StarterPromptItem {
            id: "global:open-first-repo".to_string(),
            tag: "项目".to_string(),
            title: "打开一个本地代码仓库开始工作".to_string(),
            meta: Some("暂无项目".to_string()),
            action: "open_repo_modal".to_string(),
            prompt: None,
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "setup_repo".to_string(),
            score: 98,
        });
    }

    let db_ctx = conn
        .map(|c| inspect_global_db_context(c, repos))
        .unwrap_or_default();

    let repo_name_map: HashMap<&str, &str> = repos
        .iter()
        .map(|r| (r.id.as_str(), r.name.as_str()))
        .collect();

    // Pending decisions / questions across any repo
    if let Some(ref blocked) = db_ctx.blocked_thread {
        let rname = repo_name_map
            .get(blocked.repo.as_str())
            .copied()
            .unwrap_or("自由空间");
        out.push(StarterPromptItem {
            id: format!("global:blocked:{}", blocked.id),
            tag: "待确认".to_string(),
            title: format!("回到「{}」处理等待中的决策", truncate_chars(&blocked.slug, 22)),
            meta: Some(rname.to_string()),
            action: "open_thread".to_string(),
            prompt: None,
            target_repo_id: Some(blocked.repo.clone()),
            target_thread_id: Some(blocked.id.clone()),
            target_bot_id: None,
            category: "pending_attention".to_string(),
            score: 96,
        });
    }

    // Order local repos by most recent thread activity, then scan top N repos quickly
    let mut ranked_repos: Vec<&RepoWorkspace> = repos.iter().collect();
    ranked_repos.sort_by(|a, b| {
        let ta = db_ctx.repo_last_active.get(&a.id);
        let tb = db_ctx.repo_last_active.get(&b.id);
        tb.cmp(&ta)
    });

    let mut dirty_repo_count = 0usize;
    let mut scanned_repo_count = 0usize;

    for (idx, repo) in ranked_repos.into_iter().take(MAX_GLOBAL_REPO_SCANS).enumerate() {
        let p = expand_tilde(&repo.path);
        if !p.exists() {
            continue;
        }
        scanned_repo_count += 1;
        let git = inspect_git_snapshot(&p);
        let tag = compact_repo_tag(&repo.name);
        let dirty = git.total_dirty();

        if !git.conflict_files.is_empty() {
            dirty_repo_count += 1;
            let preview = format_file_list_short(&git.conflict_files, 1);
            out.push(StarterPromptItem {
                id: format!("global:repo-conflict:{}", repo.id),
                tag,
                title: format!("进入 {} 解决 {preview} 的合并冲突", repo.name),
                meta: Some(format!("{} 个冲突", git.conflict_files.len())),
                action: "send_prompt".to_string(),
                prompt: Some(format!(
                    "当前仓库存在合并冲突（{}）。请帮我逐一分析冲突内容并给出安全合并方案。",
                    git.conflict_files.iter().take(6).cloned().collect::<Vec<_>>().join("、")
                )),
                target_repo_id: Some(repo.id.clone()),
                target_thread_id: None,
                target_bot_id: None,
                category: "git_conflict".to_string(),
                score: 95 - (idx as i32) * 2,
            });
        } else if dirty > 0 {
            dirty_repo_count += 1;
            let prioritized = git.prioritized_dirty_files();
            let short_files = format_file_list_short(&prioritized, 1);
            let prompt_files = prioritized
                .iter()
                .take(8)
                .cloned()
                .collect::<Vec<_>>()
                .join("、");
            let meta = match git.branch.as_deref() {
                Some(br) => Some(format!("{br} · {dirty} 文件")),
                None => Some(format!("{dirty} 文件")),
            };
            out.push(StarterPromptItem {
                id: format!("global:repo-dirty:{}:{dirty}", repo.id),
                tag,
                title: format!("进入 {} 审查 {short_files} 等 {dirty} 处未提交改动", repo.name),
                meta,
                action: "send_prompt".to_string(),
                prompt: Some(format!(
                    "请检查 {} 当前的未提交改动（包括 {prompt_files}），总结当前工作进度并审查潜在风险与遗漏。",
                    repo.name
                )),
                target_repo_id: Some(repo.id.clone()),
                target_thread_id: None,
                target_bot_id: None,
                category: "repo_activity".to_string(),
                score: 91 - (idx as i32) * 4,
            });
        } else if git.ahead > 0 {
            let br = git.branch.as_deref().unwrap_or("main");
            out.push(StarterPromptItem {
                id: format!("global:repo-ahead:{}:{}", repo.id, git.ahead),
                tag,
                title: format!("{} 的 {br} 有 {} 个待推送提交，复核变更", repo.name, git.ahead),
                meta: Some(format!("领先 {}", git.ahead)),
                action: "send_prompt".to_string(),
                prompt: Some(format!(
                    "请复核 {} 当前分支 {br} 尚未推送到远端的 {} 个本地提交，检查是否存在遗漏或可优化项。",
                    repo.name, git.ahead
                )),
                target_repo_id: Some(repo.id.clone()),
                target_thread_id: None,
                target_bot_id: None,
                category: "repo_activity".to_string(),
                score: 78 - (idx as i32) * 3,
            });
        } else if let Some(latest) = git.recent_commits.first() {
            let subj = truncate_chars(&latest.subject, 20);
            out.push(StarterPromptItem {
                id: format!("global:repo-commit:{}:{}", repo.id, latest.short_hash),
                tag,
                title: format!("围绕 {} 最近提交「{subj}」继续推进", repo.name),
                meta: Some(latest.rel_time.clone()),
                action: "send_prompt".to_string(),
                prompt: Some(format!(
                    "请查看 {} 最近提交 {}（{}）的上下文，帮我检查相关边界条件并规划下一步工作。",
                    repo.name, latest.short_hash, latest.subject
                )),
                target_repo_id: Some(repo.id.clone()),
                target_thread_id: None,
                target_bot_id: None,
                category: "repo_commit".to_string(),
                score: 64 - (idx as i32) * 3,
            });
        }
    }

    // Recent Bot Run across workspace
    if let Some(ref bot_run) = db_ctx.recent_bot_run {
        let is_err = bot_run.status.eq_ignore_ascii_case("error")
            || bot_run.status.eq_ignore_ascii_case("failed");
        let excerpt = truncate_chars(bot_run.output_summary.trim(), 22);
        let title = if is_err {
            format!("排查 {} 最近一次运行异常", bot_run.bot_name)
        } else if !excerpt.is_empty() {
            format!("查看 {} 巡检：{excerpt}", bot_run.bot_name)
        } else {
            format!("跟进 {} 最近一次巡检报告", bot_run.bot_name)
        };
        out.push(StarterPromptItem {
            id: format!("global:bot-run:{}", bot_run.id),
            tag: "Bot".to_string(),
            title,
            meta: format_relative_time(&bot_run.started_at),
            action: if bot_run.thread_id.is_some() {
                "open_thread".to_string()
            } else {
                "open_bot_chat".to_string()
            },
            prompt: None,
            target_repo_id: None,
            target_thread_id: bot_run.thread_id.clone(),
            target_bot_id: Some(bot_run.bot_id.clone()),
            category: "bot_run".to_string(),
            score: if is_err { 84 } else { 70 },
        });
    }

    // Cross-project recent work digest
    if db_ctx.recent_threads_7d >= 2 && !db_ctx.recent_threads.is_empty() {
        let involved_repos: Vec<String> = {
            let mut seen = HashSet::new();
            let mut names = Vec::new();
            for t in &db_ctx.recent_threads {
                if let Some(&name) = repo_name_map.get(t.repo.as_str()) {
                    if seen.insert(name) {
                        names.push(name.to_string());
                    }
                }
                if names.len() >= 3 {
                    break;
                }
            }
            names
        };
        let scope_label = if involved_repos.is_empty() {
            "近期任务".to_string()
        } else {
            involved_repos.join(" / ")
        };
        let thread_list = db_ctx
            .recent_threads
            .iter()
            .take(6)
            .map(|t| {
                let rn = repo_name_map
                    .get(t.repo.as_str())
                    .copied()
                    .unwrap_or("自由空间");
                format!("- [{rn}] {}", t.slug)
            })
            .collect::<Vec<_>>()
            .join("\n");
        out.push(StarterPromptItem {
            id: format!("global:digest:{}", db_ctx.recent_threads_7d),
            tag: "复盘".to_string(),
            title: format!("汇总近期在 {scope_label} 的主线与待收尾项"),
            meta: Some(format!("近 7 天 {} 次对话", db_ctx.recent_threads_7d)),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "以下是我近期在 Keel 中的主要工作主题：\n{thread_list}\n请帮我梳理整体进展主线，整理出最值得优先收尾的 3 件事并给出现实可执行顺序。"
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "digest".to_string(),
            score: 71,
        });
    }

    // Jump back to recent threads
    for (idx, t) in db_ctx.recent_threads.iter().take(2).enumerate() {
        let rname = repo_name_map
            .get(t.repo.as_str())
            .copied()
            .unwrap_or("自由空间");
        let meta = match format_relative_time(&t.updated_at) {
            Some(rt) => Some(format!("{rname} · {rt}")),
            None => Some(rname.to_string()),
        };
        out.push(StarterPromptItem {
            id: format!("global:recent-thread:{}", t.id),
            tag: "回到".to_string(),
            title: format!("继续对话「{}」", truncate_chars(&t.slug, 24)),
            meta,
            action: "open_thread".to_string(),
            prompt: None,
            target_repo_id: Some(t.repo.clone()),
            target_thread_id: Some(t.id.clone()),
            target_bot_id: None,
            category: if idx == 0 {
                "recent_thread".to_string()
            } else {
                "recent_thread_alt".to_string()
            },
            score: 66 - (idx as i32) * 8,
        });
    }

    // Custom Bot quick entry
    if let Some(bot) = db_ctx.custom_bots.first() {
        let purpose = extract_bot_purpose(&bot.description);
        let title = if purpose.is_empty() {
            format!("与 {} 开启 1 对 1 对话", bot.name)
        } else {
            format!("找 {}：{}", bot.name, truncate_chars(&purpose, 20))
        };
        out.push(StarterPromptItem {
            id: format!("global:bot-chat:{}", bot.id),
            tag: compact_tag(&bot.handle, 10),
            title,
            meta: Some("专属 Bot".to_string()),
            action: "open_bot_chat".to_string(),
            prompt: None,
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: Some(bot.id.clone()),
            category: "custom_bot".to_string(),
            score: 56,
        });
    }

    // Time-of-day aware & rotatable general workbench starters (never stuck on onboarding links)
    let hour = Local::now().hour();
    let (time_tag, time_title, time_prompt) = if (5..12).contains(&hour) {
        (
            "晨间",
            "梳理今天的开发目标与优先级拆解",
            "帮我快速规划今天的工作节奏：请先问我今天最重要的 1–2 个目标和约束，然后帮我拆解成可执行的时间块和验收点。",
        )
    } else if (12..19).contains(&hour) {
        (
            "推演",
            "一起推演一个新功能的技术方案与边界取舍",
            "我想快速推演一个技术方案。请先让我简述背景和约束，然后帮我对比 2–3 种架构方案的利弊与落地风险。",
        )
    } else {
        (
            "收尾",
            "复盘今天的开发进展并记录明日衔接清单",
            "请帮我做一次轻量收尾复盘：整理今天已完成事项、未完待续的上下文锚点，以及明天一上手最该先做的第一步。",
        )
    };
    out.push(StarterPromptItem {
        id: format!("global:time:{time_tag}"),
        tag: time_tag.to_string(),
        title: time_title.to_string(),
        meta: None,
        action: "send_prompt".to_string(),
        prompt: Some(time_prompt.to_string()),
        target_repo_id: None,
        target_thread_id: None,
        target_bot_id: None,
        category: "time_workflow".to_string(),
        score: 53,
    });

    out.push(StarterPromptItem {
        id: "global:debug-paste".to_string(),
        tag: "排障".to_string(),
        title: "粘贴报错堆栈或日志，快速定位根因".to_string(),
        meta: Some("填充模板".to_string()),
        action: "fill_composer".to_string(),
        prompt: Some("帮我分析这个报错的根因并给出修复方案：\n\n".to_string()),
        target_repo_id: None,
        target_thread_id: None,
        target_bot_id: None,
        category: "debug".to_string(),
        score: 50,
    });

    out.push(StarterPromptItem {
        id: "global:automation-script".to_string(),
        tag: "脚本".to_string(),
        title: "写一段一次性自动化脚本处理手头重复工作".to_string(),
        meta: Some("填充模板".to_string()),
        action: "fill_composer".to_string(),
        prompt: Some("帮我写一个简洁可靠的本地脚本来完成这件事：".to_string()),
        target_repo_id: None,
        target_thread_id: None,
        target_bot_id: None,
        category: "script".to_string(),
        score: 47,
    });

    if !repos.is_empty() {
        out.push(StarterPromptItem {
            id: "global:open-more-repo".to_string(),
            tag: "项目".to_string(),
            title: "添加或打开另一个本地代码仓库".to_string(),
            meta: Some(format!("已有 {} 个项目", repos.len())),
            action: "open_repo_modal".to_string(),
            prompt: None,
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "open_repo".to_string(),
            score: 40,
        });
    }

    // Quiet Global context hint
    let context_hint = if dirty_repo_count > 0 {
        Some(format!(
            "{dirty_repo_count} 个项目有未提交改动 · 共 {} 个本地仓库",
            repos.len()
        ))
    } else if scanned_repo_count > 0 {
        Some(format!(
            "{} 个本地仓库 · 近 7 天 {} 次对话",
            repos.len(),
            db_ctx.recent_threads_7d
        ))
    } else {
        None
    };

    (context_hint, out)
}

/* =========================================================================
 * 4. Mode C: 1-on-1 Bot Chat Dynamic Starters
 * ========================================================================= */

fn build_bot_chat_candidates(
    store: &Store,
    conn: Option<&Connection>,
    repos: &[RepoWorkspace],
    bot_id: &str,
) -> (Option<String>, Vec<StarterPromptItem>) {
    let mut out: Vec<StarterPromptItem> = Vec::new();

    // Special rich handling for Native Mascot Bot「Keel (@keel)」
    if bot_id == NATIVE_MASCOT_BOT_ID {
        let dash = mascot::build_dashboard(store, None).ok();
        if let Some(d) = dash {
            let profile = &d.profile;
            let hint = if profile.total_turns > 0 {
                Some(format!(
                    "近 7 天活跃 {} 天 · 累计 {} 轮对话",
                    profile.active_days_7d, profile.total_turns
                ))
            } else {
                Some("本地使用画像实时联动".to_string())
            };

            if let Some(top_sug) = d.suggestions.iter().find(|s| s.applied_history_id.is_none()) {
                out.push(StarterPromptItem {
                    id: format!("bot:keel:sug:{}", top_sug.id),
                    tag: "建议".to_string(),
                    title: format!("聊聊「{}」的具体影响与取舍", truncate_chars(&top_sug.title, 22)),
                    meta: Some(top_sug.impact_tag.clone()),
                    action: "send_prompt".to_string(),
                    prompt: Some(format!(
                        "你刚才提到建议「{}」（{}）。请结合我的实际使用数据详细解释利弊，并说明开启后对我日常流程的影响。",
                        top_sug.title, top_sug.summary
                    )),
                    target_repo_id: None,
                    target_thread_id: None,
                    target_bot_id: None,
                    category: "mascot_suggestion".to_string(),
                    score: 90,
                });
            }

            if let Some(top_tool) = profile.permission_friction_tools.first() {
                out.push(StarterPromptItem {
                    id: format!("bot:keel:friction:{}", top_tool.tool_name),
                    tag: "放行".to_string(),
                    title: format!("整理 {} 等高频确认工具的安全放行规则", top_tool.tool_name),
                    meta: Some(format!("触发 {} 次", top_tool.count)),
                    action: "send_prompt".to_string(),
                    prompt: Some(format!(
                        "我最近频繁在 `{}` 等工具上触发权限确认。请结合我的权限日志，帮我区分哪些命令适合加入安全白名单、哪些仍应保留人工确认。",
                        top_tool.tool_name
                    )),
                    target_repo_id: None,
                    target_thread_id: None,
                    target_bot_id: None,
                    category: "mascot_friction".to_string(),
                    score: 84,
                });
            }

            if let Some(top_repo) = profile.top_repos.first() {
                out.push(StarterPromptItem {
                    id: format!("bot:keel:repo-habit:{}", top_repo.name),
                    tag: "习惯".to_string(),
                    title: format!("复盘我在 {} 的工作模式与提效空间", top_repo.name),
                    meta: Some(format!("占比 {:.0}%", top_repo.share_pct)),
                    action: "send_prompt".to_string(),
                    prompt: Some(format!(
                        "结合我近期在 {}（占比 {:.0}%）和其他仓库的使用数据，帮我分析哪些高频操作可以沉淀成规则、技能或自动化 Bot。",
                        top_repo.name, top_repo.share_pct
                    )),
                    target_repo_id: None,
                    target_thread_id: None,
                    target_bot_id: None,
                    category: "mascot_habit".to_string(),
                    score: 78,
                });
            }

            if !profile.top_models.is_empty() {
                out.push(StarterPromptItem {
                    id: "bot:keel:models".to_string(),
                    tag: "模型".to_string(),
                    title: "对比我近期各引擎与模型的响应速度与搭配".to_string(),
                    meta: Some(format!("常用 {} 款模型", profile.top_models.len())),
                    action: "send_prompt".to_string(),
                    prompt: Some(
                        "请结合我最近的模型调用时长和首字延迟统计，分析我在不同复杂度任务上的引擎/档位搭配是否合理，给出更顺手的建议。"
                            .to_string(),
                    ),
                    target_repo_id: None,
                    target_thread_id: None,
                    target_bot_id: None,
                    category: "mascot_models".to_string(),
                    score: 72,
                });
            }

            out.push(StarterPromptItem {
                id: "bot:keel:memory-audit".to_string(),
                tag: "记忆".to_string(),
                title: "盘点我的 3 层记忆库，清理过时项并提炼新约定".to_string(),
                meta: Some(format!("当前 {} 条记忆", profile.memory_count)),
                action: "send_prompt".to_string(),
                prompt: Some(
                    "请帮我盘点当前保存在 Keel 中的 L1/L2/L3 记忆，指出可能过时或冲突的条目，并建议值得补充的个人工程偏好。"
                        .to_string(),
                ),
                target_repo_id: None,
                target_thread_id: None,
                target_bot_id: None,
                category: "mascot_memory".to_string(),
                score: 64,
            });

            out.push(StarterPromptItem {
                id: "bot:keel:design-bot".to_string(),
                tag: "自动化".to_string(),
                title: "根据我的项目节奏构思一个实用的定时巡检 Bot".to_string(),
                meta: Some(format!("已有 {} 个 Bot", profile.bot_count)),
                action: "send_prompt".to_string(),
                prompt: Some(
                    "结合我最常开发的仓库和工作习惯，帮我设计一个低噪音、高价值的定时巡检 Bot（包括触发频率、检查项和输出格式）。"
                        .to_string(),
                ),
                target_repo_id: None,
                target_thread_id: None,
                target_bot_id: None,
                category: "mascot_bot".to_string(),
                score: 60,
            });

            return (hint, out);
        }
    }

    // Custom Shared Bot
    let bot_row = conn.and_then(|c| load_bot_lite(c, bot_id));
    if let Some(bot) = bot_row {
        let purpose = extract_bot_purpose(&bot.description);
        let purpose_short = if purpose.is_empty() {
            bot.name.clone()
        } else {
            truncate_chars(&purpose, 20)
        };

        let mut hint_parts: Vec<String> = Vec::new();
        if !bot.scope_summary.trim().is_empty() {
            hint_parts.push(truncate_chars(bot.scope_summary.trim(), 28));
        }
        if let Some(ref cron) = bot.schedule_cron {
            if !cron.trim().is_empty() {
                hint_parts.push(format!("定时 {}", cron.trim()));
            }
        }
        let hint = if hint_parts.is_empty() {
            None
        } else {
            Some(hint_parts.join(" · "))
        };

        // 1. Run once now
        out.push(StarterPromptItem {
            id: format!("bot:run-now:{}", bot.id),
            tag: "执行".to_string(),
            title: format!("按职责立刻执行一次「{purpose_short}」并汇报要点"),
            meta: Some("立即触发".to_string()),
            action: "send_prompt".to_string(),
            prompt: Some(format!(
                "请按照你的专属职责立刻执行一次完整检查，并按优先级输出简明扼要的结果与可执行建议。"
            )),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "bot_exec".to_string(),
            score: 88,
        });

        // 2. Follow up on last run summary
        if let Some(ref last_sum) = bot.last_summary {
            let clean_sum = last_sum.trim();
            if !clean_sum.is_empty() {
                out.push(StarterPromptItem {
                    id: format!("bot:last-summary:{}", bot.id),
                    tag: "跟进".to_string(),
                    title: format!("展开上次发现：{}", truncate_chars(clean_sum, 22)),
                    meta: bot.last_run_at.as_deref().and_then(format_relative_time),
                    action: "send_prompt".to_string(),
                    prompt: Some(format!(
                        "针对你上次汇报的结果：「{}」，请展开说明关键细节，并帮我制定具体落地步骤。",
                        truncate_chars(clean_sum, 160)
                    )),
                    target_repo_id: None,
                    target_thread_id: None,
                    target_bot_id: None,
                    category: "bot_followup".to_string(),
                    score: 84,
                });
            }
        }

        // 3. Check matched repo dirty state if bot scope references a known repo
        let matched_repo = repos.iter().find(|r| {
            !r.name.is_empty()
                && (bot.scope_summary.contains(&r.name)
                    || bot.description.contains(&r.name)
                    || bot.scope_summary.contains(&r.id))
        });
        if let Some(repo) = matched_repo {
            let p = expand_tilde(&repo.path);
            if p.exists() {
                let git = inspect_git_snapshot(&p);
                let dirty = git.total_dirty();
                if dirty > 0 {
                    let short_files = format_file_list_short(&git.prioritized_dirty_files(), 2);
                    out.push(StarterPromptItem {
                        id: format!("bot:repo-dirty:{}:{}", bot.id, dirty),
                        tag: "巡检".to_string(),
                        title: format!("结合 {} 当前 {dirty} 处未提交改动给出意见", repo.name),
                        meta: Some(short_files),
                        action: "send_prompt".to_string(),
                        prompt: Some(format!(
                            "请站在你的专业视角，审视 {} 当前的 {dirty} 处未提交代码改动，指出最值得关注的风险或改进点。",
                            repo.name
                        )),
                        target_repo_id: None,
                        target_thread_id: None,
                        target_bot_id: None,
                        category: "bot_repo_check".to_string(),
                        score: 82,
                    });
                }
            }
        }

        // 4. Tune persona / schedule
        out.push(StarterPromptItem {
            id: format!("bot:tune:{}", bot.id),
            tag: "调优".to_string(),
            title: format!("打磨 {} 的职责边界、关注重点与输出模板", bot.name),
            meta: None,
            action: "send_prompt".to_string(),
            prompt: Some(
                "请先复述你当前的职责边界、检查清单和默认输出格式，我们一起优化成更精准、低噪音的版本。"
                    .to_string(),
            ),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "bot_tune".to_string(),
            score: 64,
        });

        out.push(StarterPromptItem {
            id: format!("bot:dryrun:{}", bot.id),
            tag: "模拟".to_string(),
            title: "只做只读评估，列出你最建议我优先处理的 3 件事".to_string(),
            meta: Some("只读".to_string()),
            action: "send_prompt".to_string(),
            prompt: Some(
                "先不要做任何修改，请基于你的职责做一次快速只读扫描，只列出当前最值得我优先处理的 3 件事及理由。"
                    .to_string(),
            ),
            target_repo_id: None,
            target_thread_id: None,
            target_bot_id: None,
            category: "bot_readonly".to_string(),
            score: 58,
        });

        return (hint, out);
    }

    (None, out)
}

/* =========================================================================
 * 5. Selection & Anti-Repetition Diversity Engine
 * ========================================================================= */

fn deduplicate_candidates(candidates: Vec<StarterPromptItem>) -> Vec<StarterPromptItem> {
    let mut best_by_id: HashMap<String, StarterPromptItem> = HashMap::new();
    for item in candidates {
        match best_by_id.get(&item.id) {
            Some(prev) if prev.score >= item.score => {}
            _ => {
                best_by_id.insert(item.id.clone(), item);
            }
        }
    }
    best_by_id.into_values().collect()
}

fn select_diverse_starters(
    candidates: Vec<StarterPromptItem>,
    limit: usize,
    seed: u64,
    exclude_ids: &[String],
) -> Vec<StarterPromptItem> {
    if candidates.is_empty() {
        return Vec::new();
    }
    let excluded: HashSet<&str> = exclude_ids.iter().map(String::as_str).collect();

    // Compute dynamic ranking score with rotation & non-repetition
    let mut ranked: Vec<(i32, u64, StarterPromptItem)> = candidates
        .into_iter()
        .map(|item| {
            let mut eff = item.score;
            if excluded.contains(item.id.as_str()) {
                // Keep truly urgent items (merge conflicts / pending decisions) lightly damped,
                // while strongly rotating normal suggestions so "换一批" feels genuinely fresh.
                eff -= if item.score >= 95 { 18 } else { 38 };
            }
            let h = mix_hash(seed, &item.id);
            if seed > 0 && item.score < 85 {
                let jitter = (h % 13) as i32; // 0..=12 deterministic spread per seed
                eff += jitter;
            }
            (eff, h, item)
        })
        .collect();

    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    let mut picked: Vec<StarterPromptItem> = Vec::with_capacity(limit);
    let mut used_indices: HashSet<usize> = HashSet::new();
    let mut category_counts: HashMap<String, usize> = HashMap::new();

    // Pass 1: enforce category diversity (allow up to 2 `repo_activity` items in Global Space)
    for (idx, (_, _, item)) in ranked.iter().enumerate() {
        if picked.len() >= limit {
            break;
        }
        let max_for_cat = if item.category == "repo_activity" { 2 } else { 1 };
        let count = category_counts.get(&item.category).copied().unwrap_or(0);
        if count < max_for_cat {
            used_indices.insert(idx);
            *category_counts.entry(item.category.clone()).or_insert(0) += 1;
            picked.push(item.clone());
        }
    }

    // Pass 2: fill remaining slots if needed
    for (idx, (_, _, item)) in ranked.into_iter().enumerate() {
        if picked.len() >= limit {
            break;
        }
        if used_indices.contains(&idx) {
            continue;
        }
        picked.push(item);
    }

    picked
}

/* =========================================================================
 * 6. Fast Git, TODO, and Manifest Inspectors (< 25ms)
 * ========================================================================= */

#[derive(Debug, Default)]
struct GitCommitLite {
    short_hash: String,
    subject: String,
    rel_time: String,
}

#[derive(Debug, Default)]
struct GitSnapshot {
    is_git_repo: bool,
    branch: Option<String>,
    upstream: Option<String>,
    ahead: usize,
    behind: usize,
    conflict_files: Vec<String>,
    staged_files: Vec<String>,
    modified_files: Vec<String>,
    untracked_files: Vec<String>,
    recent_commits: Vec<GitCommitLite>,
    head_touched_files: Vec<String>,
    stashes: Vec<String>,
    extra_worktree_count: usize,
}

impl GitSnapshot {
    fn total_dirty(&self) -> usize {
        let mut set: HashSet<&str> = HashSet::new();
        for f in &self.conflict_files {
            set.insert(f.as_str());
        }
        for f in &self.staged_files {
            set.insert(f.as_str());
        }
        for f in &self.modified_files {
            set.insert(f.as_str());
        }
        for f in &self.untracked_files {
            set.insert(f.as_str());
        }
        set.len()
    }

    /// Return dirty files prioritizing source code files over lockfiles/generated noise.
    fn prioritized_dirty_files(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        for group in [
            &self.conflict_files,
            &self.modified_files,
            &self.staged_files,
            &self.untracked_files,
        ] {
            for f in group {
                if seen.insert(f.clone()) {
                    files.push(f.clone());
                }
            }
        }
        files.sort_by_key(|f| is_noisy_file(f));
        files
    }
}

fn clean_git_cmd(repo: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(["-c", "core.quotepath=false"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_TERMINAL_PROMPT", "0");
    cmd
}

fn inspect_git_snapshot(repo: &Path) -> GitSnapshot {
    let mut snap = GitSnapshot::default();

    // 1. Single fast `git status --porcelain=v1 -b` call
    let status_out = match clean_git_cmd(repo)
        .args(["status", "--porcelain=v1", "-b", "--untracked-files=normal"])
        .output()
    {
        Ok(o) if o.status.success() => o,
        _ => return snap,
    };

    snap.is_git_repo = true;
    let status_text = String::from_utf8_lossy(&status_out.stdout);
    for line in status_text.lines() {
        if let Some(header) = line.strip_prefix("## ") {
            parse_branch_header(header, &mut snap);
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let raw_path = line[3..].trim();
        let path = if let Some((_, rhs)) = raw_path.rsplit_once(" -> ") {
            rhs.trim().trim_matches('"').to_string()
        } else {
            raw_path.trim_matches('"').to_string()
        };
        if path.is_empty() {
            continue;
        }
        if is_conflict_pair(x, y) {
            snap.conflict_files.push(path);
        } else if x == '?' && y == '?' {
            snap.untracked_files.push(path);
        } else {
            if x != ' ' && x != '?' {
                snap.staged_files.push(path.clone());
            }
            if y != ' ' && y != '?' {
                snap.modified_files.push(path);
            }
        }
    }

    // 2. Fast recent commits (`git log -n 5`)
    if let Ok(log_out) = clean_git_cmd(repo)
        .args(["log", "-n", "5", "--pretty=format:%h%x1f%s%x1f%cr"])
        .output()
    {
        if log_out.status.success() {
            let log_text = String::from_utf8_lossy(&log_out.stdout);
            for line in log_text.lines() {
                let mut parts = line.split('\x1f');
                if let (Some(h), Some(s), Some(t)) = (parts.next(), parts.next(), parts.next()) {
                    let subj = s.trim();
                    if !h.trim().is_empty() && !subj.is_empty() {
                        snap.recent_commits.push(GitCommitLite {
                            short_hash: h.trim().to_string(),
                            subject: subj.to_string(),
                            rel_time: t.trim().to_string(),
                        });
                    }
                }
            }
        }
    }

    // 3. If clean working tree, check files touched by HEAD commit (for TODO scan)
    if snap.total_dirty() == 0 && !snap.recent_commits.is_empty() {
        if let Ok(files_out) = clean_git_cmd(repo)
            .args(["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"])
            .output()
        {
            if files_out.status.success() {
                for line in String::from_utf8_lossy(&files_out.stdout).lines().take(12) {
                    let f = line.trim();
                    if !f.is_empty() && !is_noisy_file(f) {
                        snap.head_touched_files.push(f.to_string());
                    }
                }
            }
        }
    }

    // 4. Stashes (`git stash list -n 5`)
    if let Ok(stash_out) = clean_git_cmd(repo)
        .args(["stash", "list", "-n", "5", "--pretty=format:%gs"])
        .output()
    {
        if stash_out.status.success() {
            for line in String::from_utf8_lossy(&stash_out.stdout).lines() {
                let cleaned = line.trim();
                if !cleaned.is_empty() {
                    snap.stashes.push(cleaned.to_string());
                }
            }
        }
    }

    // 5. Extra worktrees (zero-subprocess filesystem check)
    let worktrees_dir = repo.join(".git").join("worktrees");
    if let Ok(entries) = fs::read_dir(worktrees_dir) {
        snap.extra_worktree_count = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .count();
    }

    snap
}

fn parse_branch_header(header: &str, snap: &mut GitSnapshot) {
    let trimmed = header.trim();
    if let Some(rest) = trimmed.strip_prefix("No commits yet on ") {
        snap.branch = Some(rest.trim().to_string());
        return;
    }
    if trimmed.starts_with("HEAD (no branch)") {
        snap.branch = Some("detached".to_string());
        return;
    }

    // Format: `main...origin/main [ahead 2, behind 1]` or `feat/x`
    let (branch_part, bracket_part) = if let Some(idx) = trimmed.find(" [") {
        (&trimmed[..idx], Some(trimmed[idx + 2..].trim_end_matches(']')))
    } else {
        (trimmed, None)
    };

    if let Some((local, remote)) = branch_part.split_once("...") {
        if !local.trim().is_empty() {
            snap.branch = Some(local.trim().to_string());
        }
        if !remote.trim().is_empty() {
            snap.upstream = Some(remote.trim().to_string());
        }
    } else if !branch_part.trim().is_empty() {
        snap.branch = Some(branch_part.trim().to_string());
    }

    if let Some(meta) = bracket_part {
        for seg in meta.split(',') {
            let s = seg.trim();
            if let Some(n) = s.strip_prefix("ahead ") {
                snap.ahead = n.trim().parse().unwrap_or(0);
            } else if let Some(n) = s.strip_prefix("behind ") {
                snap.behind = n.trim().parse().unwrap_or(0);
            }
        }
    }
}

fn is_conflict_pair(x: char, y: char) -> bool {
    matches!(
        (x, y),
        ('U', _) | (_, 'U') | ('D', 'D') | ('A', 'A')
    )
}

#[derive(Debug, Clone)]
struct TodoHit {
    file: String,
    line: usize,
    text: String,
}

fn scan_recent_todos(repo: &Path, rel_files: &[String]) -> Vec<TodoHit> {
    let mut hits: Vec<TodoHit> = Vec::new();
    for rel in rel_files.iter().filter(|f| !is_noisy_file(f)).take(MAX_TODO_FILES_SCAN) {
        let full = repo.join(rel);
        let Ok(meta) = fs::metadata(&full) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_TODO_FILE_BYTES {
            continue;
        }
        let Ok(content) = fs::read_to_string(&full) else {
            continue;
        };
        for (idx, raw_line) in content.lines().enumerate() {
            if let Some(note) = extract_comment_todo(raw_line) {
                hits.push(TodoHit {
                    file: rel.clone(),
                    line: idx + 1,
                    text: note,
                });
                if hits.len() >= 6 {
                    return hits;
                }
            }
        }
    }
    hits
}

/// Only match comment-style TODO/FIXME/HACK markers so code identifiers like `todoList` are ignored.
fn extract_comment_todo(line: &str) -> Option<String> {
    let trimmed = line.trim();
    let comment_body = if let Some(pos) = trimmed.find("//") {
        &trimmed[pos + 2..]
    } else if let Some(pos) = trimmed.find("/*") {
        &trimmed[pos + 2..]
    } else if let Some(rest) = trimmed.strip_prefix('#') {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("--") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix('*') {
        rest
    } else {
        return None;
    };

    let body = comment_body.trim();
    for marker in ["FIXME", "TODO", "HACK"] {
        if let Some(rest) = body.strip_prefix(marker) {
            let next_ok = rest
                .chars()
                .next()
                .map(|c| matches!(c, ':' | '(' | ' ' | '\t' | '-'))
                .unwrap_or(false);
            if next_ok {
                let cleaned = rest
                    .trim_start_matches([':', ' ', '\t', '-'])
                    .trim_end_matches("*/")
                    .trim();
                if cleaned.len() >= 3 {
                    return Some(format!("{marker}: {}", truncate_chars(cleaned, 60)));
                }
            }
        }
    }
    None
}

#[derive(Debug, Default)]
struct ProjectStackInfo {
    stack_tags: Vec<String>,
    test_or_check_cmd: Option<String>,
}

fn inspect_project_stack(repo: &Path) -> ProjectStackInfo {
    let mut info = ProjectStackInfo::default();
    let mut has_rust = false;
    let mut has_tauri = false;

    if repo.join("src-tauri").join("Cargo.toml").is_file() {
        has_rust = true;
        has_tauri = true;
    } else if repo.join("Cargo.toml").is_file() {
        has_rust = true;
    }

    if has_rust {
        info.stack_tags.push("Rust".to_string());
    }
    if has_tauri {
        info.stack_tags.push("Tauri".to_string());
    }

    // Check package.json
    let pkg_path = repo.join("package.json");
    if pkg_path.is_file() {
        if let Ok(raw) = fs::read_to_string(&pkg_path) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                let deps_has = |name: &str| {
                    val.get("dependencies").and_then(|d| d.get(name)).is_some()
                        || val.get("devDependencies").and_then(|d| d.get(name)).is_some()
                };
                if deps_has("typescript") || repo.join("tsconfig.json").is_file() {
                    info.stack_tags.push("TypeScript".to_string());
                } else {
                    info.stack_tags.push("Node.js".to_string());
                }
                if deps_has("react") {
                    info.stack_tags.push("React".to_string());
                } else if deps_has("vue") {
                    info.stack_tags.push("Vue".to_string());
                } else if deps_has("next") {
                    info.stack_tags.push("Next.js".to_string());
                }

                let pm = if repo.join("pnpm-lock.yaml").is_file() {
                    "pnpm"
                } else if repo.join("bun.lockb").is_file() || repo.join("bun.lock").is_file() {
                    "bun run"
                } else if repo.join("yarn.lock").is_file() {
                    "yarn"
                } else {
                    "npm run"
                };

                if let Some(scripts) = val.get("scripts").and_then(Value::as_object) {
                    for candidate in ["self:check", "check", "test", "typecheck", "lint", "build"] {
                        if scripts.contains_key(candidate) {
                            let cmd = if pm == "pnpm" || pm == "yarn" {
                                format!("{pm} {candidate}")
                            } else if candidate == "test" && pm == "npm run" {
                                "npm test".to_string()
                            } else {
                                format!("{pm} {candidate}")
                            };
                            info.test_or_check_cmd = Some(cmd);
                            break;
                        }
                    }
                }
            }
        }
    }

    if repo.join("pyproject.toml").is_file() || repo.join("requirements.txt").is_file() {
        info.stack_tags.push("Python".to_string());
        if info.test_or_check_cmd.is_none() {
            info.test_or_check_cmd = Some("pytest".to_string());
        }
    }

    if repo.join("go.mod").is_file() {
        info.stack_tags.push("Go".to_string());
        if info.test_or_check_cmd.is_none() {
            info.test_or_check_cmd = Some("go test ./...".to_string());
        }
    }

    if has_rust && info.test_or_check_cmd.is_none() {
        if has_tauri {
            info.test_or_check_cmd =
                Some("cargo test --manifest-path src-tauri/Cargo.toml --lib".to_string());
        } else {
            info.test_or_check_cmd = Some("cargo test".to_string());
        }
    }

    info
}

/* =========================================================================
 * 7. Fast Read-Only SQLite Context Queries (< 10ms)
 * ========================================================================= */

#[derive(Debug, Clone)]
struct ThreadLite {
    id: String,
    slug: String,
    repo: String,
    updated_at: String,
}

#[derive(Debug, Clone)]
struct ReviewFindingLite {
    file: String,
    line: i64,
    severity: String,
    title: String,
}

#[derive(Debug, Clone)]
struct BotRunLite {
    id: String,
    bot_id: String,
    bot_name: String,
    status: String,
    output_summary: String,
    thread_id: Option<String>,
    started_at: String,
}

#[derive(Debug, Clone)]
struct AgentLite {
    handle: String,
    name: String,
    role: String,
}

#[derive(Debug, Clone)]
struct BotLite {
    id: String,
    name: String,
    handle: String,
    description: String,
    scope_summary: String,
    schedule_cron: Option<String>,
    last_run_at: Option<String>,
    last_summary: Option<String>,
}

#[derive(Debug, Default)]
struct RepoDbContext {
    thread_count: usize,
    blocked_thread: Option<ThreadLite>,
    recent_threads: Vec<ThreadLite>,
    undismissed_findings: Vec<ReviewFindingLite>,
    repo_memories: Vec<String>,
    recent_bot_run: Option<BotRunLite>,
    global_agents: Vec<AgentLite>,
}

#[derive(Debug, Default)]
struct GlobalDbContext {
    blocked_thread: Option<ThreadLite>,
    recent_threads: Vec<ThreadLite>,
    recent_threads_7d: usize,
    repo_last_active: HashMap<String, String>,
    recent_bot_run: Option<BotRunLite>,
    custom_bots: Vec<BotLite>,
}

fn open_readonly_db(data_dir: &Path) -> Option<Connection> {
    let db_path = data_dir.join("keel.db");
    if !db_path.is_file() {
        return None;
    }
    let conn = Connection::open(db_path).ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(500));
    Some(conn)
}

fn table_exists(conn: &Connection, table_name: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
        params![table_name],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

fn inspect_repo_db_context(conn: &Connection, repo_id: &str, repo_name: &str) -> RepoDbContext {
    let mut ctx = RepoDbContext::default();

    if table_exists(conn, "threads") {
        // Count non-empty top-level threads in this repo
        ctx.thread_count = conn
            .query_row(
                "SELECT COUNT(*) FROM threads
                 WHERE repo = ?1
                   AND COALESCE(parent_thread_id, '') = ''
                   AND COALESCE(thread_source, '') NOT IN ('subagent', 'bot')
                   AND stream_json != '[]'",
                params![repo_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0) as usize;

        // Check blocked thread or pending question in this repo
        ctx.blocked_thread = find_blocked_thread(conn, Some(repo_id));

        // Recent meaningful threads
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, slug, repo, updated_at FROM threads
             WHERE repo = ?1
               AND COALESCE(parent_thread_id, '') = ''
               AND COALESCE(thread_source, '') NOT IN ('subagent', 'bot')
               AND stream_json != '[]'
               AND TRIM(slug) != ''
               AND TRIM(slug) != '新对话'
             ORDER BY updated_at DESC
             LIMIT 4",
        ) {
            if let Ok(rows) = stmt.query_map(params![repo_id], |r| {
                Ok(ThreadLite {
                    id: r.get(0)?,
                    slug: r.get(1)?,
                    repo: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            }) {
                for row in rows.flatten() {
                    if ctx
                        .blocked_thread
                        .as_ref()
                        .map(|b| b.id == row.id)
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    ctx.recent_threads.push(row);
                }
            }
        }
    }

    // Undismissed AI Review findings for this repo
    if table_exists(conn, "ai_review_findings") && table_exists(conn, "threads") {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT f.file, f.line, f.severity, f.title
             FROM ai_review_findings f
             INNER JOIN threads t ON t.id = f.thread_id
             WHERE t.repo = ?1 AND f.dismissed = 0
             ORDER BY CASE f.severity WHEN 'P0' THEN 0 WHEN 'P1' THEN 1 ELSE 2 END, f.created_at DESC
             LIMIT 6",
        ) {
            if let Ok(rows) = stmt.query_map(params![repo_id], |r| {
                Ok(ReviewFindingLite {
                    file: r.get(0)?,
                    line: r.get(1)?,
                    severity: r.get(2)?,
                    title: r.get(3)?,
                })
            }) {
                ctx.undismissed_findings = rows.flatten().collect();
            }
        }
    }

    // Repo-specific memories
    if table_exists(conn, "memories") {
        let like_name = format!("%{repo_name}%");
        if let Ok(mut stmt) = conn.prepare(
            "SELECT text FROM memories
             WHERE enabled != 0
               AND tier IN ('L2', 'L3')
               AND (
                 source_repo = ?1 OR target_repo = ?1
                 OR source_repo = ?2 OR target_repo = ?2
                 OR scope LIKE ?3
               )
             ORDER BY updated_at DESC
             LIMIT 3",
        ) {
            if let Ok(rows) = stmt.query_map(params![repo_id, repo_name, like_name], |r| {
                r.get::<_, String>(0)
            }) {
                ctx.repo_memories = rows
                    .flatten()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
        }
    }

    // Recent Bot run related to this repo
    if table_exists(conn, "bot_runs") && table_exists(conn, "shared_bots") {
        let like_name = format!("%{repo_name}%");
        let like_id = format!("%{repo_id}%");
        ctx.recent_bot_run = conn
            .query_row(
                "SELECT r.id, r.bot_id, r.bot_name, r.status, r.output_summary, r.thread_id, r.started_at
                 FROM bot_runs r
                 LEFT JOIN shared_bots b ON b.id = r.bot_id
                 WHERE b.scope_summary LIKE ?1
                    OR b.scope_summary LIKE ?2
                    OR r.prompt LIKE ?1
                 ORDER BY r.started_at DESC
                 LIMIT 1",
                params![like_name, like_id],
                |r| {
                    Ok(BotRunLite {
                        id: r.get(0)?,
                        bot_id: r.get(1)?,
                        bot_name: r.get(2)?,
                        status: r.get(3)?,
                        output_summary: r.get(4)?,
                        thread_id: r.get(5)?,
                        started_at: r.get(6)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten();
    }

    // Global specialist agents
    if table_exists(conn, "global_agents") {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT handle, name, role FROM global_agents ORDER BY sort_order ASC, updated_at DESC LIMIT 3",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok(AgentLite {
                    handle: r.get(0)?,
                    name: r.get(1)?,
                    role: r.get(2)?,
                })
            }) {
                ctx.global_agents = rows.flatten().collect();
            }
        }
    }

    ctx
}

fn inspect_global_db_context(conn: &Connection, _repos: &[RepoWorkspace]) -> GlobalDbContext {
    let mut ctx = GlobalDbContext::default();

    if table_exists(conn, "threads") {
        ctx.blocked_thread = find_blocked_thread(conn, None);

        // Last active timestamp per repo
        if let Ok(mut stmt) = conn.prepare(
            "SELECT repo, MAX(updated_at) FROM threads
             WHERE repo != '__global__' AND stream_json != '[]'
             GROUP BY repo",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            }) {
                for (repo, ts) in rows.flatten() {
                    ctx.repo_last_active.insert(repo, ts);
                }
            }
        }

        // Count recent 7d threads
        let cutoff = (Utc::now() - chrono::Duration::days(7)).to_rfc3339();
        ctx.recent_threads_7d = conn
            .query_row(
                "SELECT COUNT(*) FROM threads
                 WHERE COALESCE(parent_thread_id, '') = ''
                   AND COALESCE(thread_source, '') NOT IN ('subagent', 'bot')
                   AND stream_json != '[]'
                   AND updated_at >= ?1",
                params![cutoff],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            .max(0) as usize;

        // Recent meaningful top-level threads across all repos
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, slug, repo, updated_at FROM threads
             WHERE COALESCE(parent_thread_id, '') = ''
               AND COALESCE(thread_source, '') NOT IN ('subagent', 'bot')
               AND stream_json != '[]'
               AND TRIM(slug) != ''
               AND TRIM(slug) != '新对话'
             ORDER BY updated_at DESC
             LIMIT 6",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok(ThreadLite {
                    id: r.get(0)?,
                    slug: r.get(1)?,
                    repo: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            }) {
                for row in rows.flatten() {
                    if ctx
                        .blocked_thread
                        .as_ref()
                        .map(|b| b.id == row.id)
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    ctx.recent_threads.push(row);
                }
            }
        }
    }

    // Recent Bot Run across all bots
    if table_exists(conn, "bot_runs") {
        let cutoff = (Utc::now() - chrono::Duration::days(7)).to_rfc3339();
        ctx.recent_bot_run = conn
            .query_row(
                "SELECT id, bot_id, bot_name, status, output_summary, thread_id, started_at
                 FROM bot_runs
                 WHERE started_at >= ?1
                 ORDER BY started_at DESC
                 LIMIT 1",
                params![cutoff],
                |r| {
                    Ok(BotRunLite {
                        id: r.get(0)?,
                        bot_id: r.get(1)?,
                        bot_name: r.get(2)?,
                        status: r.get(3)?,
                        output_summary: r.get(4)?,
                        thread_id: r.get(5)?,
                        started_at: r.get(6)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten();
    }

    // Custom (non-native) shared bots
    if table_exists(conn, "shared_bots") {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, name, handle, description, scope_summary, schedule_cron, last_run_at, last_summary
             FROM shared_bots
             WHERE is_native = 0 AND id != ?1
             ORDER BY updated_at DESC
             LIMIT 3",
        ) {
            if let Ok(rows) = stmt.query_map(params![NATIVE_MASCOT_BOT_ID], |r| {
                Ok(BotLite {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    handle: r.get(2)?,
                    description: r.get(3)?,
                    scope_summary: r.get(4)?,
                    schedule_cron: r.get(5)?,
                    last_run_at: r.get(6)?,
                    last_summary: r.get(7)?,
                })
            }) {
                ctx.custom_bots = rows.flatten().collect();
            }
        }
    }

    ctx
}

fn find_blocked_thread(conn: &Connection, repo_filter: Option<&str>) -> Option<ThreadLite> {
    // Prefer pending structured_question_sets first
    if table_exists(conn, "structured_question_sets") {
        let res = if let Some(rid) = repo_filter {
            conn.query_row(
                "SELECT t.id, t.slug, t.repo, t.updated_at
                 FROM structured_question_sets q
                 INNER JOIN threads t ON t.id = q.thread_id
                 WHERE q.status = 'pending' AND t.repo = ?1
                 ORDER BY q.created_at DESC
                 LIMIT 1",
                params![rid],
                |r| {
                    Ok(ThreadLite {
                        id: r.get(0)?,
                        slug: r.get(1)?,
                        repo: r.get(2)?,
                        updated_at: r.get(3)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
        } else {
            conn.query_row(
                "SELECT t.id, t.slug, t.repo, t.updated_at
                 FROM structured_question_sets q
                 INNER JOIN threads t ON t.id = q.thread_id
                 WHERE q.status = 'pending'
                 ORDER BY q.created_at DESC
                 LIMIT 1",
                [],
                |r| {
                    Ok(ThreadLite {
                        id: r.get(0)?,
                        slug: r.get(1)?,
                        repo: r.get(2)?,
                        updated_at: r.get(3)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
        };
        if res.is_some() {
            return res;
        }
    }

    // Fallback: thread marked `blocked` or with non-empty `pending_question_json`
    if let Some(rid) = repo_filter {
        conn.query_row(
            "SELECT id, slug, repo, updated_at FROM threads
             WHERE repo = ?1
               AND COALESCE(parent_thread_id, '') = ''
               AND (project_state = 'blocked' OR COALESCE(pending_question_json, '') != '')
             ORDER BY updated_at DESC
             LIMIT 1",
            params![rid],
            |r| {
                Ok(ThreadLite {
                    id: r.get(0)?,
                    slug: r.get(1)?,
                    repo: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    } else {
        conn.query_row(
            "SELECT id, slug, repo, updated_at FROM threads
             WHERE COALESCE(parent_thread_id, '') = ''
               AND (project_state = 'blocked' OR COALESCE(pending_question_json, '') != '')
             ORDER BY updated_at DESC
             LIMIT 1",
            [],
            |r| {
                Ok(ThreadLite {
                    id: r.get(0)?,
                    slug: r.get(1)?,
                    repo: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }
}

fn load_bot_lite(conn: &Connection, bot_id: &str) -> Option<BotLite> {
    if !table_exists(conn, "shared_bots") {
        return None;
    }
    conn.query_row(
        "SELECT id, name, handle, description, scope_summary, schedule_cron, last_run_at, last_summary
         FROM shared_bots
         WHERE id = ?1
         LIMIT 1",
        params![bot_id],
        |r| {
            Ok(BotLite {
                id: r.get(0)?,
                name: r.get(1)?,
                handle: r.get(2)?,
                description: r.get(3)?,
                scope_summary: r.get(4)?,
                schedule_cron: r.get(5)?,
                last_run_at: r.get(6)?,
                last_summary: r.get(7)?,
            })
        },
    )
    .optional()
    .ok()
    .flatten()
}

/* =========================================================================
 * 8. Formatting & Utility Helpers
 * ========================================================================= */

fn extract_bot_purpose(description: &str) -> String {
    let raw = description.trim();
    if raw.is_empty() {
        return String::new();
    }
    if let Some(idx) = raw.find(BOT_META_MARKER_PREFIX) {
        raw[..idx].trim().to_string()
    } else {
        raw.to_string()
    }
}

fn is_default_branch_name(branch: &str, configured_default: Option<&str>) -> bool {
    if let Some(def) = configured_default {
        if branch.eq_ignore_ascii_case(def.trim()) {
            return true;
        }
    }
    matches!(branch, "main" | "master" | "develop" | "trunk" | "detached")
}

fn is_noisy_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".lock")
        || lower.ends_with("-lock.json")
        || lower.ends_with("-lock.yaml")
        || lower.ends_with(".min.js")
        || lower.ends_with(".min.css")
        || lower.ends_with(".map")
        || lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
        || lower.ends_with(".ico")
        || lower.ends_with(".svg")
        || lower.ends_with(".pdf")
        || lower.ends_with(".wasm")
        || lower.ends_with(".icns")
        || lower.starts_with("dist/")
        || lower.starts_with("target/")
        || lower.starts_with("node_modules/")
}

fn short_basename(path: &str) -> String {
    PathBuf::from(path)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string())
}

fn format_file_list_short(files: &[String], max_names: usize) -> String {
    if files.is_empty() {
        return "当前文件".to_string();
    }
    let names: Vec<String> = files
        .iter()
        .take(max_names)
        .map(|f| truncate_chars(&short_basename(f), 22))
        .collect();
    if files.len() > max_names {
        format!("{} 等 {} 个文件", names.join("、"), files.len())
    } else {
        names.join("、")
    }
}

fn compact_repo_tag(name: &str) -> String {
    compact_tag(name, 10)
}

fn compact_tag(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut s: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    let clean = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() <= max_chars {
        clean
    } else {
        let mut s: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

fn format_relative_time(rfc3339: &str) -> Option<String> {
    let parsed = DateTime::parse_from_rfc3339(rfc3339).ok()?.with_timezone(&Utc);
    let secs = (Utc::now() - parsed).num_seconds().max(0);
    if secs < 90 {
        Some("刚刚".to_string())
    } else if secs < 3600 {
        Some(format!("{} 分钟前", secs / 60))
    } else if secs < 86_400 {
        Some(format!("{} 小时前", secs / 3600))
    } else if secs < 86_400 * 30 {
        Some(format!("{} 天前", secs / 86_400))
    } else {
        Some(format!("{} 个月前", secs / (86_400 * 30)))
    }
}

fn simple_hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn mix_hash(seed: u64, key: &str) -> u64 {
    let mut h = simple_hash(key) ^ seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}

/* =========================================================================
 * 9. Unit Tests
 * ========================================================================= */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::CreateThreadRequest;
    use tempfile::TempDir;

    fn init_git_repo(dir: &Path) {
        let run = |args: &[&str]| {
            let status = clean_git_cmd(dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "Keel Test")
                .env("GIT_AUTHOR_EMAIL", "test@keel.local")
                .env("GIT_COMMITTER_NAME", "Keel Test")
                .env("GIT_COMMITTER_EMAIL", "test@keel.local")
                .status()
                .expect("git command should run");
            assert!(status.success(), "git {:?} failed", args);
        };
        run(&["init", "-b", "main"]);
        fs::write(
            dir.join("package.json"),
            r#"{"name":"demo","scripts":{"test":"vitest"},"devDependencies":{"typescript":"^5.0.0","react":"^19.0.0"}}"#,
        )
        .unwrap();
        fs::write(dir.join("app.ts"), "export const x = 1;\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-m", "feat: initial demo app"]);
    }

    #[test]
    fn repo_starters_reflect_live_git_dirty_files_and_todos() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join("data");
        let repo_dir = tmp.path().join("demo-repo");
        fs::create_dir_all(&repo_dir).unwrap();
        init_git_repo(&repo_dir);

        // Introduce an uncommitted change with a real TODO comment
        fs::write(
            repo_dir.join("app.ts"),
            "export const x = 2;\n// TODO: handle empty input gracefully\n",
        )
        .unwrap();

        let store = Store::open_in_dir(data_dir).unwrap();
        let repo = store
            .add_repo("demo-repo".to_string(), repo_dir.display().to_string())
            .unwrap();

        let resp = build_starter_prompts(
            &store,
            &GetStarterPromptsRequest {
                repo_id: repo.id.clone(),
                repo_path: None,
                bot_id: None,
                seed: 0,
                exclude_ids: vec![],
                limit: Some(4),
                ready_engine_count: Some(2),
            },
        );

        assert!(resp.total_candidates >= 5);
        assert_eq!(resp.items.len(), 4);
        assert!(
            resp.items.iter().any(|i| i.tag == "审查" && i.title.contains("app.ts")),
            "expected dirty file review starter naming app.ts, got: {:?}",
            resp.items
        );
        assert!(
            resp.items.iter().any(|i| i.tag == "TODO" && i.title.contains("app.ts")),
            "expected TODO starter naming app.ts, got: {:?}",
            resp.items
        );
        assert!(
            resp.context_hint
                .as_deref()
                .unwrap_or("")
                .contains("1 个未提交改动"),
            "unexpected context_hint: {:?}",
            resp.context_hint
        );
    }

    #[test]
    fn refresh_rotation_deprioritizes_excluded_items() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join("data");
        let repo_dir = tmp.path().join("demo-repo");
        fs::create_dir_all(&repo_dir).unwrap();
        init_git_repo(&repo_dir);
        fs::write(repo_dir.join("app.ts"), "export const x = 3;\n").unwrap();

        let store = Store::open_in_dir(data_dir).unwrap();
        let repo = store
            .add_repo("demo-repo".to_string(), repo_dir.display().to_string())
            .unwrap();

        let first = build_starter_prompts(
            &store,
            &GetStarterPromptsRequest {
                repo_id: repo.id.clone(),
                seed: 0,
                exclude_ids: vec![],
                limit: Some(4),
                ..Default::default()
            },
        );
        let first_ids: Vec<String> = first.items.iter().map(|i| i.id.clone()).collect();

        let second = build_starter_prompts(
            &store,
            &GetStarterPromptsRequest {
                repo_id: repo.id,
                seed: 1,
                exclude_ids: first_ids.clone(),
                limit: Some(4),
                ..Default::default()
            },
        );
        let second_ids: Vec<String> = second.items.iter().map(|i| i.id.clone()).collect();

        assert_ne!(
            first_ids, second_ids,
            "refreshing with seed+exclude_ids must surface different contextual starters"
        );
    }

    #[test]
    fn global_space_surfaces_dirty_repo_and_hides_setup_when_ready() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join("data");
        let repo_dir = tmp.path().join("keel-demo");
        fs::create_dir_all(&repo_dir).unwrap();
        init_git_repo(&repo_dir);
        fs::write(repo_dir.join("app.ts"), "export const x = 42;\n").unwrap();

        let store = Store::open_in_dir(data_dir).unwrap();
        let repo = store
            .add_repo("keel-demo".to_string(), repo_dir.display().to_string())
            .unwrap();
        let _ = store.create_thread(CreateThreadRequest {
            id: Some("t-1".to_string()),
            slug: "优化启动速度".to_string(),
            repo: repo.id.clone(),
            title_source: Some("user".to_string()),
            thread_source: None,
            delegated_agent_handle: None,
        });

        let resp = build_starter_prompts(
            &store,
            &GetStarterPromptsRequest {
                repo_id: GLOBAL_SPACE_ID.to_string(),
                seed: 0,
                limit: Some(4),
                ready_engine_count: Some(2),
                ..Default::default()
            },
        );

        assert!(
            resp.items
                .iter()
                .any(|i| i.target_repo_id.as_deref() == Some(repo.id.as_str())
                    && i.title.contains("keel-demo")),
            "expected dirty repo action in global space, got: {:?}",
            resp.items
        );
        assert!(
            !resp.items.iter().any(|i| i.action == "open_settings_providers"),
            "should NOT show setup provider item when engines are ready"
        );
    }

    #[test]
    fn parse_branch_header_extracts_ahead_and_behind() {
        let mut snap = GitSnapshot::default();
        parse_branch_header("feat/dynamic...origin/feat/dynamic [ahead 3, behind 2]", &mut snap);
        assert_eq!(snap.branch.as_deref(), Some("feat/dynamic"));
        assert_eq!(snap.upstream.as_deref(), Some("origin/feat/dynamic"));
        assert_eq!(snap.ahead, 3);
        assert_eq!(snap.behind, 2);
    }

    #[test]
    fn extract_comment_todo_ignores_identifiers() {
        assert_eq!(
            extract_comment_todo("  // TODO: add retry jitter"),
            Some("TODO: add retry jitter".to_string())
        );
        assert_eq!(
            extract_comment_todo("const todoList = [];"),
            None
        );
    }

    #[test]
    fn clean_repo_omits_dirty_review_and_uses_commit_and_stack() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join("data");
        let repo_dir = tmp.path().join("clean-repo");
        fs::create_dir_all(&repo_dir).unwrap();
        init_git_repo(&repo_dir);

        let store = Store::open_in_dir(data_dir).unwrap();
        let repo = store
            .add_repo("clean-repo".to_string(), repo_dir.display().to_string())
            .unwrap();

        let resp = build_starter_prompts(
            &store,
            &GetStarterPromptsRequest {
                repo_id: repo.id,
                seed: 0,
                limit: Some(4),
                ..Default::default()
            },
        );

        assert!(
            !resp.items.iter().any(|i| i.category == "git_dirty_review"),
            "clean repo should NOT suggest reviewing uncommitted changes: {:?}",
            resp.items
        );
        assert!(
            resp.items.iter().any(|i| i.category == "git_commit"),
            "clean repo should surface recent commit review: {:?}",
            resp.items
        );
        assert!(
            resp.items.iter().any(|i| i.category == "stack_check" && i.title.contains("npm test")),
            "clean repo should detect npm test script from package.json: {:?}",
            resp.items
        );
    }

    #[test]
    fn mascot_bot_chat_returns_dynamic_starters() {
        let tmp = TempDir::new().unwrap();
        let store = Store::open_in_dir(tmp.path().join("data")).unwrap();

        let resp = build_starter_prompts(
            &store,
            &GetStarterPromptsRequest {
                repo_id: GLOBAL_SPACE_ID.to_string(),
                bot_id: Some(NATIVE_MASCOT_BOT_ID.to_string()),
                seed: 0,
                limit: Some(4),
                ..Default::default()
            },
        );

        assert!(!resp.items.is_empty());
        assert!(resp.context_hint.is_some());
    }
}
