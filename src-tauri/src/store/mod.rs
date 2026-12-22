pub mod bot_todos;
pub mod files;
pub mod mesh_store;
pub mod messages;
pub mod migration;
pub mod queue;
pub mod schema;
pub mod seed;

use crate::traits::StoreApi;
use crate::types::{
    AcpEngineOverride, AgentMemoryItem, AppSettings, CreateGlobalAgentRequest, CreateThreadRequest,
    CustomAcpAgent, DeviceScope, DiffFile, EngineId, GlobalAgent, InlineNote, KeelExtension,
    LivingArtifact, MemoryProjects, MemoryQueryRequest, MemoryScope, MemoryTier,
    MemoryUpsertRequest, PairedDevice, PermissionMode, ProjectRun, RemoteHostRecord, RepoWorkspace,
    StreamItem, SwarmBoardPost, SwarmSnapshot, ThemeId, UpdateGlobalAgentRequest, WorkerNode,
    WorkerStatus, DEFAULT_UPDATE_GITEA_REPO, DEFAULT_UPDATE_GITEA_URL,
};
use anyhow::{anyhow, bail, Context, Result};
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const REPO_ACCENTS: &[&str] = &[
    "var(--accent-ink)",
    "var(--warn-ink)",
    "var(--ok-ink)",
    "#A78BFA",
    "#38BDF8",
];

/// SQLite + FTS5 persistent store (`~/.keel/keel.db` + `~/.keel/agents/*.toml` + `~/.keel/config.toml`).
pub struct Store {
    data_dir: PathBuf,
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open_default() -> Result<Self> {
        let data_dir = migration::resolve_default_data_dir()?;
        Self::open_in_dir(data_dir)
    }

    pub fn open_in_dir(data_dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&data_dir)
            .with_context(|| format!("create data dir {}", data_dir.display()))?;
        std::fs::create_dir_all(files::agents_dir(&data_dir))
            .with_context(|| format!("create agents dir under {}", data_dir.display()))?;

        let db_path = data_dir.join("keel.db");
        let mut conn = Connection::open(&db_path)
            .with_context(|| format!("open sqlite database {}", db_path.display()))?;
        schema::init_schema(&conn)?;
        messages::init_thread_messages_schema(&conn)?;
        // Clear transient active-turn firewall taint left over from any unclean previous exit
        // (persistent `threads.firewall_tainted` and queued card flags are preserved).
        conn.execute(
            "UPDATE threads SET active_turn_firewall_tainted = 0 WHERE active_turn_firewall_tainted != 0",
            [],
        )?;

        let seeded: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = 'seeded'", [], |row| {
                row.get(0)
            })
            .optional()?;

        if seeded.is_none() {
            Self::seed_initial_data(&mut conn, &data_dir)?;
        }

        let store = Self {
            data_dir,
            conn: Mutex::new(conn),
        };

        store.sync_config_toml_on_startup()?;
        store.prune_unmodified_legacy_default_agents_once()?;
        store.prune_removed_browser_stage_extension_once()?;
        store.sync_agent_tomls_on_startup()?;
        // NOTE(#33 onboarding): When `#33` (`backfill_onboarding_completed_if_existing_conn`) is
        // merged here, it MUST run BEFORE `prune_native_keel_bot_once` so users whose only prior
        // history was a non-empty native `@keel` chat still receive historical onboarding backfill.
        store.prune_native_keel_bot_once()?;
        {
            let conn = store.lock_conn()?;
            crate::commands::permissions_mcp::migrate_legacy_ext_mcp_servers_once(&conn)
                .map_err(|e| anyhow!(e))?;
        }

        Ok(store)
    }

    pub fn data_dir(&self) -> &PathBuf {
        &self.data_dir
    }

    fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| anyhow!("SQLite store mutex poisoned"))
    }

    fn seed_initial_data(conn: &mut Connection, data_dir: &Path) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction()?;

        // 1. Default settings (Geist light theme by default)
        tx.execute(
            r#"
            INSERT OR IGNORE INTO settings
                (id, theme, default_editor, auto_internal_align, permission_mode, default_engine, acp_overrides_json, custom_acp_agents_json, updated_at)
            VALUES (1, 'geist', 'Zed', 1, 'auto_edits', 'AGY', '{}', '[]', ?1)
            "#,
            params![now],
        )?;

        // 2. Seed repos
        for (idx, repo) in seed::seed_repos().into_iter().enumerate() {
            tx.execute(
                r#"
                INSERT OR IGNORE INTO repos
                    (id, short, name, path, accent, default_branch, firewall, sort_order, created_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                "#,
                params![
                    repo.id,
                    repo.short,
                    repo.name,
                    repo.path,
                    repo.accent,
                    repo.default_branch,
                    bool_to_int(repo.firewall),
                    idx as i64,
                    repo.created_at.unwrap_or_else(|| now.clone()),
                ],
            )?;
        }

        // 3. Seed global agents & 3-tier cross-project memories
        let (agents, memories) = seed::seed_global_agents();
        for (idx, agent) in agents.into_iter().enumerate() {
            let skills_json = serde_json::to_string(&agent.skills)?;
            let memory_projects_json = serde_json::to_string(&agent.memory_projects)?;
            let gme = agent.memory_scope == MemoryScope::Global;
            tx.execute(
                r#"
                INSERT OR IGNORE INTO global_agents
                    (id, handle, name, engine, role, instructions, auto_trigger, skills_json,
                     global_memory_enabled, memory_scope, memory_projects_json,
                     sort_order, created_at, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                "#,
                params![
                    agent.id,
                    agent.handle,
                    agent.name,
                    agent.engine.as_str(),
                    agent.role,
                    agent.instructions,
                    agent.auto_trigger,
                    skills_json,
                    bool_to_int(gme),
                    agent.memory_scope.as_str(),
                    memory_projects_json,
                    idx as i64,
                    now,
                    now,
                ],
            )?;
        }

        for mem in memories {
            let tags_json = serde_json::to_string(&mem.tags)?;
            let tags_text = mem.tags.join(" ");
            tx.execute(
                r#"
                INSERT OR IGNORE INTO memories
                    (id, agent_id, tier, scope, text, tags_json, tags_text, source_repo,
                     target_repo, enabled, created_at, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                "#,
                params![
                    mem.id,
                    mem.agent_id,
                    mem.tier.as_str(),
                    mem.scope,
                    mem.text,
                    tags_json,
                    tags_text,
                    mem.source_repo,
                    mem.target_repo,
                    bool_to_int(mem.enabled),
                    mem.created_at.unwrap_or_else(|| now.clone()),
                    mem.updated_at.unwrap_or_else(|| now.clone()),
                ],
            )?;
        }

        // 4. Seed extensions
        for (idx, ext) in seed::seed_extensions().into_iter().enumerate() {
            tx.execute(
                r#"
                INSERT OR IGNORE INTO extensions
                    (id, name, category, author, desc, installed, connected, panel_enabled, vendor_logo, sort_order)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                "#,
                params![
                    ext.id,
                    ext.name,
                    ext.category,
                    ext.author,
                    ext.desc,
                    bool_to_int(ext.installed),
                    ext.connected.map(bool_to_int),
                    ext.panel_enabled.map(bool_to_int),
                    ext.vendor_logo,
                    idx as i64,
                ],
            )?;
        }

        // 5. Seed threads
        for (idx, thread) in seed::seed_threads().into_iter().enumerate() {
            Self::insert_thread_tx(&tx, &thread, idx as i64, &now)?;
        }

        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('seeded', '1')",
            [],
        )?;

        tx.commit()?;

        // Ensure default directories exist
        let _ = std::fs::create_dir_all(files::agents_dir(data_dir));
        Ok(())
    }

    fn sync_config_toml_on_startup(&self) -> Result<()> {
        match files::read_config_toml(&self.data_dir) {
            Ok(Some(mut toml_settings)) => {
                let conn = self.lock_conn()?;
                if toml_settings.update_gitea_token.is_none() {
                    let existing_token: Option<String> = conn
                        .query_row(
                            "SELECT update_gitea_token FROM settings WHERE id = 1",
                            [],
                            |r| r.get(0),
                        )
                        .optional()?
                        .flatten()
                        .map(|s: String| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    toml_settings.update_gitea_token = existing_token;
                }
                Self::save_settings_conn(&conn, &toml_settings)?;
            }
            Ok(None) => {
                let current = self.get_settings()?;
                files::write_config_toml(&self.data_dir, &current)?;
            }
            Err(err) => {
                tracing::warn!(
                    "Failed to parse existing config.toml (keeping SQLite settings): {err}"
                );
            }
        }
        Ok(())
    }

    /// One-time cleanup migration for pre-0.4.2 databases: removes the 3 untouched legacy
    /// default-seeded specialist rows (`agent-reviewer`, `agent-architect`, `agent-security`)
    /// and their unmodified `.toml` files so existing users also start with zero default Bots.
    /// Any agent customized by the user (changed name/instructions or attached memories) is preserved.
    fn prune_unmodified_legacy_default_agents_once(&self) -> Result<()> {
        const MIGRATION_KEY: &str = "pruned_default_seeded_agents_v1";
        const LEGACY_DEFAULTS: &[(&str, &str, &str, &str)] = &[
            (
                "agent-reviewer",
                "@reviewer",
                "代码审查专家",
                "只读审查当前 Diff 或指定文件，优先指出逻辑缺陷、并发/资源泄漏与测试缺口，避免无意义风格挑刺。",
            ),
            (
                "agent-architect",
                "@architect",
                "架构顾问",
                "坚持最小复杂度与清晰模块边界，先给出结构方案与取舍，再进入实现细节。",
            ),
            (
                "agent-security",
                "@security",
                "安全审计专家",
                "重点检查鉴权绕过、命令/SQL 注入、路径穿越与敏感凭证暴露，并给出具体修复建议。",
            ),
        ];

        let mut handles_to_remove_toml: Vec<(&str, &str)> = Vec::new();
        {
            let conn = self.lock_conn()?;
            let already: Option<String> = conn
                .query_row(
                    "SELECT value FROM meta WHERE key = ?1",
                    params![MIGRATION_KEY],
                    |row| row.get(0),
                )
                .optional()?;
            if already.is_some() {
                return Ok(());
            }

            for &(id, handle, default_name, default_instructions) in LEGACY_DEFAULTS {
                let row: Option<(String, String)> = conn
                    .query_row(
                        "SELECT name, instructions FROM global_agents WHERE id = ?1",
                        params![id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((name, instructions)) = row {
                    let mem_count: i64 = conn
                        .query_row(
                            "SELECT COUNT(*) FROM memories WHERE agent_id = ?1",
                            params![id],
                            |r| r.get(0),
                        )
                        .unwrap_or(0);
                    if mem_count == 0
                        && name.trim() == default_name
                        && instructions.trim() == default_instructions
                    {
                        conn.execute("DELETE FROM global_agents WHERE id = ?1", params![id])?;
                        handles_to_remove_toml.push((handle, default_instructions));
                    }
                }
            }

            conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, '1')",
                params![MIGRATION_KEY],
            )?;
        }

        for (handle, default_instructions) in handles_to_remove_toml {
            let path = files::agent_toml_path(&self.data_dir, handle);
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if raw.contains(default_instructions) {
                    let _ = files::remove_agent_toml(&self.data_dir, handle);
                }
            }
        }

        Ok(())
    }

    /// One-time cleanup migration removing the retired built-in `browser-stage` extension row
    /// from existing user databases after the embedded browser feature was removed.
    fn prune_removed_browser_stage_extension_once(&self) -> Result<()> {
        const MIGRATION_KEY: &str = "pruned_browser_stage_extension_v1";
        let conn = self.lock_conn()?;
        let already: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                params![MIGRATION_KEY],
                |row| row.get(0),
            )
            .optional()?;
        if already.is_some() {
            return Ok(());
        }
        conn.execute("DELETE FROM extensions WHERE id = 'browser-stage'", [])?;
        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, '1')",
            params![MIGRATION_KEY],
        )?;
        Ok(())
    }

    fn sync_agent_tomls_on_startup(&self) -> Result<()> {
        let disk_agents = files::read_all_agent_tomls(&self.data_dir)?;
        let now = chrono::Utc::now().to_rfc3339();

        {
            let conn = self.lock_conn()?;
            for agent in disk_agents {
                let handle = files::normalize_handle(&agent.handle);
                let skills_json = serde_json::to_string(&agent.skills)?;
                let memory_projects_json = serde_json::to_string(&agent.memory_projects)?;
                let gme = agent.memory_scope == MemoryScope::Global;
                let existing_id: Option<String> = conn
                    .query_row(
                        "SELECT id FROM global_agents WHERE id = ?1 OR LOWER(handle) = LOWER(?2) LIMIT 1",
                        params![agent.id, handle],
                        |row| row.get(0),
                    )
                    .optional()?;

                if let Some(eid) = existing_id {
                    conn.execute(
                        r#"
                        UPDATE global_agents
                        SET handle = ?1,
                            name = ?2,
                            engine = ?3,
                            role = ?4,
                            instructions = ?5,
                            auto_trigger = ?6,
                            skills_json = ?7,
                            global_memory_enabled = ?8,
                            memory_scope = ?9,
                            memory_projects_json = ?10,
                            updated_at = ?11
                        WHERE id = ?12
                        "#,
                        params![
                            handle,
                            agent.name,
                            agent.engine.as_str(),
                            agent.role,
                            agent.instructions,
                            agent.auto_trigger,
                            skills_json,
                            bool_to_int(gme),
                            agent.memory_scope.as_str(),
                            memory_projects_json,
                            now,
                            eid,
                        ],
                    )?;
                } else {
                    let next_sort: i64 = conn.query_row(
                        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM global_agents",
                        [],
                        |row| row.get(0),
                    )?;
                    conn.execute(
                        r#"
                        INSERT INTO global_agents
                            (id, handle, name, engine, role, instructions, auto_trigger,
                             skills_json, global_memory_enabled, memory_scope, memory_projects_json,
                             sort_order, created_at, updated_at)
                        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                        "#,
                        params![
                            agent.id,
                            handle,
                            agent.name,
                            agent.engine.as_str(),
                            agent.role,
                            agent.instructions,
                            agent.auto_trigger,
                            skills_json,
                            bool_to_int(gme),
                            agent.memory_scope.as_str(),
                            memory_projects_json,
                            next_sort,
                            now,
                            now,
                        ],
                    )?;
                }
            }
        }

        // Write out any DB agents that don't yet have a TOML file on disk.
        let all_agents = self.list_global_agents()?;
        for agent in &all_agents {
            let path = files::agent_toml_path(&self.data_dir, &agent.handle);
            if !path.exists() {
                files::write_agent_toml(&self.data_dir, agent)?;
            }
        }

        Ok(())
    }

    fn save_settings_conn(conn: &Connection, settings: &AppSettings) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        let acp_overrides_json = serde_json::to_string(&settings.acp_overrides)?;
        let custom_acp_agents_json = serde_json::to_string(&settings.custom_acp_agents)?;
        let auto_align = settings.permission_mode != PermissionMode::Supervised;
        let update_gitea_url = if settings.update_gitea_url.trim().is_empty() {
            DEFAULT_UPDATE_GITEA_URL.to_string()
        } else {
            settings.update_gitea_url.trim().to_string()
        };
        let update_gitea_repo = if settings.update_gitea_repo.trim().is_empty() {
            DEFAULT_UPDATE_GITEA_REPO.to_string()
        } else {
            settings.update_gitea_repo.trim().to_string()
        };
        let update_gitea_token = settings
            .update_gitea_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let push_webhook_url = settings
            .push_webhook_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        conn.execute(
            r#"
            INSERT INTO settings
                (id, theme, default_editor, auto_internal_align, permission_mode, default_engine,
                 acp_overrides_json, custom_acp_agents_json,
                 auto_check_updates, auto_install_updates, update_gitea_url, update_gitea_repo,
                 update_gitea_token, update_include_prerelease, push_webhook_url,
                 queue_follow_ups_while_busy, updated_at)
            VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
            ON CONFLICT(id) DO UPDATE SET
                theme = excluded.theme,
                default_editor = excluded.default_editor,
                auto_internal_align = excluded.auto_internal_align,
                permission_mode = excluded.permission_mode,
                default_engine = excluded.default_engine,
                acp_overrides_json = excluded.acp_overrides_json,
                custom_acp_agents_json = excluded.custom_acp_agents_json,
                auto_check_updates = excluded.auto_check_updates,
                auto_install_updates = excluded.auto_install_updates,
                update_gitea_url = excluded.update_gitea_url,
                update_gitea_repo = excluded.update_gitea_repo,
                update_gitea_token = excluded.update_gitea_token,
                update_include_prerelease = excluded.update_include_prerelease,
                push_webhook_url = excluded.push_webhook_url,
                queue_follow_ups_while_busy = excluded.queue_follow_ups_while_busy,
                updated_at = excluded.updated_at
            "#,
            params![
                theme_to_str(&settings.theme),
                settings.default_editor,
                bool_to_int(auto_align),
                settings.permission_mode.as_str(),
                settings.default_engine.as_str(),
                acp_overrides_json,
                custom_acp_agents_json,
                bool_to_int(settings.auto_check_updates),
                bool_to_int(settings.auto_install_updates),
                update_gitea_url,
                update_gitea_repo,
                update_gitea_token,
                bool_to_int(settings.update_include_prerelease),
                push_webhook_url,
                bool_to_int(settings.queue_follow_ups_while_busy),
                now,
            ],
        )?;
        Ok(())
    }

    pub fn update_settings(&self, mut settings: AppSettings) -> Result<AppSettings> {
        settings.data_dir = self.data_dir.display().to_string();
        settings.config_path = files::config_path(&self.data_dir).display().to_string();

        {
            let conn = self.lock_conn()?;
            Self::save_settings_conn(&conn, &settings)?;
        }

        files::write_config_toml(&self.data_dir, &settings)?;
        crate::acp::policy_cache::invalidate_settings(&self.data_dir);
        Ok(settings)
    }

    pub fn add_repo(&self, name: String, path: String) -> Result<RepoWorkspace> {
        let clean_name = name.trim();
        if clean_name.is_empty() {
            bail!("repository name cannot be empty");
        }
        let expanded_path = expand_tilde_path(path.trim());
        if crate::workspace::path_guard::is_unsafe_workspace_scan_root(Path::new(&expanded_path)) {
            bail!(
                "不能将系统根目录、用户主目录 ($HOME) 或 macOS 隐私媒体库目录添加为工作区仓库：{expanded_path}"
            );
        }
        let id = sanitize_slug(clean_name);
        let short = clean_name
            .chars()
            .next()
            .unwrap_or('R')
            .to_uppercase()
            .to_string();
        let default_branch = detect_git_branch(Path::new(&expanded_path))
            .unwrap_or_else(|| "main".to_string());
        let now = chrono::Utc::now().to_rfc3339();

        let conn = self.lock_conn()?;
        let existing: Option<(String, String, i64)> = conn
            .query_row(
                "SELECT accent, created_at, firewall FROM repos WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;

        let (accent, created_at, firewall) = if let Some((acc, ca, fw)) = existing {
            (acc, ca, fw != 0)
        } else {
            let count: i64 = conn.query_row("SELECT COUNT(*) FROM repos", [], |row| row.get(0))?;
            let acc = REPO_ACCENTS[(count as usize) % REPO_ACCENTS.len()].to_string();
            (acc, now, false)
        };

        let next_sort: i64 = conn.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM repos",
            [],
            |row| row.get(0),
        )?;

        conn.execute(
            r#"
            INSERT INTO repos (id, short, name, path, accent, default_branch, firewall, sort_order, created_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            ON CONFLICT(id) DO UPDATE SET
                short = excluded.short,
                name = excluded.name,
                path = excluded.path,
                default_branch = excluded.default_branch
            "#,
            params![
                id,
                short,
                clean_name,
                expanded_path,
                accent,
                default_branch,
                bool_to_int(firewall),
                next_sort,
                created_at,
            ],
        )?;

        Ok(RepoWorkspace {
            id,
            short,
            name: clean_name.to_string(),
            path: expanded_path,
            accent,
            default_branch: Some(default_branch),
            firewall,
            created_at: Some(created_at),
        })
    }

    pub fn remove_repo(&self, repo_id: &str) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM repos WHERE id = ?1", params![repo_id])?;
        Ok(())
    }

    pub fn set_repo_firewall(&self, repo_id: &str, firewall: bool) -> Result<RepoWorkspace> {
        let conn = self.lock_conn()?;
        let affected = conn.execute(
            "UPDATE repos SET firewall = ?1 WHERE id = ?2",
            params![bool_to_int(firewall), repo_id],
        )?;
        if affected == 0 {
            bail!("repository not found: {repo_id}");
        }
        conn.query_row(
            r#"
            SELECT id, short, name, path, accent, default_branch, firewall, created_at
            FROM repos
            WHERE id = ?1
            "#,
            params![repo_id],
            row_to_repo,
        )
        .map_err(Into::into)
    }

    pub fn list_threads(&self) -> Result<Vec<ProjectRun>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            r#"
            SELECT t.id, t.slug, t.repo, t.project_state, t.ambient, t.selected_worker_id, t.active_file_idx,
                   t.pr_number, t.pr_url, t.worktree_path, t.branch_name, t.tests_label, t.tests_log,
                   t.swarm_goal, t.swarm_board_json, t.swarm_snapshots_json, t.artifacts_json,
                   t.workers_json, t.pty_mounted_json, t.pty_logs_json, t.files_json, t.notes_json, t.stream_json,
                   t.acp_session_id, t.acp_engine,
                   t.parent_thread_id, t.thread_source, t.delegated_role, t.delegated_status,
                   t.delegated_engine, t.delegated_model, t.delegated_effort, t.pending_question_json,
                   t.delegated_agent_handle, t.title_source, t.linked_todo_id, bt.seq
            FROM threads t
            LEFT JOIN bot_todos bt ON t.linked_todo_id = bt.id
            WHERE t.id NOT LIKE '%::swarm::%'
              AND t.id NOT LIKE 'side:%'
              AND t.id NOT LIKE 'titlegen::%'
              AND t.id NOT LIKE 'review::%'
            ORDER BY t.sort_order ASC, t.updated_at DESC
            "#,
        )?;
        let rows = stmt.query_map([], row_to_project_run)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list_child_threads(&self, parent_thread_id: &str) -> Result<Vec<ProjectRun>> {
        let conn = self.lock_conn()?;
        Self::list_child_threads_conn(&conn, parent_thread_id)
    }

    pub fn create_thread(&self, req: CreateThreadRequest) -> Result<ProjectRun> {
        let id = req
            .id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("chat-{}", &uuid::Uuid::new_v4().to_string()[..8]));
        let slug = if req.slug.trim().is_empty() {
            "新对话".to_string()
        } else {
            req.slug.trim().to_string()
        };
        let title_source = req
            .title_source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| (slug == "新对话").then(|| "default".to_string()));
        let repo = if req.repo.trim().is_empty() {
            "global".to_string()
        } else {
            req.repo.trim().to_string()
        };

        let thread_source = req
            .thread_source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| Some("user".to_string()));
        let delegated_agent_handle = req
            .delegated_agent_handle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(files::normalize_handle);

        let thread = ProjectRun {
            id,
            slug,
            title_source,
            repo,
            project_state: "chat".into(),
            ambient: "emerald".into(),
            selected_worker_id: String::new(),
            active_file_idx: 0,
            pr_number: None,
            pr_url: None,
            worktree_path: None,
            branch_name: None,
            acp_session_id: None,
            acp_engine: None,
            parent_thread_id: None,
            thread_source,
            delegated_role: None,
            delegated_status: None,
            delegated_engine: None,
            delegated_model: None,
            delegated_effort: None,
            delegated_agent_handle,
            linked_todo_id: None,
            linked_todo_seq: None,
            pending_question: None,
            tests_label: "—".into(),
            tests_log: "尚未开工。".into(),
            swarm_goal: None,
            swarm_board: vec![],
            swarm_snapshots: vec![],
            artifacts: vec![],
            workers: vec![],
            pty_mounted: HashMap::new(),
            pty_logs: HashMap::new(),
            files: vec![],
            notes: vec![],
            stream: vec![],
        };

        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        let min_sort: i64 = conn.query_row(
            "SELECT COALESCE(MIN(sort_order), 1) - 1 FROM threads",
            [],
            |row| row.get(0),
        )?;
        Self::insert_thread_conn(&conn, &thread, min_sort, &now)?;
        Ok(thread)
    }

    pub fn delete_thread(&self, thread_id: &str) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM threads WHERE id = ?1", params![thread_id])?;
        let _ = messages::delete_thread_messages_conn(&conn, thread_id);
        Ok(())
    }

    pub fn resolve_decision(
        &self,
        thread_id: &str,
        decision_id: &str,
        option_id: &str,
    ) -> Result<Option<ProjectRun>> {
        let conn = self.lock_conn()?;
        let Some(mut thread) = Self::get_thread_conn(&conn, thread_id)? else {
            return Ok(None);
        };

        let mut matched = false;
        for item in &mut thread.stream {
            if let StreamItem::ProductDecision { id, resolved, .. } = item {
                if id == decision_id {
                    *resolved = Some(option_id.to_string());
                    matched = true;
                }
            }
        }

        if matched {
            let has_unresolved = thread.stream.iter().any(|item| {
                matches!(
                    item,
                    StreamItem::ProductDecision { resolved: None, .. }
                )
            });
            if !has_unresolved && thread.project_state == "decision" {
                thread.project_state = "ready".into();
                thread.ambient = "emerald".into();
                for w in &mut thread.workers {
                    if w.status == WorkerStatus::Gate {
                        w.status = WorkerStatus::Done;
                    }
                }
            }
            Self::save_thread_conn(&conn, &thread)?;
            let _ = messages::sync_thread_messages_snapshot_conn(&conn, &thread.id, &thread.stream);
        }

        Ok(Some(thread))
    }

    pub fn add_inline_note(&self, thread_id: &str, mut note: InlineNote) -> Result<InlineNote> {
        if note.id.trim().is_empty() {
            note.id = format!("note-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        }
        let conn = self.lock_conn()?;
        let mut thread = Self::ensure_thread_conn(&conn, thread_id)?;
        thread.notes.push(note.clone());
        let notes_json = serde_json::to_string(&thread.notes)?;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE threads SET notes_json = ?1, updated_at = ?2 WHERE id = ?3",
            params![notes_json, now, thread_id],
        )?;
        Ok(note)
    }

    pub fn mark_notes_dispatched(&self, thread_id: &str) -> Result<usize> {
        let conn = self.lock_conn()?;
        let Some(mut thread) = Self::get_thread_conn(&conn, thread_id)? else {
            return Ok(0);
        };
        let mut count = 0usize;
        for note in &mut thread.notes {
            if !note.dispatched {
                note.dispatched = true;
                count += 1;
            }
        }
        if count > 0 {
            let notes_json = serde_json::to_string(&thread.notes)?;
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "UPDATE threads SET notes_json = ?1, updated_at = ?2 WHERE id = ?3",
                params![notes_json, now, thread_id],
            )?;
        }
        Ok(count)
    }

    pub fn create_global_agent(&self, req: CreateGlobalAgentRequest) -> Result<GlobalAgent> {
        let handle = files::normalize_handle(&req.handle);
        let name = req.name.trim().to_string();
        if name.is_empty() {
            bail!("agent name cannot be empty");
        }
        let base_id = format!("agent-{}", files::safe_handle_filename(&handle));
        let now = chrono::Utc::now().to_rfc3339();
        let skills_json = serde_json::to_string(&req.skills)?;
        let auto_trigger = req.auto_trigger.filter(|s| !s.trim().is_empty());

        // Respect explicit memory_scope (defaults to Project); keep global_memory_enabled in sync.
        let memory_scope = req.memory_scope;
        let memory_projects = req.memory_projects;
        let global_memory_enabled = memory_scope == MemoryScope::Global;
        let memory_projects_json = serde_json::to_string(&memory_projects)?;

        let id = {
            let conn = self.lock_conn()?;
            let dup: Option<String> = conn
                .query_row(
                    "SELECT id FROM global_agents WHERE LOWER(handle) = LOWER(?1)",
                    params![handle],
                    |row| row.get(0),
                )
                .optional()?;
            if dup.is_some() {
                bail!("global agent with handle {handle} already exists");
            }

            let id_exists: Option<String> = conn
                .query_row(
                    "SELECT id FROM global_agents WHERE id = ?1",
                    params![base_id],
                    |row| row.get(0),
                )
                .optional()?;
            let final_id = if id_exists.is_some() {
                format!("{base_id}-{}", &uuid::Uuid::new_v4().to_string()[..6])
            } else {
                base_id
            };

            let next_sort: i64 = conn.query_row(
                "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM global_agents",
                [],
                |row| row.get(0),
            )?;

            conn.execute(
                r#"
                INSERT INTO global_agents
                    (id, handle, name, engine, role, instructions, auto_trigger, skills_json,
                     global_memory_enabled, memory_scope, memory_projects_json,
                     sort_order, created_at, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                "#,
                params![
                    final_id,
                    handle,
                    name,
                    req.engine.as_str(),
                    req.role,
                    req.instructions,
                    auto_trigger,
                    skills_json,
                    bool_to_int(global_memory_enabled),
                    memory_scope.as_str(),
                    memory_projects_json,
                    next_sort,
                    now,
                    now,
                ],
            )?;
            final_id
        };

        let agent = GlobalAgent {
            id,
            handle,
            name,
            engine: req.engine,
            role: req.role,
            instructions: req.instructions,
            auto_trigger,
            skills: req.skills,
            global_memory_enabled,
            memory_scope,
            memory_projects,
            memory_items: vec![],
        };

        files::write_agent_toml(&self.data_dir, &agent)?;
        Ok(agent)
    }

    pub fn update_global_agent(&self, req: UpdateGlobalAgentRequest) -> Result<GlobalAgent> {
        let now = chrono::Utc::now().to_rfc3339();
        let updated = {
            let conn = self.lock_conn()?;
            let mut existing = Self::get_agent_by_id_conn(&conn, &req.id)?
                .ok_or_else(|| anyhow!("global agent not found: {}", req.id))?;

            if let Some(name) = req.name {
                existing.name = name;
            }
            if let Some(engine) = req.engine {
                existing.engine = engine;
            }
            if let Some(role) = req.role {
                existing.role = role;
            }
            if let Some(instructions) = req.instructions {
                existing.instructions = instructions;
            }
            if req.clear_auto_trigger.unwrap_or(false) {
                existing.auto_trigger = None;
            } else if let Some(trigger) = req.auto_trigger {
                existing.auto_trigger = if trigger.trim().is_empty() {
                    None
                } else {
                    Some(trigger)
                };
            }
            if let Some(skills) = req.skills {
                existing.skills = skills;
            }
            if let Some(scope) = req.memory_scope {
                existing.memory_scope = scope;
                existing.global_memory_enabled = existing.memory_scope == MemoryScope::Global;
            } else if let Some(gme) = req.global_memory_enabled {
                existing.global_memory_enabled = gme;
                existing.memory_scope = if gme {
                    MemoryScope::Global
                } else {
                    MemoryScope::Project
                };
            }
            if let Some(mp) = req.memory_projects {
                existing.memory_projects = mp;
            }

            let skills_json = serde_json::to_string(&existing.skills)?;
            let memory_projects_json = serde_json::to_string(&existing.memory_projects)?;
            conn.execute(
                r#"
                UPDATE global_agents
                SET name = ?1,
                    engine = ?2,
                    role = ?3,
                    instructions = ?4,
                    auto_trigger = ?5,
                    skills_json = ?6,
                    global_memory_enabled = ?7,
                    memory_scope = ?8,
                    memory_projects_json = ?9,
                    updated_at = ?10
                WHERE id = ?11
                "#,
                params![
                    existing.name,
                    existing.engine.as_str(),
                    existing.role,
                    existing.instructions,
                    existing.auto_trigger,
                    skills_json,
                    bool_to_int(existing.global_memory_enabled),
                    existing.memory_scope.as_str(),
                    memory_projects_json,
                    now,
                    existing.id,
                ],
            )?;

            existing.memory_items = Self::load_memories_for_agent_conn(&conn, &existing.id)?;
            existing
        };

        files::write_agent_toml(&self.data_dir, &updated)?;
        Ok(updated)
    }

    pub fn delete_global_agent(&self, agent_id: &str) -> Result<()> {
        let handle = {
            let conn = self.lock_conn()?;
            let handle: Option<String> = conn
                .query_row(
                    "SELECT handle FROM global_agents WHERE id = ?1",
                    params![agent_id],
                    |row| row.get(0),
                )
                .optional()?;
            conn.execute("DELETE FROM global_agents WHERE id = ?1", params![agent_id])?;
            handle
        };

        if let Some(h) = handle {
            let _ = files::remove_agent_toml(&self.data_dir, &h);
        }
        Ok(())
    }

    pub fn delete_memory(&self, memory_id: &str) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM memories WHERE id = ?1", params![memory_id])?;
        Ok(())
    }

    pub fn toggle_memory(&self, memory_id: &str, enabled: bool) -> Result<AgentMemoryItem> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        let affected = conn.execute(
            "UPDATE memories SET enabled = ?1, updated_at = ?2 WHERE id = ?3",
            params![bool_to_int(enabled), now, memory_id],
        )?;
        if affected == 0 {
            bail!("memory not found: {memory_id}");
        }
        Self::get_memory_conn(&conn, memory_id)?
            .ok_or_else(|| anyhow!("memory not found after update: {memory_id}"))
    }

    pub fn list_extensions(&self) -> Result<Vec<KeelExtension>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            r#"
            SELECT id, name, category, author, desc, installed, connected, panel_enabled, vendor_logo
            FROM extensions
            ORDER BY sort_order ASC, id ASC
            "#,
        )?;
        let rows = stmt.query_map([], row_to_extension)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn toggle_extension_install(
        &self,
        ext_id: &str,
        installed: bool,
    ) -> Result<KeelExtension> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        let affected = tx.execute(
            "UPDATE extensions SET installed = ?1 WHERE id = ?2",
            params![bool_to_int(installed), ext_id],
        )?;
        if affected == 0 {
            bail!("extension not found: {ext_id}");
        }
        let now = chrono::Utc::now().to_rfc3339();
        let state_updated = if installed {
            tx.execute(
                "UPDATE extension_states SET installed = 1, enabled_at = ?1, updated_at = ?1 WHERE ext_id = ?2",
                params![now, ext_id],
            )?
        } else {
            tx.execute(
                "UPDATE extension_states SET installed = 0, disabled_at = ?1, updated_at = ?1 WHERE ext_id = ?2",
                params![now, ext_id],
            )?
        };
        if state_updated == 0 {
            tx.execute(
                r#"
                INSERT INTO extension_states (
                    ext_id, source_kind, manifest_format, manifest_version, version,
                    installed, source_path, bundle_sha256, installed_at,
                    enabled_at, disabled_at, last_reloaded_at, last_error, updated_at
                ) VALUES (?1, 'builtin', 'builtin', 1, '0.0.0', ?2, NULL, NULL, ?3, ?4, ?5, NULL, NULL, ?3)
                "#,
                params![
                    ext_id,
                    bool_to_int(installed),
                    now,
                    installed.then_some(now.as_str()),
                    (!installed).then_some(now.as_str()),
                ],
            )?;
        }
        let out = Self::get_extension_conn(&tx, ext_id)?
            .ok_or_else(|| anyhow!("extension missing after update: {ext_id}"))?;
        tx.commit()?;
        Ok(out)
    }

    pub fn list_extension_states(&self) -> Result<Vec<ExtensionStateRow>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            r#"
            SELECT ext_id, source_kind, manifest_format, manifest_version, version,
                   installed, source_path, bundle_sha256, installed_at, enabled_at,
                   disabled_at, last_reloaded_at, last_error, updated_at
            FROM extension_states
            ORDER BY ext_id ASC
            "#,
        )?;
        let rows = stmt.query_map([], row_to_extension_state)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_extension_state(&self, ext_id: &str) -> Result<Option<ExtensionStateRow>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            r#"
            SELECT ext_id, source_kind, manifest_format, manifest_version, version,
                   installed, source_path, bundle_sha256, installed_at, enabled_at,
                   disabled_at, last_reloaded_at, last_error, updated_at
            FROM extension_states
            WHERE ext_id = ?1
            "#,
            params![ext_id],
            row_to_extension_state,
        )
        .optional()
        .map_err(Into::into)
    }

    /// Upsert a discovered extension without clobbering user's existing `installed` flag in SQLite.
    pub fn upsert_discovered_extension(
        &self,
        state: &ExtensionStateRow,
        ext: &KeelExtension,
    ) -> Result<ExtensionStateRow> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        let now = chrono::Utc::now().to_rfc3339();
        let existing = tx
            .query_row(
                r#"
                SELECT ext_id, source_kind, manifest_format, manifest_version, version,
                       installed, source_path, bundle_sha256, installed_at, enabled_at,
                       disabled_at, last_reloaded_at, last_error, updated_at
                FROM extension_states
                WHERE ext_id = ?1
                "#,
                params![state.ext_id],
                row_to_extension_state,
            )
            .optional()?;

        let effective_installed = if let Some(ref ex) = existing {
            tx.execute(
                r#"
                UPDATE extension_states
                SET source_kind = ?2,
                    manifest_format = ?3,
                    manifest_version = ?4,
                    version = ?5,
                    source_path = ?6,
                    bundle_sha256 = COALESCE(?7, bundle_sha256),
                    last_error = ?8,
                    updated_at = ?9
                WHERE ext_id = ?1
                "#,
                params![
                    state.ext_id,
                    state.source_kind,
                    state.manifest_format,
                    state.manifest_version,
                    state.version,
                    state.source_path,
                    state.bundle_sha256,
                    state.last_error,
                    now,
                ],
            )?;
            ex.installed
        } else {
            let installed_at = if state.installed_at.is_empty() {
                now.clone()
            } else {
                state.installed_at.clone()
            };
            let enabled_at = if state.installed {
                state.enabled_at.clone().or_else(|| Some(now.clone()))
            } else {
                None
            };
            tx.execute(
                r#"
                INSERT INTO extension_states (
                    ext_id, source_kind, manifest_format, manifest_version, version,
                    installed, source_path, bundle_sha256, installed_at, enabled_at,
                    disabled_at, last_reloaded_at, last_error, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                "#,
                params![
                    state.ext_id,
                    state.source_kind,
                    state.manifest_format,
                    state.manifest_version,
                    state.version,
                    bool_to_int(state.installed),
                    state.source_path,
                    state.bundle_sha256,
                    installed_at,
                    enabled_at,
                    state.disabled_at,
                    state.last_reloaded_at,
                    state.last_error,
                    now,
                ],
            )?;
            state.installed
        };

        tx.execute(
            r#"
            INSERT INTO extensions (
                id, name, category, author, desc, installed, connected, panel_enabled, vendor_logo, sort_order
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                (SELECT COALESCE(MAX(sort_order), -1) + 1 FROM extensions)
            )
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                category = excluded.category,
                author = excluded.author,
                desc = excluded.desc,
                installed = ?6,
                panel_enabled = excluded.panel_enabled,
                vendor_logo = excluded.vendor_logo
            "#,
            params![
                ext.id,
                ext.name,
                ext.category,
                ext.author,
                ext.desc,
                bool_to_int(effective_installed),
                ext.connected.map(bool_to_int),
                ext.panel_enabled.map(bool_to_int),
                ext.vendor_logo,
            ],
        )?;

        let saved = tx.query_row(
            r#"
            SELECT ext_id, source_kind, manifest_format, manifest_version, version,
                   installed, source_path, bundle_sha256, installed_at, enabled_at,
                   disabled_at, last_reloaded_at, last_error, updated_at
            FROM extension_states
            WHERE ext_id = ?1
            "#,
            params![state.ext_id],
            row_to_extension_state,
        )?;
        tx.commit()?;
        Ok(saved)
    }

    /// Explicitly persist an `extension_states` row (and optionally sync `extensions` table).
    pub fn save_extension_state(
        &self,
        state: &ExtensionStateRow,
        ext: Option<&KeelExtension>,
    ) -> Result<()> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        let now = if state.updated_at.is_empty() {
            chrono::Utc::now().to_rfc3339()
        } else {
            state.updated_at.clone()
        };
        let installed_at = if state.installed_at.is_empty() {
            now.clone()
        } else {
            state.installed_at.clone()
        };
        tx.execute(
            r#"
            INSERT INTO extension_states (
                ext_id, source_kind, manifest_format, manifest_version, version,
                installed, source_path, bundle_sha256, installed_at, enabled_at,
                disabled_at, last_reloaded_at, last_error, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
            ON CONFLICT(ext_id) DO UPDATE SET
                source_kind = excluded.source_kind,
                manifest_format = excluded.manifest_format,
                manifest_version = excluded.manifest_version,
                version = excluded.version,
                installed = excluded.installed,
                source_path = excluded.source_path,
                bundle_sha256 = excluded.bundle_sha256,
                enabled_at = excluded.enabled_at,
                disabled_at = excluded.disabled_at,
                last_reloaded_at = excluded.last_reloaded_at,
                last_error = excluded.last_error,
                updated_at = excluded.updated_at
            "#,
            params![
                state.ext_id,
                state.source_kind,
                state.manifest_format,
                state.manifest_version,
                state.version,
                bool_to_int(state.installed),
                state.source_path,
                state.bundle_sha256,
                installed_at,
                state.enabled_at,
                state.disabled_at,
                state.last_reloaded_at,
                state.last_error,
                now,
            ],
        )?;

        if let Some(ext) = ext {
            tx.execute(
                r#"
                INSERT INTO extensions (
                    id, name, category, author, desc, installed, connected, panel_enabled, vendor_logo, sort_order
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                    (SELECT COALESCE(MAX(sort_order), -1) + 1 FROM extensions)
                )
                ON CONFLICT(id) DO UPDATE SET
                    name = excluded.name,
                    category = excluded.category,
                    author = excluded.author,
                    desc = excluded.desc,
                    installed = excluded.installed,
                    panel_enabled = excluded.panel_enabled,
                    vendor_logo = excluded.vendor_logo
                "#,
                params![
                    ext.id,
                    ext.name,
                    ext.category,
                    ext.author,
                    ext.desc,
                    bool_to_int(state.installed),
                    ext.connected.map(bool_to_int),
                    ext.panel_enabled.map(bool_to_int),
                    ext.vendor_logo,
                ],
            )?;
        } else {
            tx.execute(
                "UPDATE extensions SET installed = ?1 WHERE id = ?2",
                params![bool_to_int(state.installed), state.ext_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_extension_state(&self, ext_id: &str) -> Result<()> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM extension_states WHERE ext_id = ?1", params![ext_id])?;
        tx.execute("DELETE FROM extensions WHERE id = ?1", params![ext_id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_extension_grants(&self) -> Result<Vec<ExtensionGrantRow>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            r#"
            SELECT ext_id, capability_fingerprint, granted_capabilities_json,
                   approved_origins_json, granted_at, updated_at
            FROM extension_grants
            ORDER BY ext_id ASC
            "#,
        )?;
        let rows = stmt.query_map([], row_to_extension_grant)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_extension_grant(&self, ext_id: &str) -> Result<Option<ExtensionGrantRow>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            r#"
            SELECT ext_id, capability_fingerprint, granted_capabilities_json,
                   approved_origins_json, granted_at, updated_at
            FROM extension_grants
            WHERE ext_id = ?1
            "#,
            params![ext_id],
            row_to_extension_grant,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn upsert_extension_grant(&self, row: &ExtensionGrantRow) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            r#"
            INSERT INTO extension_grants (
                ext_id, capability_fingerprint, granted_capabilities_json,
                approved_origins_json, granted_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(ext_id) DO UPDATE SET
                capability_fingerprint = excluded.capability_fingerprint,
                granted_capabilities_json = excluded.granted_capabilities_json,
                approved_origins_json = excluded.approved_origins_json,
                updated_at = excluded.updated_at
            "#,
            params![
                row.ext_id,
                row.capability_fingerprint,
                row.granted_capabilities_json,
                row.approved_origins_json,
                row.granted_at,
                row.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn delete_extension_grant(&self, ext_id: &str) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM extension_grants WHERE ext_id = ?1", params![ext_id])?;
        Ok(())
    }

    pub fn set_shared_bot_thread_id(&self, bot_id: &str, thread_id: &str) -> Result<()> {
        let conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE shared_bots SET thread_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![thread_id, now, bot_id],
        )?;
        Ok(())
    }

    pub fn is_mesh_node_revoked(&self, node_id: &str) -> Result<bool> {
        let clean = node_id.trim();
        if clean.is_empty() || clean.eq_ignore_ascii_case("local") {
            return Ok(false);
        }
        let conn = self.lock_conn()?;
        let revoked: Option<i64> = conn
            .query_row(
                "SELECT is_revoked FROM mesh_node_certs WHERE node_id = ?1",
                params![clean],
                |r| r.get(0),
            )
            .optional()?;
        Ok(revoked == Some(1))
    }

    pub fn is_thread_firewall_tainted(&self, thread_id: &str) -> Result<bool> {
        let clean = thread_id.trim();
        if clean.is_empty() {
            return Ok(false);
        }
        let conn = self.lock_conn()?;
        let tainted: Option<i64> = conn
            .query_row(
                r#"
                SELECT CASE
                    WHEN COALESCE(t.firewall_tainted, 0) != 0
                      OR COALESCE(t.active_turn_firewall_tainted, 0) != 0
                      OR COALESCE(bt.firewall_tainted, 0) != 0
                    THEN 1 ELSE 0
                END
                FROM threads t
                LEFT JOIN bot_todos bt ON t.linked_todo_id = bt.id
                WHERE t.id = ?1
                "#,
                params![clean],
                |r| r.get(0),
            )
            .optional()?;
        Ok(tainted == Some(1))
    }

    pub fn set_thread_firewall_tainted(&self, thread_id: &str, tainted: bool) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE threads SET firewall_tainted = ?1 WHERE id = ?2",
            params![bool_to_int(tainted), thread_id],
        )?;
        Ok(())
    }

    pub fn set_thread_active_turn_firewall_tainted(
        &self,
        thread_id: &str,
        tainted: bool,
    ) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE threads SET active_turn_firewall_tainted = ?1 WHERE id = ?2",
            params![bool_to_int(tainted), thread_id],
        )?;
        Ok(())
    }

    pub fn mark_bot_todo_firewall_tainted(&self, todo_id: &str) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE bot_todos SET firewall_tainted = 1 WHERE id = ?1 AND firewall_tainted = 0",
            params![todo_id],
        )?;
        Ok(())
    }

    pub fn toggle_extension_connect(
        &self,
        ext_id: &str,
        connected: bool,
    ) -> Result<KeelExtension> {
        let conn = self.lock_conn()?;
        let affected = conn.execute(
            "UPDATE extensions SET connected = ?1 WHERE id = ?2",
            params![bool_to_int(connected), ext_id],
        )?;
        if affected == 0 {
            bail!("extension not found: {ext_id}");
        }
        Self::get_extension_conn(&conn, ext_id)?
            .ok_or_else(|| anyhow!("extension missing after update: {ext_id}"))
    }

    /* ── Internal SQLite Helpers ── */

    fn insert_thread_tx(
        tx: &rusqlite::Transaction<'_>,
        thread: &ProjectRun,
        sort_order: i64,
        now: &str,
    ) -> Result<()> {
        let pending_question_json = thread
            .pending_question
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        tx.execute(
            r#"
            INSERT OR REPLACE INTO threads (
                id, slug, repo, project_state, ambient, selected_worker_id, active_file_idx,
                pr_number, pr_url, worktree_path, branch_name, tests_label, tests_log,
                swarm_goal, swarm_board_json, swarm_snapshots_json, artifacts_json,
                workers_json, pty_mounted_json, pty_logs_json, files_json, notes_json,
                stream_json, acp_session_id, acp_engine,
                parent_thread_id, thread_source, delegated_role, delegated_status,
                delegated_engine, delegated_model, delegated_effort, pending_question_json,
                delegated_agent_handle, title_source, linked_todo_id, sort_order, created_at, updated_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, ?11, ?12, ?13,
                ?14, ?15, ?16, ?17,
                ?18, ?19, ?20, ?21, ?22,
                ?23, ?24, ?25,
                ?26, ?27, ?28, ?29,
                ?30, ?31, ?32, ?33,
                ?34, ?35, ?36, ?37, ?38, ?39
            )
            "#,
            params![
                thread.id,
                thread.slug,
                thread.repo,
                thread.project_state,
                thread.ambient,
                thread.selected_worker_id,
                thread.active_file_idx as i64,
                thread.pr_number,
                thread.pr_url,
                thread.worktree_path,
                thread.branch_name,
                thread.tests_label,
                thread.tests_log,
                thread.swarm_goal,
                serde_json::to_string(&thread.swarm_board)?,
                serde_json::to_string(&thread.swarm_snapshots)?,
                serde_json::to_string(&thread.artifacts)?,
                serde_json::to_string(&thread.workers)?,
                serde_json::to_string(&thread.pty_mounted)?,
                serde_json::to_string(&thread.pty_logs)?,
                serde_json::to_string(&thread.files)?,
                serde_json::to_string(&thread.notes)?,
                serde_json::to_string(&thread.stream)?,
                thread.acp_session_id,
                thread.acp_engine.map(|e| e.as_str().to_string()),
                thread.parent_thread_id,
                thread.thread_source,
                thread.delegated_role,
                thread.delegated_status,
                thread.delegated_engine.map(|e| e.as_str().to_string()),
                thread.delegated_model,
                thread.delegated_effort,
                pending_question_json,
                thread.delegated_agent_handle,
                thread.title_source,
                thread.linked_todo_id,
                sort_order,
                now,
                now,
            ],
        )?;
        Ok(())
    }

    fn insert_thread_conn(
        conn: &Connection,
        thread: &ProjectRun,
        sort_order: i64,
        now: &str,
    ) -> Result<()> {
        let pending_question_json = thread
            .pending_question
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        conn.execute(
            r#"
            INSERT INTO threads (
                id, slug, repo, project_state, ambient, selected_worker_id, active_file_idx,
                pr_number, pr_url, worktree_path, branch_name, tests_label, tests_log,
                swarm_goal, swarm_board_json, swarm_snapshots_json, artifacts_json,
                workers_json, pty_mounted_json, pty_logs_json, files_json, notes_json,
                stream_json, acp_session_id, acp_engine,
                parent_thread_id, thread_source, delegated_role, delegated_status,
                delegated_engine, delegated_model, delegated_effort, pending_question_json,
                delegated_agent_handle, title_source, linked_todo_id, sort_order, created_at, updated_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, ?11, ?12, ?13,
                ?14, ?15, ?16, ?17,
                ?18, ?19, ?20, ?21, ?22,
                ?23, ?24, ?25,
                ?26, ?27, ?28, ?29,
                ?30, ?31, ?32, ?33,
                ?34, ?35, ?36, ?37, ?38, ?39
            )
            ON CONFLICT(id) DO UPDATE SET
                slug = CASE
                    WHEN excluded.title_source = 'user' THEN excluded.slug
                    WHEN threads.title_source IN ('user', 'ai_summary')
                         AND COALESCE(excluded.title_source, 'auto_seed') NOT IN ('user', 'ai_summary')
                    THEN threads.slug
                    ELSE excluded.slug
                END,
                title_source = CASE
                    WHEN excluded.title_source = 'user' THEN 'user'
                    WHEN threads.title_source IN ('user', 'ai_summary')
                         AND COALESCE(excluded.title_source, 'auto_seed') NOT IN ('user', 'ai_summary')
                    THEN threads.title_source
                    ELSE COALESCE(excluded.title_source, threads.title_source)
                END,
                repo = excluded.repo,
                project_state = excluded.project_state,
                ambient = excluded.ambient,
                selected_worker_id = excluded.selected_worker_id,
                active_file_idx = excluded.active_file_idx,
                pr_number = excluded.pr_number,
                pr_url = excluded.pr_url,
                worktree_path = excluded.worktree_path,
                branch_name = excluded.branch_name,
                tests_label = excluded.tests_label,
                tests_log = excluded.tests_log,
                swarm_goal = excluded.swarm_goal,
                swarm_board_json = excluded.swarm_board_json,
                swarm_snapshots_json = excluded.swarm_snapshots_json,
                artifacts_json = excluded.artifacts_json,
                workers_json = excluded.workers_json,
                pty_mounted_json = excluded.pty_mounted_json,
                pty_logs_json = excluded.pty_logs_json,
                files_json = excluded.files_json,
                notes_json = excluded.notes_json,
                stream_json = excluded.stream_json,
                acp_session_id = COALESCE(excluded.acp_session_id, threads.acp_session_id),
                acp_engine = COALESCE(excluded.acp_engine, threads.acp_engine),
                parent_thread_id = excluded.parent_thread_id,
                thread_source = excluded.thread_source,
                delegated_role = excluded.delegated_role,
                delegated_status = excluded.delegated_status,
                delegated_engine = excluded.delegated_engine,
                delegated_model = excluded.delegated_model,
                delegated_effort = excluded.delegated_effort,
                pending_question_json = excluded.pending_question_json,
                delegated_agent_handle = excluded.delegated_agent_handle,
                linked_todo_id = COALESCE(excluded.linked_todo_id, threads.linked_todo_id),
                updated_at = excluded.updated_at
            "#,
            params![
                thread.id,
                thread.slug,
                thread.repo,
                thread.project_state,
                thread.ambient,
                thread.selected_worker_id,
                thread.active_file_idx as i64,
                thread.pr_number,
                thread.pr_url,
                thread.worktree_path,
                thread.branch_name,
                thread.tests_label,
                thread.tests_log,
                thread.swarm_goal,
                serde_json::to_string(&thread.swarm_board)?,
                serde_json::to_string(&thread.swarm_snapshots)?,
                serde_json::to_string(&thread.artifacts)?,
                serde_json::to_string(&thread.workers)?,
                serde_json::to_string(&thread.pty_mounted)?,
                serde_json::to_string(&thread.pty_logs)?,
                serde_json::to_string(&thread.files)?,
                serde_json::to_string(&thread.notes)?,
                serde_json::to_string(&thread.stream)?,
                thread.acp_session_id,
                thread.acp_engine.map(|e| e.as_str().to_string()),
                thread.parent_thread_id,
                thread.thread_source,
                thread.delegated_role,
                thread.delegated_status,
                thread.delegated_engine.map(|e| e.as_str().to_string()),
                thread.delegated_model,
                thread.delegated_effort,
                pending_question_json,
                thread.delegated_agent_handle,
                thread.title_source,
                thread.linked_todo_id,
                sort_order,
                now,
                now,
            ],
        )?;
        Ok(())
    }

    fn save_thread_conn(conn: &Connection, thread: &ProjectRun) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        let existing_sort: Option<i64> = conn
            .query_row(
                "SELECT sort_order FROM threads WHERE id = ?1",
                params![thread.id],
                |row| row.get(0),
            )
            .optional()?;
        let sort_order = match existing_sort {
            Some(s) => s,
            None => conn.query_row(
                "SELECT COALESCE(MIN(sort_order), 1) - 1 FROM threads",
                [],
                |row| row.get(0),
            )?,
        };
        Self::insert_thread_conn(conn, thread, sort_order, &now)
    }

    fn get_thread_conn(conn: &Connection, thread_id: &str) -> Result<Option<ProjectRun>> {
        conn.query_row(
            r#"
            SELECT t.id, t.slug, t.repo, t.project_state, t.ambient, t.selected_worker_id, t.active_file_idx,
                   t.pr_number, t.pr_url, t.worktree_path, t.branch_name, t.tests_label, t.tests_log,
                   t.swarm_goal, t.swarm_board_json, t.swarm_snapshots_json, t.artifacts_json,
                   t.workers_json, t.pty_mounted_json, t.pty_logs_json, t.files_json, t.notes_json, t.stream_json,
                   t.acp_session_id, t.acp_engine,
                   t.parent_thread_id, t.thread_source, t.delegated_role, t.delegated_status,
                   t.delegated_engine, t.delegated_model, t.delegated_effort, t.pending_question_json,
                   t.delegated_agent_handle, t.title_source, t.linked_todo_id, bt.seq
            FROM threads t
            LEFT JOIN bot_todos bt ON t.linked_todo_id = bt.id
            WHERE t.id = ?1
            "#,
            params![thread_id],
            row_to_project_run,
        )
        .optional()
        .map_err(Into::into)
    }

    fn list_child_threads_conn(conn: &Connection, parent_thread_id: &str) -> Result<Vec<ProjectRun>> {
        let mut stmt = conn.prepare(
            r#"
            SELECT t.id, t.slug, t.repo, t.project_state, t.ambient, t.selected_worker_id, t.active_file_idx,
                   t.pr_number, t.pr_url, t.worktree_path, t.branch_name, t.tests_label, t.tests_log,
                   t.swarm_goal, t.swarm_board_json, t.swarm_snapshots_json, t.artifacts_json,
                   t.workers_json, t.pty_mounted_json, t.pty_logs_json, t.files_json, t.notes_json, t.stream_json,
                   t.acp_session_id, t.acp_engine,
                   t.parent_thread_id, t.thread_source, t.delegated_role, t.delegated_status,
                   t.delegated_engine, t.delegated_model, t.delegated_effort, t.pending_question_json,
                   t.delegated_agent_handle, t.title_source, t.linked_todo_id, bt.seq
            FROM threads t
            LEFT JOIN bot_todos bt ON t.linked_todo_id = bt.id
            WHERE t.parent_thread_id = ?1
            ORDER BY t.created_at ASC, t.id ASC
            "#,
        )?;
        let rows = stmt.query_map(params![parent_thread_id], row_to_project_run)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    fn ensure_thread_conn(conn: &Connection, thread_id: &str) -> Result<ProjectRun> {
        if let Some(existing) = Self::get_thread_conn(conn, thread_id)? {
            return Ok(existing);
        }
        let thread = ProjectRun {
            id: thread_id.to_string(),
            slug: thread_id.to_string(),
            title_source: None,
            repo: "global".into(),
            project_state: "chat".into(),
            ambient: "emerald".into(),
            selected_worker_id: String::new(),
            active_file_idx: 0,
            pr_number: None,
            pr_url: None,
            worktree_path: None,
            branch_name: None,
            acp_session_id: None,
            acp_engine: None,
            parent_thread_id: None,
            thread_source: Some("user".into()),
            delegated_role: None,
            delegated_status: None,
            delegated_engine: None,
            delegated_model: None,
            delegated_effort: None,
            delegated_agent_handle: None,
            linked_todo_id: None,
            linked_todo_seq: None,
            pending_question: None,
            tests_label: "—".into(),
            tests_log: String::new(),
            swarm_goal: None,
            swarm_board: vec![],
            swarm_snapshots: vec![],
            artifacts: vec![],
            workers: vec![],
            pty_mounted: HashMap::new(),
            pty_logs: HashMap::new(),
            files: vec![],
            notes: vec![],
            stream: vec![],
        };
        Self::save_thread_conn(conn, &thread)?;
        Ok(thread)
    }

    fn get_agent_by_id_conn(conn: &Connection, agent_id: &str) -> Result<Option<GlobalAgent>> {
        conn.query_row(
            r#"
            SELECT id, handle, name, engine, role, instructions, auto_trigger,
                   skills_json, global_memory_enabled, memory_scope, memory_projects_json
            FROM global_agents
            WHERE id = ?1
            "#,
            params![agent_id],
            row_to_global_agent,
        )
        .optional()
        .map_err(Into::into)
    }

    fn load_memories_for_agent_conn(
        conn: &Connection,
        agent_id: &str,
    ) -> Result<Vec<AgentMemoryItem>> {
        let mut stmt = conn.prepare(
            r#"
            SELECT id, agent_id, tier, scope, text, tags_json, source_repo, target_repo,
                   enabled, created_at, updated_at
            FROM memories
            WHERE agent_id = ?1
            ORDER BY CASE tier WHEN 'L1' THEN 0 WHEN 'L2' THEN 1 ELSE 2 END ASC,
                     updated_at DESC, id ASC
            "#,
        )?;
        let rows = stmt.query_map(params![agent_id], row_to_memory)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    fn get_memory_conn(conn: &Connection, memory_id: &str) -> Result<Option<AgentMemoryItem>> {
        conn.query_row(
            r#"
            SELECT id, agent_id, tier, scope, text, tags_json, source_repo, target_repo,
                   enabled, created_at, updated_at
            FROM memories
            WHERE id = ?1
            "#,
            params![memory_id],
            row_to_memory,
        )
        .optional()
        .map_err(Into::into)
    }

    fn get_extension_conn(conn: &Connection, ext_id: &str) -> Result<Option<KeelExtension>> {
        conn.query_row(
            r#"
            SELECT id, name, category, author, desc, installed, connected, panel_enabled, vendor_logo
            FROM extensions
            WHERE id = ?1
            "#,
            params![ext_id],
            row_to_extension,
        )
        .optional()
        .map_err(Into::into)
    }

    fn resolve_agent_id_conn(conn: &Connection, raw: &str) -> Result<Option<String>> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if trimmed.starts_with('@') {
            let found: Option<String> = conn
                .query_row(
                    "SELECT id FROM global_agents WHERE LOWER(handle) = LOWER(?1)",
                    params![trimmed],
                    |row| row.get(0),
                )
                .optional()?;
            return Ok(found.or_else(|| Some(trimmed.to_string())));
        }
        Ok(Some(trimmed.to_string()))
    }

    fn execute_memory_query(
        conn: &Connection,
        req: &MemoryQueryRequest,
        raw_query: Option<&str>,
        relaxed_or: bool,
    ) -> Result<Vec<AgentMemoryItem>> {
        let fts_expr = raw_query.and_then(|q| build_safe_fts_query(q, relaxed_or));
        let like_terms: Vec<String> = match raw_query {
            Some(q) if relaxed_or => extract_search_tokens(q)
                .into_iter()
                // In relaxed OR fallback, FTS5 already handles ASCII word-boundary tokens;
                // restrict LIKE fallback to non-ASCII (CJK) segments of length >= 2 so short
                // ASCII noise tokens like "OR" never substring-match inside words like "core".
                .filter(|t| !t.is_ascii() && t.chars().count() >= 2)
                .map(|t| format!("%{}%", escape_like_term(&t)))
                .collect(),
            Some(q) => q
                .split_whitespace()
                .filter(|t| !t.is_empty())
                .map(|t| format!("%{}%", escape_like_term(t)))
                .collect(),
            None => vec![],
        };

        let mut sql = String::from(
            "SELECT m.id, m.agent_id, m.tier, m.scope, m.text, m.tags_json, \
             m.source_repo, m.target_repo, m.enabled, m.created_at, m.updated_at \
             FROM memories m",
        );

        let mut bind_params: Vec<SqlValue> = Vec::new();

        if let Some(ref fts) = fts_expr {
            sql.push_str(
                " LEFT JOIN (SELECT rowid AS fts_rowid, bm25(memories_fts) AS rank \
                 FROM memories_fts WHERE memories_fts MATCH ?) fts ON fts.fts_rowid = m.rowid",
            );
            bind_params.push(SqlValue::Text(fts.clone()));
        }

        let mut conditions: Vec<String> = vec!["m.enabled = 1".to_string()];

        if let Some(ref raw_agent_id) = req.agent_id {
            if let Some(resolved_id) = Self::resolve_agent_id_conn(conn, raw_agent_id)? {
                conditions.push("m.agent_id = ?".to_string());
                bind_params.push(SqlValue::Text(resolved_id));
            }
        }

        if let Some(ref tier) = req.tier {
            conditions.push("m.tier = ?".to_string());
            bind_params.push(SqlValue::Text(tier.as_str().to_string()));
        }

        let include_cross = req.include_cross_project.unwrap_or(true);
        let normalized_repo = req
            .repo
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty() && !r.eq_ignore_ascii_case("global") && *r != "*");

        // Load firewalled repo IDs for defense-in-depth scope token filtering.
        let mut fw_stmt = conn.prepare("SELECT LOWER(id) FROM repos WHERE firewall = 1")?;
        let firewalled_repos: std::collections::HashSet<String> = fw_stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .filter_map(|r| r.ok())
            .collect();

        if let Some(repo) = normalized_repo {
            // Project memory firewall: firewalled repo content (via source_repo, target_repo, or scope)
            // may never leak into another repo, regardless of tier.
            conditions.push(
                "NOT EXISTS (\
                    SELECT 1 FROM repos fr \
                    WHERE fr.firewall = 1 \
                      AND LOWER(fr.id) != LOWER(?) \
                      AND (\
                          LOWER(COALESCE(m.source_repo, '')) = LOWER(fr.id) \
                          OR LOWER(COALESCE(m.target_repo, '')) = LOWER(fr.id) \
                          OR LOWER(m.scope) = LOWER(fr.id)\
                      )\
                )"
                .to_string(),
            );
            bind_params.push(SqlValue::Text(repo.to_string()));

            if !include_cross {
                conditions.push(
                    "(m.tier = 'L3' AND (LOWER(COALESCE(m.source_repo, '')) = LOWER(?) OR LOWER(m.scope) = LOWER(?)))"
                        .to_string(),
                );
                bind_params.push(SqlValue::Text(repo.to_string()));
                bind_params.push(SqlValue::Text(repo.to_string()));
            } else {
                conditions.push(
                    "(m.tier = 'L1' \
                     OR (m.tier = 'L2' AND (\
                         LOWER(COALESCE(m.source_repo, '')) = LOWER(?) \
                         OR LOWER(COALESCE(m.target_repo, '')) = LOWER(?) \
                         OR (m.source_repo IS NULL AND m.target_repo IS NULL)\
                     )) \
                     OR (m.tier = 'L3' AND (\
                         LOWER(COALESCE(m.source_repo, '')) = LOWER(?) \
                         OR LOWER(m.scope) = LOWER(?)\
                     )))"
                        .to_string(),
                );
                bind_params.push(SqlValue::Text(repo.to_string()));
                bind_params.push(SqlValue::Text(repo.to_string()));
                bind_params.push(SqlValue::Text(repo.to_string()));
                bind_params.push(SqlValue::Text(repo.to_string()));
            }
        } else {
            // Free-space / unscoped query: block ANY memory (L1/L2/L3) tied to a firewalled repo.
            conditions.push(
                "NOT EXISTS (\
                    SELECT 1 FROM repos fr \
                    WHERE fr.firewall = 1 \
                      AND (\
                          LOWER(COALESCE(m.source_repo, '')) = LOWER(fr.id) \
                          OR LOWER(COALESCE(m.target_repo, '')) = LOWER(fr.id) \
                          OR LOWER(m.scope) = LOWER(fr.id)\
                      )\
                )"
                .to_string(),
            );
            if !include_cross {
                conditions.push("m.tier != 'L2'".to_string());
            }
        }

        if raw_query.is_some() {
            let haystack = "(m.scope || ' ' || m.text || ' ' || m.tags_text || ' ' || COALESCE(m.source_repo, '') || ' ' || COALESCE(m.target_repo, ''))";
            let mut like_parts = Vec::with_capacity(like_terms.len());
            for term in &like_terms {
                like_parts.push(format!("LOWER({haystack}) LIKE LOWER(?) ESCAPE '\\'"));
                bind_params.push(SqlValue::Text(term.clone()));
            }

            let like_joiner = if relaxed_or { " OR " } else { " AND " };
            match (&fts_expr, like_parts.is_empty()) {
                (Some(_), false) => {
                    conditions.push(format!(
                        "(fts.fts_rowid IS NOT NULL OR ({}))",
                        like_parts.join(like_joiner)
                    ));
                }
                (Some(_), true) => {
                    conditions.push("fts.fts_rowid IS NOT NULL".to_string());
                }
                (None, false) => {
                    conditions.push(format!("({})", like_parts.join(like_joiner)));
                }
                (None, true) => {
                    conditions.push("0 = 1".to_string());
                }
            }
        }

        sql.push_str(" WHERE ");
        sql.push_str(&conditions.join(" AND "));

        if fts_expr.is_some() {
            sql.push_str(
                " ORDER BY CASE WHEN fts.rank IS NOT NULL THEN 0 ELSE 1 END ASC, \
                 fts.rank ASC, \
                 CASE m.tier WHEN 'L1' THEN 0 WHEN 'L2' THEN 1 ELSE 2 END ASC, \
                 m.updated_at DESC",
            );
        } else {
            sql.push_str(
                " ORDER BY CASE m.tier WHEN 'L1' THEN 0 WHEN 'L2' THEN 1 ELSE 2 END ASC, \
                 m.updated_at DESC, m.id ASC",
            );
        }

        let limit = req.limit.unwrap_or(50).clamp(1, 500);
        let sql_limit = if firewalled_repos.is_empty() {
            limit as i64
        } else {
            (limit.saturating_mul(2).min(500)) as i64
        };
        sql.push_str(" LIMIT ?");
        bind_params.push(SqlValue::Integer(sql_limit));

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind_params.iter()), row_to_memory)?;
        let mut out = Vec::new();
        for r in rows {
            let mem = r?;
            if !firewalled_repos.is_empty()
                && scope_touches_blocked_firewall(&mem.scope, &firewalled_repos, normalized_repo)
            {
                continue;
            }
            out.push(mem);
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    /* ── Multi-Device Trust Store (`paired_devices` & `remote_hosts`) ── */

    pub fn list_paired_devices(&self) -> Result<Vec<PairedDevice>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            r#"
            SELECT endpoint_id, device_name, platform, scopes_json, paired_at, last_seen_at, revoked_at
            FROM paired_devices
            ORDER BY paired_at DESC
            "#,
        )?;
        let rows = stmt.query_map([], |row| {
            let scopes_json: String = row.get(3)?;
            let scopes: Vec<DeviceScope> =
                serde_json::from_str(&scopes_json).unwrap_or_else(|_| DeviceScope::default_client_scopes());
            Ok(PairedDevice {
                endpoint_id: row.get(0)?,
                device_name: row.get(1)?,
                platform: row.get(2)?,
                scopes,
                paired_at: row.get(4)?,
                last_seen_at: row.get(5)?,
                revoked_at: row.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_paired_device(&self, endpoint_id: &str) -> Result<Option<PairedDevice>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            r#"
            SELECT endpoint_id, device_name, platform, scopes_json, paired_at, last_seen_at, revoked_at
            FROM paired_devices
            WHERE endpoint_id = ?1
            "#,
            params![endpoint_id],
            |row| {
                let scopes_json: String = row.get(3)?;
                let scopes: Vec<DeviceScope> = serde_json::from_str(&scopes_json)
                    .unwrap_or_else(|_| DeviceScope::default_client_scopes());
                Ok(PairedDevice {
                    endpoint_id: row.get(0)?,
                    device_name: row.get(1)?,
                    platform: row.get(2)?,
                    scopes,
                    paired_at: row.get(4)?,
                    last_seen_at: row.get(5)?,
                    revoked_at: row.get(6)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn upsert_paired_device(
        &self,
        endpoint_id: &str,
        device_name: &str,
        platform: &str,
        scopes: &[DeviceScope],
    ) -> Result<PairedDevice> {
        let now = chrono::Utc::now().to_rfc3339();
        let scopes_json = serde_json::to_string(scopes)?;
        let conn = self.lock_conn()?;
        conn.execute(
            r#"
            INSERT INTO paired_devices
                (endpoint_id, device_name, platform, scopes_json, paired_at, last_seen_at, revoked_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)
            ON CONFLICT(endpoint_id) DO UPDATE SET
                device_name = excluded.device_name,
                platform = excluded.platform,
                scopes_json = excluded.scopes_json,
                last_seen_at = excluded.last_seen_at,
                revoked_at = NULL
            "#,
            params![endpoint_id, device_name, platform, scopes_json, now, now],
        )?;
        Ok(PairedDevice {
            endpoint_id: endpoint_id.to_string(),
            device_name: device_name.to_string(),
            platform: platform.to_string(),
            scopes: scopes.to_vec(),
            paired_at: now.clone(),
            last_seen_at: now,
            revoked_at: None,
        })
    }

    pub fn touch_paired_device(&self, endpoint_id: &str) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE paired_devices SET last_seen_at = ?1 WHERE endpoint_id = ?2",
            params![now, endpoint_id],
        )?;
        Ok(())
    }

    pub fn revoke_paired_device(&self, endpoint_id: &str) -> Result<bool> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        let affected = conn.execute(
            "UPDATE paired_devices SET revoked_at = ?1 WHERE endpoint_id = ?2 AND revoked_at IS NULL",
            params![now, endpoint_id],
        )?;
        Ok(affected > 0)
    }

    pub fn delete_paired_device(&self, endpoint_id: &str) -> Result<bool> {
        let conn = self.lock_conn()?;
        let affected = conn.execute(
            "DELETE FROM paired_devices WHERE endpoint_id = ?1",
            params![endpoint_id],
        )?;
        Ok(affected > 0)
    }

    pub fn list_remote_hosts(&self) -> Result<Vec<RemoteHostRecord>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            r#"
            SELECT endpoint_id, host_name, endpoint_addr_json, scopes_json, always_on, last_seq, paired_at, last_connected_at
            FROM remote_hosts
            ORDER BY paired_at DESC
            "#,
        )?;
        let rows = stmt.query_map([], |row| {
            let scopes_json: String = row.get(3)?;
            let scopes: Vec<DeviceScope> =
                serde_json::from_str(&scopes_json).unwrap_or_else(|_| DeviceScope::default_client_scopes());
            Ok(RemoteHostRecord {
                endpoint_id: row.get(0)?,
                host_name: row.get(1)?,
                endpoint_addr_json: row.get(2)?,
                scopes,
                always_on: row.get::<_, i64>(4)? != 0,
                last_seq: row.get::<_, i64>(5)?.max(0) as u64,
                paired_at: row.get(6)?,
                last_connected_at: row.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn upsert_remote_host(&self, host: &RemoteHostRecord) -> Result<()> {
        let scopes_json = serde_json::to_string(&host.scopes)?;
        let conn = self.lock_conn()?;
        conn.execute(
            r#"
            INSERT INTO remote_hosts
                (endpoint_id, host_name, endpoint_addr_json, scopes_json, always_on, last_seq, paired_at, last_connected_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(endpoint_id) DO UPDATE SET
                host_name = excluded.host_name,
                endpoint_addr_json = excluded.endpoint_addr_json,
                scopes_json = excluded.scopes_json,
                always_on = excluded.always_on,
                last_seq = excluded.last_seq,
                last_connected_at = excluded.last_connected_at
            "#,
            params![
                host.endpoint_id,
                host.host_name,
                host.endpoint_addr_json,
                scopes_json,
                bool_to_int(host.always_on),
                host.last_seq as i64,
                host.paired_at,
                host.last_connected_at,
            ],
        )?;
        Ok(())
    }

    pub fn update_remote_host_seq(&self, endpoint_id: &str, last_seq: u64) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE remote_hosts SET last_seq = ?1, last_connected_at = ?2 WHERE endpoint_id = ?3",
            params![last_seq as i64, now, endpoint_id],
        )?;
        Ok(())
    }

    pub fn delete_remote_host(&self, endpoint_id: &str) -> Result<bool> {
        let conn = self.lock_conn()?;
        let affected = conn.execute(
            "DELETE FROM remote_hosts WHERE endpoint_id = ?1",
            params![endpoint_id],
        )?;
        Ok(affected > 0)
    }
}

impl StoreApi for Store {
    fn get_settings(&self) -> Result<AppSettings> {
        let conn = self.lock_conn()?;
        let row: Option<(
            String,
            String,
            i64,
            String,
            String,
            String,
            String,
            i64,
            i64,
            String,
            String,
            Option<String>,
            i64,
            Option<String>,
            i64,
        )> = conn
            .query_row(
                r#"
                SELECT theme, default_editor, auto_internal_align, permission_mode, default_engine,
                       acp_overrides_json, custom_acp_agents_json,
                       auto_check_updates, auto_install_updates, update_gitea_url, update_gitea_repo,
                       update_gitea_token, update_include_prerelease, push_webhook_url,
                       queue_follow_ups_while_busy
                FROM settings
                WHERE id = 1
                "#,
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get(10)?,
                        r.get(11)?,
                        r.get(12)?,
                        r.get(13)?,
                        r.get(14)?,
                    ))
                },
            )
            .optional()?;

        let mut settings = match row {
            Some((
                t,
                ed,
                align,
                perm,
                eng,
                ov_json,
                custom_json,
                auto_check,
                auto_install,
                gitea_url,
                gitea_repo,
                gitea_token,
                include_pre,
                push_url,
                queue_follow_ups,
            )) => {
                let overrides: HashMap<String, AcpEngineOverride> =
                    serde_json::from_str(&ov_json).unwrap_or_default();
                let custom: Vec<CustomAcpAgent> =
                    serde_json::from_str(&custom_json).unwrap_or_default();
                let mode = PermissionMode::from_str_lossy(&perm);
                AppSettings {
                    theme: str_to_theme(&t),
                    default_editor: ed,
                    auto_internal_align: align != 0,
                    permission_mode: mode,
                    default_engine: EngineId::from_str_lossy(&eng),
                    acp_overrides: overrides,
                    custom_acp_agents: custom,
                    auto_check_updates: auto_check != 0,
                    auto_install_updates: auto_install != 0,
                    update_gitea_url: if gitea_url.trim().is_empty() {
                        DEFAULT_UPDATE_GITEA_URL.to_string()
                    } else {
                        gitea_url.trim().to_string()
                    },
                    update_gitea_repo: if gitea_repo.trim().is_empty() {
                        DEFAULT_UPDATE_GITEA_REPO.to_string()
                    } else {
                        gitea_repo.trim().to_string()
                    },
                    update_gitea_token: gitea_token
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    update_include_prerelease: include_pre != 0,
                    push_webhook_url: push_url
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    queue_follow_ups_while_busy: queue_follow_ups != 0,
                    data_dir: String::new(),
                    config_path: String::new(),
                }
            }
            None => AppSettings::default(),
        };

        settings.data_dir = self.data_dir.display().to_string();
        settings.config_path = files::config_path(&self.data_dir).display().to_string();
        Ok(settings)
    }

    fn list_repos(&self) -> Result<Vec<RepoWorkspace>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            r#"
            SELECT id, short, name, path, accent, default_branch, firewall, created_at
            FROM repos
            ORDER BY sort_order ASC, created_at ASC
            "#,
        )?;
        let rows = stmt.query_map([], row_to_repo)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    fn get_thread(&self, thread_id: &str) -> Result<Option<ProjectRun>> {
        let conn = self.lock_conn()?;
        Self::get_thread_conn(&conn, thread_id)
    }

    fn list_threads(&self) -> Result<Vec<ProjectRun>> {
        Store::list_threads(self)
    }

    fn list_child_threads(&self, parent_thread_id: &str) -> Result<Vec<ProjectRun>> {
        let conn = self.lock_conn()?;
        Self::list_child_threads_conn(&conn, parent_thread_id)
    }

    fn save_thread(&self, thread: &ProjectRun) -> Result<()> {
        let conn = self.lock_conn()?;
        Self::save_thread_conn(&conn, thread)?;
        let _ = messages::sync_thread_messages_snapshot_conn(&conn, &thread.id, &thread.stream);
        Ok(())
    }

    fn update_thread_title_if_eligible(
        &self,
        thread_id: &str,
        title: &str,
        title_source: &str,
        force: bool,
    ) -> Result<bool> {
        let clean_title = title.trim();
        if clean_title.is_empty() {
            return Ok(false);
        }
        let conn = self.lock_conn()?;
        let row: Option<(Option<String>, Option<String>, String)> = conn
            .query_row(
                "SELECT title_source, parent_thread_id, slug FROM threads WHERE id = ?1",
                params![thread_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((existing_source, parent_thread_id, existing_slug)) = row else {
            return Ok(false);
        };
        if !force {
            if parent_thread_id.is_some() {
                return Ok(false);
            }
            if matches!(existing_source.as_deref(), Some("user") | Some("ai_summary")) {
                return Ok(false);
            }
        }
        if existing_slug == clean_title && existing_source.as_deref() == Some(title_source) {
            return Ok(false);
        }
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE threads SET slug = ?1, title_source = ?2, updated_at = ?3 WHERE id = ?4",
            params![clean_title, title_source, now, thread_id],
        )?;
        Ok(true)
    }

    fn append_stream_item(&self, thread_id: &str, item: StreamItem) -> Result<()> {
        let conn = self.lock_conn()?;
        let mut thread = Self::ensure_thread_conn(&conn, thread_id)?;
        // Append O(1) into normalized `thread_messages` BEFORE updating `threads.stream_json`
        // so one-time legacy backfill never duplicates the newly appended item.
        if let Err(err) = messages::append_thread_message_conn(&conn, thread_id, &item) {
            tracing::warn!(
                thread_id = %thread_id,
                "best-effort normalized thread_messages append failed: {err}"
            );
        }
        // Automatically clear any transient `"live-progress"` checkpoint once a settled
        // assistant/deliverable turn item lands so completed threads stay clean.
        if matches!(
            item,
            StreamItem::Assistant { .. } | StreamItem::Deliverable { .. }
        ) {
            thread.stream.retain(|existing| {
                !matches!(
                    existing,
                    StreamItem::AutoSummary { id, .. } if id == "live-progress"
                )
            });
        }
        let is_open_decision = matches!(
            item,
            StreamItem::ProductDecision { resolved: None, .. }
        );
        thread.stream.push(item);

        let stream_json = serde_json::to_string(&thread.stream)?;
        let now = chrono::Utc::now().to_rfc3339();
        if is_open_decision {
            conn.execute(
                "UPDATE threads SET stream_json = ?1, project_state = 'decision', ambient = 'amber', updated_at = ?2 WHERE id = ?3",
                params![stream_json, now, thread_id],
            )?;
        } else {
            conn.execute(
                "UPDATE threads SET stream_json = ?1, updated_at = ?2 WHERE id = ?3",
                params![stream_json, now, thread_id],
            )?;
        }
        Ok(())
    }

    fn upsert_live_progress_stream_item(
        &self,
        thread_id: &str,
        item: Option<StreamItem>,
    ) -> Result<()> {
        let conn = self.lock_conn()?;
        let Some(mut thread) = Self::get_thread_conn(&conn, thread_id)? else {
            return Ok(());
        };
        let mut changed = false;
        let existing_pos = thread.stream.iter().position(|existing| {
            matches!(
                existing,
                StreamItem::AutoSummary { id, .. } if id == "live-progress"
            )
        });
        match (existing_pos, item) {
            (Some(idx), Some(next_item)) => {
                thread.stream[idx] = next_item;
                changed = true;
            }
            (None, Some(next_item)) => {
                thread.stream.push(next_item);
                changed = true;
            }
            (Some(idx), None) => {
                thread.stream.remove(idx);
                changed = true;
            }
            (None, None) => {}
        }
        if !changed {
            return Ok(());
        }
        let stream_json = serde_json::to_string(&thread.stream)?;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE threads SET stream_json = ?1, updated_at = ?2 WHERE id = ?3",
            params![stream_json, now, thread_id],
        )?;
        Ok(())
    }

    fn publish_artifact(
        &self,
        thread_id: &str,
        mut artifact: LivingArtifact,
    ) -> Result<LivingArtifact> {
        if artifact.id.trim().is_empty() {
            artifact.id = format!("art-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        }
        let conn = self.lock_conn()?;
        let mut thread = Self::ensure_thread_conn(&conn, thread_id)?;
        if let Some(slot) = thread.artifacts.iter_mut().find(|a| a.id == artifact.id) {
            *slot = artifact.clone();
        } else {
            thread.artifacts.push(artifact.clone());
        }
        let artifacts_json = serde_json::to_string(&thread.artifacts)?;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE threads SET artifacts_json = ?1, updated_at = ?2 WHERE id = ?3",
            params![artifacts_json, now, thread_id],
        )?;
        Ok(artifact)
    }

    fn post_swarm_board(
        &self,
        thread_id: &str,
        mut post: SwarmBoardPost,
    ) -> Result<SwarmBoardPost> {
        if post.id.trim().is_empty() {
            post.id = format!("sb-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        }
        if post.time.trim().is_empty() {
            post.time = chrono::Local::now().format("%H:%M").to_string();
        }
        let conn = self.lock_conn()?;
        let mut thread = Self::ensure_thread_conn(&conn, thread_id)?;
        thread.swarm_board.push(post.clone());
        let board_json = serde_json::to_string(&thread.swarm_board)?;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE threads SET swarm_board_json = ?1, updated_at = ?2 WHERE id = ?3",
            params![board_json, now, thread_id],
        )?;
        Ok(post)
    }

    fn list_swarm_board(&self, thread_id: &str) -> Result<Vec<SwarmBoardPost>> {
        let conn = self.lock_conn()?;
        let board_json: Option<String> = conn
            .query_row(
                "SELECT swarm_board_json FROM threads WHERE id = ?1",
                params![thread_id],
                |row| row.get(0),
            )
            .optional()?;
        match board_json {
            Some(raw) => Ok(serde_json::from_str(&raw).unwrap_or_default()),
            None => Ok(vec![]),
        }
    }

    fn upsert_worker(&self, thread_id: &str, worker: WorkerNode) -> Result<()> {
        let conn = self.lock_conn()?;
        let mut thread = Self::ensure_thread_conn(&conn, thread_id)?;
        let worker_id = worker.id.clone();
        let is_gate = worker.status == WorkerStatus::Gate;

        if let Some(slot) = thread.workers.iter_mut().find(|w| w.id == worker_id) {
            *slot = worker;
        } else {
            thread.workers.push(worker);
        }
        if thread.selected_worker_id.is_empty() {
            thread.selected_worker_id = worker_id;
        }
        let workers_json = serde_json::to_string(&thread.workers)?;
        let now = chrono::Utc::now().to_rfc3339();
        if is_gate {
            conn.execute(
                "UPDATE threads SET workers_json = ?1, selected_worker_id = ?2, ambient = 'amber', updated_at = ?3 WHERE id = ?4",
                params![workers_json, thread.selected_worker_id, now, thread_id],
            )?;
        } else {
            conn.execute(
                "UPDATE threads SET workers_json = ?1, selected_worker_id = ?2, updated_at = ?3 WHERE id = ?4",
                params![workers_json, thread.selected_worker_id, now, thread_id],
            )?;
        }
        Ok(())
    }

    fn list_global_agents(&self) -> Result<Vec<GlobalAgent>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            r#"
            SELECT id, handle, name, engine, role, instructions, auto_trigger,
                   skills_json, global_memory_enabled, memory_scope, memory_projects_json
            FROM global_agents
            ORDER BY sort_order ASC, created_at ASC
            "#,
        )?;
        let rows = stmt.query_map([], row_to_global_agent)?;
        let mut agents = Vec::new();
        for r in rows {
            let mut agent = r?;
            agent.memory_items = Self::load_memories_for_agent_conn(&conn, &agent.id)?;
            agents.push(agent);
        }
        Ok(agents)
    }

    fn get_global_agent_by_handle(&self, handle: &str) -> Result<Option<GlobalAgent>> {
        let normalized = files::normalize_handle(handle);
        let conn = self.lock_conn()?;
        let agent = conn
            .query_row(
                r#"
                SELECT id, handle, name, engine, role, instructions, auto_trigger,
                       skills_json, global_memory_enabled, memory_scope, memory_projects_json
                FROM global_agents
                WHERE LOWER(handle) = LOWER(?1) OR LOWER(id) = LOWER(?2)
                LIMIT 1
                "#,
                params![normalized, handle.trim()],
                row_to_global_agent,
            )
            .optional()?;
        match agent {
            Some(mut a) => {
                a.memory_items = Self::load_memories_for_agent_conn(&conn, &a.id)?;
                Ok(Some(a))
            }
            None => Ok(None),
        }
    }

    fn create_global_agent(&self, req: CreateGlobalAgentRequest) -> Result<GlobalAgent> {
        Store::create_global_agent(self, req)
    }

    fn update_global_agent(&self, req: UpdateGlobalAgentRequest) -> Result<GlobalAgent> {
        Store::update_global_agent(self, req)
    }

    fn delete_global_agent(&self, agent_id: &str) -> Result<()> {
        Store::delete_global_agent(self, agent_id)
    }

    fn list_shared_bots(&self) -> Result<Vec<crate::types::SharedBotRecord>> {
        Store::list_shared_bots(self)
    }

    fn query_memories(&self, req: &MemoryQueryRequest) -> Result<Vec<AgentMemoryItem>> {
        let conn = self.lock_conn()?;
        let raw_query = req
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        // Phase 1: High-precision search (FTS5 AND + LIKE all whitespace terms).
        let strict = Self::execute_memory_query(&conn, req, raw_query, false)?;
        if !strict.is_empty() || raw_query.is_none() {
            return Ok(strict);
        }

        // Phase 2: Natural-language prompt fallback (FTS5 BM25 OR across multi-token queries)
        // so full sentences like "帮我检查一下tokio的RwLock并发锁" still recall relevant memories.
        let tokens = extract_search_tokens(raw_query.unwrap_or_default());
        if tokens.len() > 1 {
            return Self::execute_memory_query(&conn, req, raw_query, true);
        }
        Ok(strict)
    }

    fn upsert_memory(&self, req: &MemoryUpsertRequest) -> Result<AgentMemoryItem> {
        let conn = self.lock_conn()?;
        let id = req
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("m-{}", &uuid::Uuid::new_v4().to_string()[..8]));

        let resolved_agent_id = match req.agent_id.as_deref() {
            Some(raw) => {
                if let Some(candidate) = Self::resolve_agent_id_conn(&conn, raw)? {
                    let exists: Option<String> = conn
                        .query_row(
                            "SELECT id FROM global_agents WHERE id = ?1",
                            params![candidate],
                            |row| row.get(0),
                        )
                        .optional()?;
                    exists
                } else {
                    None
                }
            }
            None => None,
        };

        let now = chrono::Utc::now().to_rfc3339();
        let tags_json = serde_json::to_string(&req.tags)?;
        let tags_text = req.tags.join(" ");
        let enabled = req.enabled.unwrap_or(true);
        let source_repo = req
            .source_repo
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let target_repo = req
            .target_repo
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        conn.execute(
            r#"
            INSERT INTO memories
                (id, agent_id, tier, scope, text, tags_json, tags_text, source_repo,
                 target_repo, enabled, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            ON CONFLICT(id) DO UPDATE SET
                agent_id = excluded.agent_id,
                tier = excluded.tier,
                scope = excluded.scope,
                text = excluded.text,
                tags_json = excluded.tags_json,
                tags_text = excluded.tags_text,
                source_repo = excluded.source_repo,
                target_repo = excluded.target_repo,
                enabled = excluded.enabled,
                updated_at = excluded.updated_at
            "#,
            params![
                id,
                resolved_agent_id,
                req.tier.as_str(),
                req.scope.trim(),
                req.text.trim(),
                tags_json,
                tags_text,
                source_repo,
                target_repo,
                bool_to_int(enabled),
                now,
                now,
            ],
        )?;

        Self::get_memory_conn(&conn, &id)?
            .ok_or_else(|| anyhow!("memory missing after upsert: {id}"))
    }

    fn bot_todo_create(
        &self,
        req: crate::types::CreateBotTodoParams,
    ) -> Result<crate::types::BotTodoCreateOutcome> {
        Store::bot_todo_create(self, req)
    }

    fn bot_todo_update(
        &self,
        req: crate::types::UpdateBotTodoParams,
    ) -> Result<crate::types::BotTodoDetail> {
        Store::bot_todo_update(self, req)
    }

    fn bot_todo_add_activity(
        &self,
        req: crate::types::AddBotTodoActivityParams,
    ) -> Result<crate::types::BotTodoDetail> {
        Store::bot_todo_add_activity(self, req)
    }

    fn bot_todo_list(
        &self,
        req: crate::types::ListBotTodosParams,
    ) -> Result<Vec<crate::types::BotTodoRecord>> {
        Store::bot_todo_list(self, req)
    }

    fn bot_todo_get_detail(
        &self,
        todo_ref: &str,
        bot_id_hint: Option<&str>,
    ) -> Result<Option<crate::types::BotTodoDetail>> {
        Store::bot_todo_get_detail(self, todo_ref, bot_id_hint)
    }

    fn bot_todo_delete(&self, todo_ref: &str) -> Result<crate::types::DeleteBotTodoResponse> {
        Store::bot_todo_delete(self, todo_ref)
    }

    fn bot_todo_find_recent_active_for_thread(
        &self,
        thread_id: &str,
        max_age_secs: i64,
    ) -> Result<Option<crate::types::BotTodoRecord>> {
        Store::bot_todo_find_recent_active_for_thread(self, thread_id, max_age_secs)
    }

    fn bot_todo_link_subtask(
        &self,
        todo_ref: &str,
        child_thread_id: &str,
        actor_name: &str,
        actor_handle: Option<&str>,
        body: &str,
    ) -> Result<Option<crate::types::BotTodoDetail>> {
        Store::bot_todo_link_subtask(self, todo_ref, child_thread_id, actor_name, actor_handle, body)
    }

    fn bot_todo_on_subtask_settled(
        &self,
        child_thread_id: &str,
        outcome_status: &str,
        actor_name: &str,
        actor_handle: Option<&str>,
        summary: &str,
    ) -> Result<Option<crate::types::BotTodoDetail>> {
        Store::bot_todo_on_subtask_settled(
            self,
            child_thread_id,
            outcome_status,
            actor_name,
            actor_handle,
            summary,
        )
    }

    fn bot_todo_attach_question_set(
        &self,
        todo_ref: &str,
        question_set_id: &str,
        question_count: usize,
        title: &str,
        actor_name: &str,
        actor_handle: Option<&str>,
    ) -> Result<Option<crate::types::BotTodoDetail>> {
        Store::bot_todo_attach_question_set(
            self,
            todo_ref,
            question_set_id,
            question_count,
            title,
            actor_name,
            actor_handle,
        )
    }

    fn bot_todo_record_question_answered(
        &self,
        todo_id: &str,
        question_set_id: &str,
        total_questions: usize,
        answered_count: usize,
        prompt_quote: Option<&str>,
        answers_body: &str,
    ) -> Result<Option<crate::types::BotTodoDetail>> {
        Store::bot_todo_record_question_answered(
            self,
            todo_id,
            question_set_id,
            total_questions,
            answered_count,
            prompt_quote,
            answers_body,
        )
    }

    fn is_thread_firewall_tainted(&self, thread_id: &str) -> Result<bool> {
        Store::is_thread_firewall_tainted(self, thread_id)
    }

    fn set_thread_firewall_tainted(&self, thread_id: &str, tainted: bool) -> Result<()> {
        Store::set_thread_firewall_tainted(self, thread_id, tainted)
    }

    fn set_thread_active_turn_firewall_tainted(
        &self,
        thread_id: &str,
        tainted: bool,
    ) -> Result<()> {
        Store::set_thread_active_turn_firewall_tainted(self, thread_id, tainted)
    }

    fn mark_bot_todo_firewall_tainted(&self, todo_id: &str) -> Result<()> {
        Store::mark_bot_todo_firewall_tainted(self, todo_id)
    }
}

#[derive(Debug, Clone)]
pub struct ExtensionStateRow {
    pub ext_id: String,
    pub source_kind: String,
    pub manifest_format: String,
    pub manifest_version: i64,
    pub version: String,
    pub installed: bool,
    pub source_path: Option<String>,
    pub bundle_sha256: Option<String>,
    pub installed_at: String,
    pub enabled_at: Option<String>,
    pub disabled_at: Option<String>,
    pub last_reloaded_at: Option<String>,
    pub last_error: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct ExtensionGrantRow {
    pub ext_id: String,
    pub capability_fingerprint: String,
    pub granted_capabilities_json: String,
    pub approved_origins_json: String,
    pub granted_at: String,
    pub updated_at: String,
}

fn row_to_extension_state(row: &rusqlite::Row<'_>) -> rusqlite::Result<ExtensionStateRow> {
    let installed: i64 = row.get(5)?;
    Ok(ExtensionStateRow {
        ext_id: row.get(0)?,
        source_kind: row.get(1)?,
        manifest_format: row.get(2)?,
        manifest_version: row.get(3)?,
        version: row.get(4)?,
        installed: installed != 0,
        source_path: row.get(6)?,
        bundle_sha256: row.get(7)?,
        installed_at: row.get(8)?,
        enabled_at: row.get(9)?,
        disabled_at: row.get(10)?,
        last_reloaded_at: row.get(11)?,
        last_error: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

fn row_to_extension_grant(row: &rusqlite::Row<'_>) -> rusqlite::Result<ExtensionGrantRow> {
    Ok(ExtensionGrantRow {
        ext_id: row.get(0)?,
        capability_fingerprint: row.get(1)?,
        granted_capabilities_json: row.get(2)?,
        approved_origins_json: row.get(3)?,
        granted_at: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

/* ── Row Mapping & Utility Functions ── */

fn bool_to_int(b: bool) -> i64 {
    if b {
        1
    } else {
        0
    }
}

fn theme_to_str(t: &ThemeId) -> &'static str {
    match t {
        ThemeId::Geist => "geist",
        ThemeId::Linear => "linear",
        ThemeId::Vesper => "vesper",
        ThemeId::Flexoki => "flexoki",
    }
}

fn str_to_theme(s: &str) -> ThemeId {
    match s.trim().to_lowercase().as_str() {
        "linear" => ThemeId::Linear,
        "vesper" => ThemeId::Vesper,
        "flexoki" => ThemeId::Flexoki,
        _ => ThemeId::Geist,
    }
}

fn row_to_project_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectRun> {
    let swarm_board_json: String = row.get(14)?;
    let swarm_snapshots_json: String = row.get(15)?;
    let artifacts_json: String = row.get(16)?;
    let workers_json: String = row.get(17)?;
    let pty_mounted_json: String = row.get(18)?;
    let pty_logs_json: String = row.get(19)?;
    let files_json: String = row.get(20)?;
    let notes_json: String = row.get(21)?;
    let stream_json: String = row.get(22)?;
    let acp_session_id: Option<String> = row.get(23).unwrap_or(None);
    let acp_engine_raw: Option<String> = row.get(24).unwrap_or(None);
    let parent_thread_id: Option<String> = row.get(25).unwrap_or(None);
    let thread_source: Option<String> = row.get(26).unwrap_or(None);
    let delegated_role: Option<String> = row.get(27).unwrap_or(None);
    let delegated_status: Option<String> = row.get(28).unwrap_or(None);
    let delegated_engine_raw: Option<String> = row.get(29).unwrap_or(None);
    let delegated_model: Option<String> = row.get(30).unwrap_or(None);
    let delegated_effort: Option<String> = row.get(31).unwrap_or(None);
    let pending_question_json: Option<String> = row.get(32).unwrap_or(None);
    let delegated_agent_handle: Option<String> = row.get(33).unwrap_or(None);
    let title_source: Option<String> = row.get(34).unwrap_or(None);
    let linked_todo_id: Option<String> = row.get(35).unwrap_or(None);
    let linked_todo_seq: Option<i64> = row.get(36).unwrap_or(None);
    let pending_question = pending_question_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<crate::types::PendingDelegationQuestion>(raw).ok());

    let active_file_idx_i64: i64 = row.get(6)?;

    Ok(ProjectRun {
        id: row.get(0)?,
        slug: row.get(1)?,
        title_source,
        repo: row.get(2)?,
        project_state: row.get(3)?,
        ambient: row.get(4)?,
        selected_worker_id: row.get(5)?,
        active_file_idx: active_file_idx_i64.max(0) as usize,
        pr_number: row.get(7)?,
        pr_url: row.get(8)?,
        worktree_path: row.get(9)?,
        branch_name: row.get(10)?,
        acp_session_id,
        acp_engine: acp_engine_raw.as_deref().map(EngineId::from_str_lossy),
        parent_thread_id,
        thread_source,
        delegated_role,
        delegated_status,
        delegated_engine: delegated_engine_raw
            .as_deref()
            .map(EngineId::from_str_lossy),
        delegated_model,
        delegated_effort,
        delegated_agent_handle,
        linked_todo_id,
        linked_todo_seq,
        pending_question,
        tests_label: row.get(11)?,
        tests_log: row.get(12)?,
        swarm_goal: row.get(13)?,
        swarm_board: serde_json::from_str::<Vec<SwarmBoardPost>>(&swarm_board_json)
            .unwrap_or_default(),
        swarm_snapshots: serde_json::from_str::<Vec<SwarmSnapshot>>(&swarm_snapshots_json)
            .unwrap_or_default(),
        artifacts: serde_json::from_str::<Vec<LivingArtifact>>(&artifacts_json).unwrap_or_default(),
        workers: serde_json::from_str::<Vec<WorkerNode>>(&workers_json).unwrap_or_default(),
        pty_mounted: serde_json::from_str::<HashMap<String, bool>>(&pty_mounted_json)
            .unwrap_or_default(),
        pty_logs: serde_json::from_str::<HashMap<String, Vec<String>>>(&pty_logs_json)
            .unwrap_or_default(),
        files: serde_json::from_str::<Vec<DiffFile>>(&files_json).unwrap_or_default(),
        notes: serde_json::from_str::<Vec<InlineNote>>(&notes_json).unwrap_or_default(),
        stream: serde_json::from_str::<Vec<StreamItem>>(&stream_json).unwrap_or_default(),
    })
}

fn row_to_repo(row: &rusqlite::Row<'_>) -> rusqlite::Result<RepoWorkspace> {
    let fw: i64 = row.get(6)?;
    Ok(RepoWorkspace {
        id: row.get(0)?,
        short: row.get(1)?,
        name: row.get(2)?,
        path: row.get(3)?,
        accent: row.get(4)?,
        default_branch: row.get(5)?,
        firewall: fw != 0,
        created_at: row.get(7)?,
    })
}

fn row_to_global_agent(row: &rusqlite::Row<'_>) -> rusqlite::Result<GlobalAgent> {
    let engine_str: String = row.get(3)?;
    let skills_json: String = row.get(7)?;
    let _gme: i64 = row.get(8)?;
    let scope_str: String = row.get(9)?;
    let projects_json: String = row.get(10)?;
    let memory_scope = MemoryScope::from_str_lossy(&scope_str);
    let memory_projects =
        serde_json::from_str::<MemoryProjects>(&projects_json).unwrap_or_else(|_| MemoryProjects::all());
    let global_memory_enabled = memory_scope == MemoryScope::Global;

    Ok(GlobalAgent {
        id: row.get(0)?,
        handle: row.get(1)?,
        name: row.get(2)?,
        engine: EngineId::from_str_lossy(&engine_str),
        role: row.get(4)?,
        instructions: row.get(5)?,
        auto_trigger: row.get(6)?,
        skills: serde_json::from_str::<Vec<String>>(&skills_json).unwrap_or_default(),
        global_memory_enabled,
        memory_scope,
        memory_projects,
        memory_items: vec![],
    })
}

fn row_to_memory(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentMemoryItem> {
    let tier_str: String = row.get(2)?;
    let tags_json: String = row.get(5)?;
    let enabled_i: i64 = row.get(8)?;
    Ok(AgentMemoryItem {
        id: row.get(0)?,
        agent_id: row.get(1)?,
        tier: MemoryTier::from_str_lossy(&tier_str),
        scope: row.get(3)?,
        text: row.get(4)?,
        tags: serde_json::from_str::<Vec<String>>(&tags_json).unwrap_or_default(),
        source_repo: row.get(6)?,
        target_repo: row.get(7)?,
        enabled: enabled_i != 0,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

fn row_to_extension(row: &rusqlite::Row<'_>) -> rusqlite::Result<KeelExtension> {
    let installed_i: i64 = row.get(5)?;
    let connected_opt: Option<i64> = row.get(6)?;
    let panel_opt: Option<i64> = row.get(7)?;
    Ok(KeelExtension {
        id: row.get(0)?,
        name: row.get(1)?,
        category: row.get(2)?,
        author: row.get(3)?,
        desc: row.get(4)?,
        installed: installed_i != 0,
        connected: connected_opt.map(|v| v != 0),
        panel_enabled: panel_opt.map(|v| v != 0),
        vendor_logo: row.get(8)?,
    })
}

/// Checks whether a memory's `scope` string references any firewalled repository
/// other than `current_repo` (splits across `->`, `→`, `,`, `、`, `与`, `和`).
fn scope_touches_blocked_firewall(
    scope: &str,
    firewalled_repos: &std::collections::HashSet<String>,
    current_repo: Option<&str>,
) -> bool {
    let normalized = scope
        .replace("->", "\n")
        .replace('→', "\n")
        .replace(',', "\n")
        .replace('、', "\n")
        .replace('与', "\n")
        .replace('和', "\n");

    let current_lower = current_repo.map(|r| r.to_lowercase());
    for part in normalized.lines() {
        let token = part.trim().to_lowercase();
        if token.is_empty() {
            continue;
        }
        if firewalled_repos.contains(&token) && current_lower.as_deref() != Some(token.as_str()) {
            return true;
        }
    }
    false
}

/// Split search input into clean alphanumeric/CJK tokens, separating ASCII identifier
/// runs from CJK runs so mixed prompts like "帮我检查tokio的RwLock" yield distinct tokens.
pub fn extract_search_tokens(input: &str) -> Vec<String> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        None,
        Ascii,
        NonAscii,
    }

    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut kind = Kind::None;

    for ch in input.chars() {
        let ch_kind = if ch.is_ascii_alphanumeric() || ch == '_' {
            Kind::Ascii
        } else if ch.is_alphanumeric() {
            Kind::NonAscii
        } else {
            Kind::None
        };

        if ch_kind == Kind::None {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
                kind = Kind::None;
            }
        } else if ch_kind != kind {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            current.push(ch);
            kind = ch_kind;
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    tokens
}

/// Extract safe alphanumeric/CJK tokens and quote them for FTS5 prefix MATCH
/// so special characters (`"`, `:`, `*`, `()`, `OR`, `-`) can never trigger FTS5 syntax errors.
pub fn build_safe_fts_query(input: &str, relaxed_or: bool) -> Option<String> {
    let mut tokens = extract_search_tokens(input);
    if relaxed_or {
        tokens.retain(|t| {
            if t.is_ascii() {
                let lower = t.to_ascii_lowercase();
                t.len() >= 3 && !matches!(lower.as_str(), "and" | "not" | "the" | "for")
            } else {
                t.chars().count() >= 2
            }
        });
    }
    if tokens.is_empty() {
        return None;
    }

    let joiner = if relaxed_or { " OR " } else { " " };
    let expr = tokens
        .into_iter()
        .map(|tok| format!("\"{}\"*", tok.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(joiner);
    Some(expr)
}

fn escape_like_term(term: &str) -> String {
    let mut out = String::with_capacity(term.len());
    for ch in term.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn sanitize_slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let cleaned = out.trim_matches('-').to_string();
    if cleaned.is_empty() {
        format!("repo-{}", &uuid::Uuid::new_v4().to_string()[..6])
    } else {
        cleaned
    }
}

fn expand_tilde_path(raw: &str) -> String {
    if raw == "~" {
        return dirs::home_dir()
            .map(|h| h.display().to_string())
            .unwrap_or_else(|| raw.to_string());
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).display().to_string();
        }
    }
    raw.to_string()
}

fn detect_git_branch(path: &Path) -> Option<String> {
    if !path.exists() {
        return None;
    }
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["symbolic-ref", "--short", "HEAD"])
        .output()
        .ok()?;
    if out.status.success() {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::DecisionOption;
    use tempfile::TempDir;

    #[test]
    fn test_sqlite_persistence_and_toml_sync_across_restart() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");

        // 1. First boot starts completely clean (zero fake repos/threads/memories) + writes config.toml and agents/*.toml
        {
            let store = Store::open_in_dir(data_dir.clone())?;
            assert!(store.list_repos()?.is_empty());
            assert!(store.list_threads()?.is_empty());

            // Add real repos and verify firewall toggle persistence
            let r_core = store.add_repo("keel-core".into(), tmp.path().join("keel-core").display().to_string())?;
            let r_sdk = store.add_repo("agy-sdk".into(), tmp.path().join("agy-sdk").display().to_string())?;
            assert_eq!(r_core.id, "keel-core");
            assert!(!r_sdk.firewall);

            let toggled_fw = store.set_repo_firewall("agy-sdk", true)?;
            assert!(toggled_fw.firewall);
            let restored_fw = store.set_repo_firewall("agy-sdk", false)?;
            assert!(!restored_fw.firewall);

            let agents = store.list_global_agents()?;
            assert!(
                agents.is_empty(),
                "fresh store must not pre-seed default bots/agents"
            );

            assert!(data_dir.join("config.toml").exists());
            assert!(!data_dir.join("agents/reviewer.toml").exists());

            let exts = store.list_extensions()?;
            assert_eq!(exts.len(), 1);
            assert!(exts.iter().any(|e| e.id == "swarm-orchestrator" && e.installed));
            assert!(!exts.iter().any(|e| e.id == "browser-stage"));

            // Default theme is Geist light and synced to config.toml
            let mut settings = store.get_settings()?;
            assert_eq!(settings.theme, ThemeId::Geist);
            assert_eq!(settings.permission_mode, PermissionMode::AutoEdits);
            assert!(settings.auto_check_updates);
            assert!(!settings.auto_install_updates);
            assert_eq!(settings.update_gitea_url, DEFAULT_UPDATE_GITEA_URL);
            assert_eq!(settings.update_gitea_repo, DEFAULT_UPDATE_GITEA_REPO);
            assert_eq!(settings.update_gitea_token, None);
            assert!(!settings.update_include_prerelease);
            assert_eq!(settings.push_webhook_url, None);
            let initial_toml = std::fs::read_to_string(data_dir.join("config.toml"))?;
            assert!(initial_toml.contains("geist"));

            // Update settings (including permission_mode, env vars, custom_acp_agents, updater & push) -> persists to SQLite + config.toml
            settings.theme = ThemeId::Vesper;
            settings.default_editor = "Cursor".into();
            settings.permission_mode = PermissionMode::Supervised;
            settings.auto_internal_align = false;
            settings.default_engine = EngineId::Cdx;
            settings.auto_check_updates = false;
            settings.auto_install_updates = true;
            settings.update_gitea_url = "https://git.internal.example".into();
            settings.update_gitea_repo = "team/keel".into();
            settings.update_gitea_token = Some("secret-token-never-in-toml".into());
            settings.update_include_prerelease = true;
            settings.push_webhook_url = Some("https://api.day.app/demo-device-key".into());
            let mut cdx_env = HashMap::new();
            cdx_env.insert("OPENAI_BASE_URL".into(), "https://api.example.com/v1".into());
            settings.acp_overrides.insert(
                "CDX".into(),
                AcpEngineOverride {
                    engine_id: EngineId::Cdx,
                    enabled: true,
                    binary_path: "/usr/local/bin/codex-acp".into(),
                    extra_args: vec!["--stdio".into()],
                    env: cdx_env,
                },
            );
            settings.custom_acp_agents.push(CustomAcpAgent {
                id: "custom-local".into(),
                name: "Local Python ACP".into(),
                command: "python3".into(),
                args: vec!["-m".into(), "my_acp".into()],
                env: HashMap::new(),
                enabled: true,
            });
            store.update_settings(settings)?;

            let toml_raw = std::fs::read_to_string(data_dir.join("config.toml"))?;
            assert!(toml_raw.contains("vesper"));
            assert!(toml_raw.contains("Cursor"));
            assert!(toml_raw.contains("supervised"));
            assert!(toml_raw.contains("Local Python ACP"));
            assert!(!toml_raw.contains("secret-token-never-in-toml"));

            // Create custom global agent -> defaults to memory_scope = Project & writes agents/perf.toml
            let created = store.create_global_agent(CreateGlobalAgentRequest {
                handle: "perf".into(),
                name: "性能优化专家".into(),
                engine: EngineId::Claude,
                role: "追踪内存与延迟瓶颈".into(),
                instructions: "用 flamegraph 与基准测试验证所有优化".into(),
                auto_trigger: None,
                skills: vec![],
                global_memory_enabled: false,
                memory_scope: MemoryScope::default(),
                memory_projects: MemoryProjects::default(),
            })?;
            assert_eq!(created.handle, "@perf");
            assert_eq!(created.memory_scope, MemoryScope::Project);
            assert!(!created.global_memory_enabled);
            assert!(data_dir.join("agents/perf.toml").exists());

            // Create thread + atomic updates + resolve product decision
            let mut thread = store.create_thread(CreateThreadRequest {
                id: Some("t-persist".into()),
                slug: "persist-check".into(),
                repo: "global".into(),
                ..Default::default()
            })?;
            assert_eq!(thread.tests_log, "尚未开工。");
            thread.project_state = "decision".into();
            thread.ambient = "amber".into();
            thread.stream.push(StreamItem::ProductDecision {
                id: "dec-1".into(),
                title: "Confirm protocol?".into(),
                options: vec![
                    DecisionOption {
                        id: "opt-a".into(),
                        label: "Option A".into(),
                        primary: Some(true),
                    },
                ],
                resolved: None,
            });
            store.save_thread(&thread)?;

            store.append_stream_item(
                &thread.id,
                StreamItem::User {
                    id: "u-1".into(),
                    time: "12:00".into(),
                    text: "hello persistence".into(),
                    mention: Some("@perf".into()),
                    attachments: Vec::new(),
                },
            )?;
            store.publish_artifact(
                &thread.id,
                LivingArtifact {
                    id: "art-p1".into(),
                    title: "Bench".into(),
                    kind: "doc".into(),
                    badge: "MD".into(),
                    version: "v1".into(),
                    source: "# Benchmark".into(),
                },
            )?;
            store.post_swarm_board(
                &thread.id,
                SwarmBoardPost {
                    id: "sb-p1".into(),
                    from: "@perf".into(),
                    engine: EngineId::Claude,
                    time: "12:01".into(),
                    text: "ready".into(),
                },
            )?;
            store.upsert_worker(
                &thread.id,
                WorkerNode {
                    id: "W-1".into(),
                    stage: 2,
                    group: "perf".into(),
                    slug: "bench".into(),
                    engine: EngineId::Claude,
                    branch: "wt/bench".into(),
                    worktree_path: None,
                    status: WorkerStatus::Gate,
                    elapsed: "10s".into(),
                    deps: vec![],
                    add: 12,
                    del: 3,
                },
            )?;
            store.add_inline_note(
                &thread.id,
                InlineNote {
                    id: "".into(),
                    file_idx: 0,
                    line: 42,
                    author: "You".into(),
                    text: "avoid clone".into(),
                    dispatched: false,
                },
            )?;
            assert_eq!(store.mark_notes_dispatched(&thread.id)?, 1);
            assert_eq!(store.mark_notes_dispatched(&thread.id)?, 0);

            let resolved = store
                .resolve_decision("t-persist", "dec-1", "Option A")?
                .expect("t-persist exists");
            assert_eq!(resolved.project_state, "ready");
            assert_eq!(resolved.ambient, "emerald");

            // Toggle extension install
            let ext = store.toggle_extension_install("swarm-orchestrator", false)?;
            assert!(!ext.installed);
        }

        // Externally drop a hand-written TOML agent and edit config.toml before restart
        std::fs::write(
            data_dir.join("agents/qa.toml"),
            r#"
handle = "@qa"
name = "端到端测试官"
engine = "GEMINI"
role = "编写边界回归测试"
instructions = "覆盖异常路径与并发边界"
skills = []
global_memory_enabled = true
"#,
        )?;
        let cfg_text = std::fs::read_to_string(data_dir.join("config.toml"))?;
        std::fs::write(
            data_dir.join("config.toml"),
            cfg_text.replace("vesper", "flexoki"),
        )?;

        // 2. Reopen store and verify everything persisted & synced bidirectionally
        {
            let store = Store::open_in_dir(data_dir.clone())?;
            let settings = store.get_settings()?;
            assert_eq!(settings.theme, ThemeId::Flexoki);
            assert_eq!(settings.default_editor, "Cursor");
            assert_eq!(settings.permission_mode, PermissionMode::Supervised);
            assert!(!settings.auto_internal_align);
            assert!(!settings.auto_check_updates);
            assert!(settings.auto_install_updates);
            assert_eq!(settings.update_gitea_url, "https://git.internal.example");
            assert_eq!(settings.update_gitea_repo, "team/keel");
            assert_eq!(
                settings.update_gitea_token.as_deref(),
                Some("secret-token-never-in-toml")
            );
            assert!(settings.update_include_prerelease);
            assert_eq!(
                settings.push_webhook_url.as_deref(),
                Some("https://api.day.app/demo-device-key")
            );
            let cdx_ov = settings.acp_overrides.get("CDX").expect("CDX override");
            assert_eq!(
                cdx_ov.env.get("OPENAI_BASE_URL").map(String::as_str),
                Some("https://api.example.com/v1")
            );
            assert_eq!(settings.custom_acp_agents.len(), 1);
            assert_eq!(settings.custom_acp_agents[0].name, "Local Python ACP");

            let qa = store
                .get_global_agent_by_handle("qa")?
                .expect("qa.toml should be imported on startup");
            assert_eq!(qa.handle, "@qa");
            assert_eq!(qa.engine, EngineId::Gemini);

            let perf = store
                .get_global_agent_by_handle("@perf")?
                .expect("@perf persisted");
            assert_eq!(perf.name, "性能优化专家");

            // Update & delete @perf removes agents/perf.toml
            let perf_upd = store.update_global_agent(UpdateGlobalAgentRequest {
                id: perf.id.clone(),
                name: Some("极致性能专家".into()),
                engine: None,
                role: None,
                instructions: None,
                auto_trigger: None,
                clear_auto_trigger: Some(true),
                skills: None,
                global_memory_enabled: None,
                memory_scope: Some(MemoryScope::Global),
                memory_projects: Some(MemoryProjects::Repos(vec!["keel-core".into()])),
            })?;
            assert_eq!(perf_upd.name, "极致性能专家");
            assert_eq!(perf_upd.auto_trigger, None);
            assert_eq!(perf_upd.memory_scope, MemoryScope::Global);
            assert!(perf_upd.global_memory_enabled);
            assert_eq!(
                perf_upd.memory_projects,
                MemoryProjects::Repos(vec!["keel-core".into()])
            );
            let perf_toml = std::fs::read_to_string(data_dir.join("agents/perf.toml"))?;
            assert!(perf_toml.contains("memory_scope = \"global\""));
            assert!(perf_toml.contains("keel-core"));

            store.delete_global_agent(&perf.id)?;
            assert!(!data_dir.join("agents/perf.toml").exists());
            assert!(store.get_global_agent_by_handle("@perf")?.is_none());

            let thread = store
                .get_thread("t-persist")?
                .expect("t-persist should survive restart");
            assert_eq!(thread.stream.len(), 2);
            assert_eq!(thread.artifacts.len(), 1);
            assert_eq!(thread.swarm_board.len(), 1);
            assert_eq!(thread.workers.len(), 1);
            assert_eq!(thread.notes.len(), 1);
            assert!(thread.notes[0].dispatched);
        }

        Ok(())
    }

    #[test]
    fn test_three_tier_cross_project_memory_and_fts5_search() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().join(".keel"))?;

        // Explicitly register repos, agents & memories for this test (fresh store has zero fake seeds)
        store.add_repo("keel-core".into(), tmp.path().join("keel-core").display().to_string())?;
        store.add_repo("agy-sdk".into(), tmp.path().join("agy-sdk").display().to_string())?;
        store.add_repo("keel-docs".into(), tmp.path().join("keel-docs").display().to_string())?;
        store.set_repo_firewall("keel-docs", true)?;

        store.create_global_agent(CreateGlobalAgentRequest {
            handle: "reviewer".into(),
            name: "代码审查专家".into(),
            engine: EngineId::Claude,
            role: "代码审查".into(),
            instructions: "审查代码质量".into(),
            auto_trigger: None,
            skills: vec![],
            global_memory_enabled: true,
            memory_scope: MemoryScope::Global,
            memory_projects: MemoryProjects::all(),
        })?;
        store.create_global_agent(CreateGlobalAgentRequest {
            handle: "architect".into(),
            name: "架构顾问".into(),
            engine: EngineId::Agy,
            role: "架构设计".into(),
            instructions: "设计清晰边界".into(),
            auto_trigger: None,
            skills: vec![],
            global_memory_enabled: true,
            memory_scope: MemoryScope::Global,
            memory_projects: MemoryProjects::all(),
        })?;
        store.create_global_agent(CreateGlobalAgentRequest {
            handle: "security".into(),
            name: "安全审计专家".into(),
            engine: EngineId::Cdx,
            role: "安全审计".into(),
            instructions: "检查安全风险".into(),
            auto_trigger: None,
            skills: vec![],
            global_memory_enabled: true,
            memory_scope: MemoryScope::Global,
            memory_projects: MemoryProjects::all(),
        })?;

        store.upsert_memory(&MemoryUpsertRequest {
            id: Some("m1".into()),
            agent_id: Some("agent-reviewer".into()),
            tier: MemoryTier::L2,
            scope: "keel-core 与 agy-sdk".into(),
            text: "AcpRouter 断连事件 SessionClosed 已携带 worktree_id，SDK 端解析需保持向后兼容".into(),
            tags: vec!["acp".into(), "protocol".into()],
            source_repo: Some("keel-core".into()),
            target_repo: Some("agy-sdk".into()),
            enabled: Some(true),
        })?;
        store.upsert_memory(&MemoryUpsertRequest {
            id: Some("m2".into()),
            agent_id: Some("agent-reviewer".into()),
            tier: MemoryTier::L1,
            scope: "全局偏好".into(),
            text: "所有 Rust 异步上下文禁用 std::sync::Mutex，一律使用 tokio::sync::RwLock".into(),
            tags: vec!["rust".into(), "async".into()],
            source_repo: None,
            target_repo: None,
            enabled: Some(true),
        })?;
        store.upsert_memory(&MemoryUpsertRequest {
            id: Some("m3".into()),
            agent_id: Some("agent-reviewer".into()),
            tier: MemoryTier::L3,
            scope: "keel-core".into(),
            text: "codex-acp 优先探测本地二进制".into(),
            tags: vec!["codex".into(), "acp".into()],
            source_repo: Some("keel-core".into()),
            target_repo: None,
            enabled: Some(true),
        })?;
        store.upsert_memory(&MemoryUpsertRequest {
            id: Some("m8".into()),
            agent_id: Some("agent-security".into()),
            tier: MemoryTier::L2,
            scope: "keel-core 与 agy-sdk".into(),
            text: "Webhook 验签统一升级 Ed25519，禁止明文日志打印任何 Token".into(),
            tags: vec!["security".into(), "ed25519".into()],
            source_repo: Some("keel-core".into()),
            target_repo: Some("agy-sdk".into()),
            enabled: Some(true),
        })?;

        // Verify L1 query
        let l1 = store.query_memories(&MemoryQueryRequest {
            tier: Some(MemoryTier::L1),
            ..Default::default()
        })?;
        assert_eq!(l1.len(), 1);

        // English FTS5 search with special chars (::, quotes, FTS keywords)
        let rwlock_hits = store.query_memories(&MemoryQueryRequest {
            query: Some("tokio::sync::RwLock".into()),
            ..Default::default()
        })?;
        assert!(rwlock_hits.iter().any(|m| m.id == "m2"));

        // Special character injection safety (must never fail FTS5 parser)
        let weird_hits = store.query_memories(&MemoryQueryRequest {
            query: Some(r#"foo "bar" OR (NOT *) : ---"#.into()),
            ..Default::default()
        })?;
        assert!(weird_hits.is_empty());

        let punct_only = store.query_memories(&MemoryQueryRequest {
            query: Some("*** -> :::".into()),
            ..Default::default()
        })?;
        assert!(punct_only.is_empty());

        // Chinese substring recall (unicode61 FTS5 + LIKE hybrid)
        let cn_hits = store.query_memories(&MemoryQueryRequest {
            query: Some("上下文".into()),
            ..Default::default()
        })?;
        assert!(
            cn_hits.iter().any(|m| m.id == "m2"),
            "CJK substring '上下文' must match m2"
        );

        let mixed_hits = store.query_memories(&MemoryQueryRequest {
            query: Some("Ed25519 验签".into()),
            ..Default::default()
        })?;
        assert!(mixed_hits.iter().any(|m| m.id == "m8"));

        // Cross-project repo scoping check for @reviewer
        let agy_cross = store.query_memories(&MemoryQueryRequest {
            agent_id: Some("@reviewer".into()),
            repo: Some("agy-sdk".into()),
            include_cross_project: Some(true),
            ..Default::default()
        })?;
        let agy_ids: Vec<&str> = agy_cross.iter().map(|m| m.id.as_str()).collect();
        assert!(agy_ids.contains(&"m1"), "L2 targeting agy-sdk should match");
        assert!(agy_ids.contains(&"m2"), "L1 global should match");
        assert!(
            !agy_ids.contains(&"m3"),
            "L3 local to keel-core must NOT leak into agy-sdk"
        );

        let local_only = store.query_memories(&MemoryQueryRequest {
            agent_id: Some("agent-reviewer".into()),
            repo: Some("keel-core".into()),
            include_cross_project: Some(false),
            ..Default::default()
        })?;
        assert_eq!(local_only.len(), 1);
        assert_eq!(local_only[0].id, "m3");

        // Upsert (create + edit), toggle off/on, and delete
        let created = store.upsert_memory(&MemoryUpsertRequest {
            id: None,
            agent_id: Some("agent-architect".into()),
            tier: MemoryTier::L2,
            scope: "keel-core → billing-svc".into(),
            text: "所有支付回调均采用幂等键 idempotency_key 防止重复入账".into(),
            tags: vec!["payments".into(), "idempotency".into()],
            source_repo: Some("keel-core".into()),
            target_repo: Some("billing-svc".into()),
            enabled: Some(true),
        })?;
        assert!(created.enabled);

        let found_cn = store.query_memories(&MemoryQueryRequest {
            query: Some("重复入账".into()),
            ..Default::default()
        })?;
        assert!(found_cn.iter().any(|m| m.id == created.id));

        // Update existing memory text -> FTS5 trigger must sync index
        let edited = store.upsert_memory(&MemoryUpsertRequest {
            id: Some(created.id.clone()),
            agent_id: created.agent_id.clone(),
            tier: MemoryTier::L2,
            scope: created.scope.clone(),
            text: "支付回调改用 SnowflakeId 幂等键去重".into(),
            tags: vec!["snowflake".into()],
            source_repo: created.source_repo.clone(),
            target_repo: created.target_repo.clone(),
            enabled: Some(true),
        })?;
        let found_updated = store.query_memories(&MemoryQueryRequest {
            query: Some("SnowflakeId".into()),
            ..Default::default()
        })?;
        assert!(found_updated.iter().any(|m| m.id == edited.id));

        // Toggle off -> excluded from query_memories, still visible on agent.memory_items
        let disabled = store.toggle_memory(&edited.id, false)?;
        assert!(!disabled.enabled);
        let after_disable = store.query_memories(&MemoryQueryRequest {
            query: Some("SnowflakeId".into()),
            ..Default::default()
        })?;
        assert!(after_disable.is_empty());
        let arch = store
            .get_global_agent_by_handle("@architect")?
            .expect("architect exists");
        assert!(arch
            .memory_items
            .iter()
            .any(|m| m.id == edited.id && !m.enabled));

        // Toggle back on -> visible again
        store.toggle_memory(&edited.id, true)?;
        let after_enable = store.query_memories(&MemoryQueryRequest {
            query: Some("SnowflakeId".into()),
            ..Default::default()
        })?;
        assert_eq!(after_enable.len(), 1);

        // Delete -> gone from table and FTS5 index
        store.delete_memory(&edited.id)?;
        let after_delete = store.query_memories(&MemoryQueryRequest {
            query: Some("SnowflakeId".into()),
            ..Default::default()
        })?;
        assert!(after_delete.is_empty());

        // Mixed Chinese + English natural-language prompt fallback recalls m2 via BM25 OR
        let prompt_hits = store.query_memories(&MemoryQueryRequest {
            query: Some("帮我检查一下tokio的RwLock有没有并发阻塞风险".into()),
            ..Default::default()
        })?;
        assert!(
            prompt_hits.iter().any(|m| m.id == "m2"),
            "mixed CJK+English natural language prompt should recall m2"
        );

        // Project memory firewall: keel-docs has firewall=true;
        let docs_secret = store.upsert_memory(&MemoryUpsertRequest {
            id: None,
            agent_id: Some("agent-reviewer".into()),
            tier: MemoryTier::L2,
            scope: "keel-docs 与 keel-core".into(),
            text: "机密文档代号 FIREWALL_SECRET_999 不可泄露到外部仓库".into(),
            tags: vec!["docs".into()],
            source_repo: Some("keel-docs".into()),
            target_repo: Some("keel-core".into()),
            enabled: Some(true),
        })?;
        let leaked = store.query_memories(&MemoryQueryRequest {
            query: Some("FIREWALL_SECRET_999".into()),
            repo: Some("keel-core".into()),
            include_cross_project: Some(true),
            ..Default::default()
        })?;
        assert!(leaked.is_empty());
        let local_docs = store.query_memories(&MemoryQueryRequest {
            query: Some("FIREWALL_SECRET_999".into()),
            repo: Some("keel-docs".into()),
            include_cross_project: Some(true),
            ..Default::default()
        })?;
        assert!(local_docs.iter().any(|m| m.id == docs_secret.id));

        let docs_l3 = store.upsert_memory(&MemoryUpsertRequest {
            id: None,
            agent_id: Some("agent-reviewer".into()),
            tier: MemoryTier::L3,
            scope: "keel-docs".into(),
            text: "隔离文档本地私有规则 DOCS_PRIVATE_L3_777".into(),
            tags: vec!["docs".into()],
            source_repo: Some("keel-docs".into()),
            target_repo: None,
            enabled: Some(true),
        })?;
        assert!(store
            .query_memories(&MemoryQueryRequest {
                query: Some("DOCS_PRIVATE_L3_777".into()),
                repo: None,
                include_cross_project: Some(true),
                ..Default::default()
            })?
            .is_empty());
        assert!(store
            .query_memories(&MemoryQueryRequest {
                query: Some("DOCS_PRIVATE_L3_777".into()),
                repo: Some("global".into()),
                include_cross_project: Some(true),
                ..Default::default()
            })?
            .is_empty());
        let ok_inside_docs = store.query_memories(&MemoryQueryRequest {
            query: Some("DOCS_PRIVATE_L3_777".into()),
            repo: Some("keel-docs".into()),
            include_cross_project: Some(false),
            ..Default::default()
        })?;
        assert!(ok_inside_docs.iter().any(|m| m.id == docs_l3.id));

        let _docs_target = store.upsert_memory(&MemoryUpsertRequest {
            id: None,
            agent_id: Some("agent-reviewer".into()),
            tier: MemoryTier::L2,
            scope: "keel-core 与 keel-docs".into(),
            text: "反向指向隔离项目的秘密 TARGET_FW_SECRET_888".into(),
            tags: vec!["docs".into()],
            source_repo: Some("keel-core".into()),
            target_repo: Some("keel-docs".into()),
            enabled: Some(true),
        })?;
        assert!(store
            .query_memories(&MemoryQueryRequest {
                query: Some("TARGET_FW_SECRET_888".into()),
                repo: Some("keel-core".into()),
                include_cross_project: Some(true),
                ..Default::default()
            })?
            .is_empty());
        assert!(store
            .query_memories(&MemoryQueryRequest {
                query: Some("TARGET_FW_SECRET_888".into()),
                repo: None,
                include_cross_project: Some(true),
                ..Default::default()
            })?
            .is_empty());

        let _scope_only_fw = store.upsert_memory(&MemoryUpsertRequest {
            id: None,
            agent_id: Some("agent-reviewer".into()),
            tier: MemoryTier::L2,
            scope: "keel-docs 与 agy-sdk".into(),
            text: "仅在 scope 提及隔离项目 SCOPE_ONLY_FW_555".into(),
            tags: vec!["docs".into()],
            source_repo: None,
            target_repo: None,
            enabled: Some(true),
        })?;
        assert!(store
            .query_memories(&MemoryQueryRequest {
                query: Some("SCOPE_ONLY_FW_555".into()),
                repo: Some("agy-sdk".into()),
                include_cross_project: Some(true),
                ..Default::default()
            })?
            .is_empty());

        Ok(())
    }

    #[test]
    fn test_wal_pragmas_repo_thread_crud_and_external_agent_toml_preserves_memories() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");

        {
            let store = Store::open_in_dir(data_dir.clone())?;

            // Create @reviewer explicitly (fresh store has zero pre-seeded bots/agents)
            store.create_global_agent(CreateGlobalAgentRequest {
                handle: "reviewer".into(),
                name: "代码审查专家".into(),
                engine: EngineId::Claude,
                role: "代码审查".into(),
                instructions: "只读审查当前 Diff".into(),
                auto_trigger: None,
                skills: vec![],
                global_memory_enabled: true,
                memory_scope: MemoryScope::Global,
                memory_projects: MemoryProjects::all(),
            })?;

            // Add 2 explicit memories to @reviewer so we verify they survive external TOML edits
            store.upsert_memory(&MemoryUpsertRequest {
                id: Some("rev-m1".into()),
                agent_id: Some("agent-reviewer".into()),
                tier: MemoryTier::L1,
                scope: "全局偏好".into(),
                text: "避免跨 await 持锁".into(),
                tags: vec!["rust".into()],
                source_repo: None,
                target_repo: None,
                enabled: Some(true),
            })?;
            store.upsert_memory(&MemoryUpsertRequest {
                id: Some("rev-m2".into()),
                agent_id: Some("agent-reviewer".into()),
                tier: MemoryTier::L3,
                scope: "my-app".into(),
                text: "优先使用结构化错误类型".into(),
                tags: vec!["errors".into()],
                source_repo: Some("my-app".into()),
                target_repo: None,
                enabled: Some(true),
            })?;

            // Verify WAL mode and foreign_keys pragma are enabled
            {
                let conn = store.lock_conn()?;
                let journal_mode: String =
                    conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
                let fk_enabled: i64 =
                    conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
                assert_eq!(journal_mode.to_lowercase(), "wal");
                assert_eq!(fk_enabled, 1);
            }

            // Repo add, upsert & remove
            let r1 = store.add_repo("My App".into(), tmp.path().display().to_string())?;
            assert_eq!(r1.id, "my-app");
            assert!(store.list_repos()?.iter().any(|r| r.id == "my-app"));
            store.remove_repo("my-app")?;
            assert!(!store.list_repos()?.iter().any(|r| r.id == "my-app"));

            // Thread save_thread, upsert_worker update, delete_thread
            let mut t = store.create_thread(CreateThreadRequest {
                id: Some("t-crud".into()),
                slug: "crud".into(),
                repo: "global".into(),
                ..Default::default()
            })?;
            t.pr_number = Some(99);
            t.pr_url = Some("https://github.com/acme/keel/pull/99".into());
            t.branch_name = Some("wt/crud".into());
            store.save_thread(&t)?;

            store.upsert_worker(
                "t-crud",
                WorkerNode {
                    id: "W1".into(),
                    stage: 2,
                    group: "core".into(),
                    slug: "impl".into(),
                    engine: EngineId::Agy,
                    branch: "wt/crud".into(),
                    worktree_path: None,
                    status: WorkerStatus::Run,
                    elapsed: "5s".into(),
                    deps: vec![],
                    add: 10,
                    del: 2,
                },
            )?;
            store.upsert_worker(
                "t-crud",
                WorkerNode {
                    id: "W1".into(),
                    stage: 2,
                    group: "core".into(),
                    slug: "impl".into(),
                    engine: EngineId::Agy,
                    branch: "wt/crud".into(),
                    worktree_path: None,
                    status: WorkerStatus::Done,
                    elapsed: "15s".into(),
                    deps: vec![],
                    add: 25,
                    del: 4,
                },
            )?;

            let loaded = store.get_thread("t-crud")?.expect("t-crud exists");
            assert_eq!(loaded.pr_number, Some(99));
            assert_eq!(loaded.workers.len(), 1);
            assert_eq!(loaded.workers[0].status, WorkerStatus::Done);
            assert_eq!(loaded.workers[0].add, 25);

            store.delete_thread("t-crud")?;
            assert!(store.get_thread("t-crud")?.is_none());
        }

        // Externally edit reviewer.toml -> on reopen, name updates AND memories stay intact!
        let reviewer_toml = data_dir.join("agents/reviewer.toml");
        let raw = std::fs::read_to_string(&reviewer_toml)?;
        std::fs::write(
            &reviewer_toml,
            raw.replace("代码审查专家", "首席代码审查官"),
        )?;

        {
            let store = Store::open_in_dir(data_dir)?;
            let reviewer = store
                .get_global_agent_by_handle("@reviewer")?
                .expect("@reviewer exists");
            assert_eq!(reviewer.name, "首席代码审查官");
            assert_eq!(
                reviewer.memory_items.len(),
                2,
                "existing memories must survive external TOML edit"
            );
        }

        Ok(())
    }

    #[test]
    fn test_legacy_sqlite_schema_migration_adds_firewall_and_memory_scope() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        std::fs::create_dir_all(&data_dir)?;

        // Simulate a pre-firewall, pre-memory_scope database
        {
            let conn = Connection::open(data_dir.join("keel.db"))?;
            conn.execute_batch(
                r#"
                CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                INSERT INTO meta VALUES ('seeded', '1');
                CREATE TABLE repos (
                    id TEXT PRIMARY KEY,
                    short TEXT NOT NULL,
                    name TEXT NOT NULL,
                    path TEXT NOT NULL,
                    accent TEXT NOT NULL,
                    default_branch TEXT,
                    sort_order INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL
                );
                INSERT INTO repos VALUES ('legacy-repo', 'L', 'legacy-repo', '/tmp/legacy', 'var(--accent-ink)', 'main', 0, '2026-01-01T00:00:00Z');
                CREATE TABLE global_agents (
                    id TEXT PRIMARY KEY,
                    handle TEXT NOT NULL UNIQUE,
                    name TEXT NOT NULL,
                    engine TEXT NOT NULL,
                    role TEXT NOT NULL,
                    instructions TEXT NOT NULL,
                    auto_trigger TEXT,
                    skills_json TEXT NOT NULL DEFAULT '[]',
                    global_memory_enabled INTEGER NOT NULL DEFAULT 1,
                    sort_order INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                INSERT INTO global_agents VALUES (
                    'agent-legacy', '@legacy', 'Legacy', 'AGY', 'role', 'inst', NULL, '[]', 1, 0,
                    '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'
                );
                "#,
            )?;
        }

        let store = Store::open_in_dir(data_dir)?;
        let repos = store.list_repos()?;
        assert_eq!(repos.len(), 1);
        assert!(!repos[0].firewall);
        let updated = store.set_repo_firewall("legacy-repo", true)?;
        assert!(updated.firewall);

        let agent = store
            .get_global_agent_by_handle("@legacy")?
            .expect("legacy agent migrated");
        assert_eq!(agent.memory_scope, MemoryScope::Global);
        assert_eq!(agent.memory_projects, MemoryProjects::all());
        assert!(agent.global_memory_enabled);

        Ok(())
    }

    #[test]
    fn test_legacy_threads_migration_and_delegation_lineage_persistence() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        std::fs::create_dir_all(&data_dir)?;

        // Simulate a legacy DB whose `threads` table lacks all 8 orchestration v2 lineage columns
        {
            let conn = Connection::open(data_dir.join("keel.db"))?;
            conn.execute_batch(
                r#"
                CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                INSERT INTO meta VALUES ('seeded', '1');
                CREATE TABLE threads (
                    id TEXT PRIMARY KEY,
                    slug TEXT NOT NULL,
                    repo TEXT NOT NULL,
                    project_state TEXT NOT NULL,
                    ambient TEXT NOT NULL,
                    selected_worker_id TEXT NOT NULL DEFAULT '',
                    active_file_idx INTEGER NOT NULL DEFAULT 0,
                    pr_number INTEGER,
                    pr_url TEXT,
                    worktree_path TEXT,
                    branch_name TEXT,
                    tests_label TEXT NOT NULL DEFAULT '—',
                    tests_log TEXT NOT NULL DEFAULT '',
                    swarm_goal TEXT,
                    swarm_board_json TEXT NOT NULL DEFAULT '[]',
                    swarm_snapshots_json TEXT NOT NULL DEFAULT '[]',
                    artifacts_json TEXT NOT NULL DEFAULT '[]',
                    workers_json TEXT NOT NULL DEFAULT '[]',
                    pty_mounted_json TEXT NOT NULL DEFAULT '{}',
                    pty_logs_json TEXT NOT NULL DEFAULT '{}',
                    files_json TEXT NOT NULL DEFAULT '[]',
                    notes_json TEXT NOT NULL DEFAULT '[]',
                    stream_json TEXT NOT NULL DEFAULT '[]',
                    sort_order INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                INSERT INTO threads (
                    id, slug, repo, project_state, ambient, sort_order, created_at, updated_at
                ) VALUES (
                    'legacy-parent', 'legacy-chat', 'global', 'chat', 'emerald', 0,
                    '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'
                );
                "#,
            )?;
        }

        // 1. Open migrated store and verify legacy row survives untouched
        {
            let store = Store::open_in_dir(data_dir.clone())?;
            let mut parent = store
                .get_thread("legacy-parent")?
                .expect("legacy parent thread preserved");
            assert!(parent.parent_thread_id.is_none());
            assert!(parent.delegated_status.is_none());
            assert!(parent.pending_question.is_none());

            // 2. Persist a DelegationCard on parent and a delegated child thread with all lineage fields
            let card = StreamItem::DelegationCard {
                id: "del-sub-1234".to_string(),
                child_thread_id: "sub-1234".to_string(),
                role: "后端实现".to_string(),
                slug: "backend-api".to_string(),
                engine: EngineId::Claude,
                model: Some("claude-sonnet-5-5".to_string()),
                effort: Some("high".to_string()),
                isolation: "worktree".to_string(),
                branch: Some("keel/backend-api-1234".to_string()),
                worktree_path: Some("/tmp/wt/backend-api".to_string()),
                repo_id: None,
                repo_name: None,
                node_name: None,
                status: "waiting_reply".to_string(),
                summary: "Need schema decision".to_string(),
                question: Some("Use WAL or rollback journal?".to_string()),
                question_id: Some("q-99".to_string()),
                elapsed: Some("4s".to_string()),
                add: 42,
                del: 7,
                time: "14:20".to_string(),
            };

            // Verify exact camelCase JSON contract for StreamItem::DelegationCard
            let card_json = serde_json::to_value(&card)?;
            assert_eq!(card_json["type"], "delegation_card");
            assert_eq!(card_json["childThreadId"], "sub-1234");
            assert_eq!(card_json["worktreePath"], "/tmp/wt/backend-api");
            assert_eq!(card_json["questionId"], "q-99");
            assert_eq!(card_json["add"], 42);
            assert_eq!(card_json["del"], 7);

            parent.stream.push(card);
            store.save_thread(&parent)?;

            let child = ProjectRun {
                id: "sub-1234".to_string(),
                slug: "backend-api".to_string(),
                title_source: None,
                repo: "global".to_string(),
                project_state: "decision".to_string(),
                ambient: "amber".to_string(),
                selected_worker_id: String::new(),
                active_file_idx: 0,
                pr_number: None,
                pr_url: None,
                worktree_path: Some("/tmp/wt/backend-api".to_string()),
                branch_name: Some("keel/backend-api-1234".to_string()),
                acp_session_id: Some("acp-sid-child".to_string()),
                acp_engine: Some(EngineId::Claude),
                parent_thread_id: Some("legacy-parent".to_string()),
                thread_source: Some("subagent".to_string()),
                delegated_role: Some("后端实现".to_string()),
                delegated_status: Some("waiting_reply".to_string()),
                delegated_engine: Some(EngineId::Claude),
                delegated_model: Some("claude-sonnet-5-5".to_string()),
                delegated_effort: Some("high".to_string()),
                delegated_agent_handle: Some("@reviewer".to_string()),
                linked_todo_id: None,
                linked_todo_seq: None,
                pending_question: Some(crate::types::PendingDelegationQuestion {
                    id: "q-99".to_string(),
                    from_slug: "backend-api".to_string(),
                    question: "Use WAL or rollback journal?".to_string(),
                    options: vec!["WAL".to_string(), "Journal".to_string()],
                    created_at: "2026-12-10T06:00:00Z".to_string(),
                }),
                tests_label: "等待回复".to_string(),
                tests_log: String::new(),
                swarm_goal: None,
                swarm_board: vec![],
                swarm_snapshots: vec![],
                artifacts: vec![],
                workers: vec![],
                pty_mounted: HashMap::new(),
                pty_logs: HashMap::new(),
                files: vec![],
                notes: vec![],
                stream: vec![],
            };

            // Verify exact camelCase JSON contract for ProjectRun lineage fields
            let child_json = serde_json::to_value(&child)?;
            assert_eq!(child_json["parentThreadId"], "legacy-parent");
            assert_eq!(child_json["threadSource"], "subagent");
            assert_eq!(child_json["delegatedRole"], "后端实现");
            assert_eq!(child_json["delegatedStatus"], "waiting_reply");
            assert_eq!(child_json["delegatedEngine"], "CLAUDE");
            assert_eq!(child_json["delegatedModel"], "claude-sonnet-5-5");
            assert_eq!(child_json["delegatedEffort"], "high");
            assert_eq!(child_json["pendingQuestion"]["fromSlug"], "backend-api");
            assert_eq!(
                child_json["pendingQuestion"]["createdAt"],
                "2026-12-10T06:00:00Z"
            );

            store.save_thread(&child)?;
        }

        // 3. Reopen across restart and verify round-trip + list_child_threads + clearing pending_question
        {
            let store = Store::open_in_dir(data_dir)?;
            let children = store.list_child_threads("legacy-parent")?;
            assert_eq!(children.len(), 1);
            let mut loaded_child = children[0].clone();
            assert_eq!(loaded_child.id, "sub-1234");
            assert_eq!(
                loaded_child.parent_thread_id.as_deref(),
                Some("legacy-parent")
            );
            assert_eq!(loaded_child.thread_source.as_deref(), Some("subagent"));
            assert_eq!(loaded_child.delegated_role.as_deref(), Some("后端实现"));
            assert_eq!(
                loaded_child.delegated_status.as_deref(),
                Some("waiting_reply")
            );
            assert_eq!(loaded_child.delegated_engine, Some(EngineId::Claude));
            assert_eq!(
                loaded_child.delegated_model.as_deref(),
                Some("claude-sonnet-5-5")
            );
            assert_eq!(loaded_child.delegated_effort.as_deref(), Some("high"));
            let pq = loaded_child
                .pending_question
                .as_ref()
                .expect("pending_question round-tripped");
            assert_eq!(pq.id, "q-99");
            assert_eq!(pq.options, vec!["WAL", "Journal"]);

            let loaded_parent = store.get_thread("legacy-parent")?.unwrap();
            assert_eq!(loaded_parent.stream.len(), 1);
            match &loaded_parent.stream[0] {
                StreamItem::DelegationCard {
                    child_thread_id,
                    status,
                    question_id,
                    add,
                    ..
                } => {
                    assert_eq!(child_thread_id, "sub-1234");
                    assert_eq!(status, "waiting_reply");
                    assert_eq!(question_id.as_deref(), Some("q-99"));
                    assert_eq!(*add, 42);
                }
                other => panic!("expected DelegationCard, got {other:?}"),
            }

            // Clearing pending_question must clear the SQLite column to NULL
            loaded_child.pending_question = None;
            loaded_child.delegated_status = Some("done".to_string());
            store.save_thread(&loaded_child)?;
            let reloaded = store.get_thread("sub-1234")?.unwrap();
            assert!(reloaded.pending_question.is_none());
            assert_eq!(reloaded.delegated_status.as_deref(), Some("done"));
        }

        Ok(())
    }

    #[test]
    fn test_list_threads_filters_internal_swarm_and_side_session_keys() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().join(".keel"))?;

        store.create_thread(CreateThreadRequest {
            id: Some("chat-user-1".into()),
            slug: "normal-chat".into(),
            repo: "global".into(),
            ..Default::default()
        })?;
        // Simulate legacy leaked internal rows in SQLite
        store.create_thread(CreateThreadRequest {
            id: Some("chat-user-1::swarm::core-impl".into()),
            slug: "leaked-swarm".into(),
            repo: "global".into(),
            ..Default::default()
        })?;
        store.create_thread(CreateThreadRequest {
            id: Some("side:chat-user-1".into()),
            slug: "leaked-side".into(),
            repo: "global".into(),
            ..Default::default()
        })?;

        let listed = store.list_threads()?;
        let ids: Vec<&str> = listed.iter().map(|t| t.id.as_str()).collect();
        assert!(ids.contains(&"chat-user-1"), "ids={ids:?}");
        assert!(
            !ids.iter()
                .any(|id| id.contains("::swarm::") || id.starts_with("side:")),
            "internal session keys must never leak into list_threads: {ids:?}"
        );

        // Direct get_thread lookup still resolves internal rows when explicitly addressed
        assert!(store.get_thread("chat-user-1::swarm::core-impl")?.is_some());
        assert!(store.get_thread("side:chat-user-1")?.is_some());
        Ok(())
    }

    #[test]
    fn test_prune_unmodified_legacy_default_agents_only_removes_untouched_seeds() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");

        // First open creates schema & marks migration done; then we simulate a pre-0.4.2 DB state
        // by deleting the migration flag and inserting the 3 old default-seeded agents.
        {
            let store = Store::open_in_dir(data_dir.clone())?;
            let conn = store.lock_conn()?;
            conn.execute(
                "DELETE FROM meta WHERE key = 'pruned_default_seeded_agents_v1'",
                [],
            )?;
            let now = "2026-01-01T00:00:00Z";
            // 1. Untouched @reviewer -> MUST be pruned (including unmodified reviewer.toml)
            conn.execute(
                r#"INSERT INTO global_agents
                    (id, handle, name, engine, role, instructions, auto_trigger, skills_json,
                     global_memory_enabled, memory_scope, memory_projects_json, sort_order, created_at, updated_at)
                   VALUES (?1, ?2, ?3, 'CLAUDE', '审查', ?4, NULL, '[]', 1, 'global', '"all"', 0, ?5, ?5)"#,
                params![
                    "agent-reviewer",
                    "@reviewer",
                    "代码审查专家",
                    "只读审查当前 Diff 或指定文件，优先指出逻辑缺陷、并发/资源泄漏与测试缺口，避免无意义风格挑刺。",
                    now,
                ],
            )?;
            // 2. Modified @architect (custom name) -> MUST be preserved
            conn.execute(
                r#"INSERT INTO global_agents
                    (id, handle, name, engine, role, instructions, auto_trigger, skills_json,
                     global_memory_enabled, memory_scope, memory_projects_json, sort_order, created_at, updated_at)
                   VALUES (?1, ?2, ?3, 'AGY', '架构', ?4, NULL, '[]', 1, 'global', '"all"', 1, ?5, ?5)"#,
                params![
                    "agent-architect",
                    "@architect",
                    "我的专属架构师",
                    "坚持最小复杂度与清晰模块边界，先给出结构方案与取舍，再进入实现细节。",
                    now,
                ],
            )?;
            // 3. @security with an attached memory -> MUST be preserved
            conn.execute(
                r#"INSERT INTO global_agents
                    (id, handle, name, engine, role, instructions, auto_trigger, skills_json,
                     global_memory_enabled, memory_scope, memory_projects_json, sort_order, created_at, updated_at)
                   VALUES (?1, ?2, ?3, 'CDX', '安全', ?4, NULL, '[]', 1, 'global', '"all"', 2, ?5, ?5)"#,
                params![
                    "agent-security",
                    "@security",
                    "安全审计专家",
                    "重点检查鉴权绕过、命令/SQL 注入、路径穿越与敏感凭证暴露，并给出具体修复建议。",
                    now,
                ],
            )?;
            conn.execute(
                r#"INSERT INTO memories
                    (id, agent_id, tier, scope, text, tags_json, source_repo, target_repo, enabled, created_at, updated_at)
                   VALUES ('sec-m1', 'agent-security', 'L1', '全局偏好', '保留的自定义安全记忆', '[]', NULL, NULL, 1, ?1, ?1)"#,
                params![now],
            )?;
            // 4. User-created custom agent -> MUST be preserved
            conn.execute(
                r#"INSERT INTO global_agents
                    (id, handle, name, engine, role, instructions, auto_trigger, skills_json,
                     global_memory_enabled, memory_scope, memory_projects_json, sort_order, created_at, updated_at)
                   VALUES ('agent-ops', '@ops', '运维助手', 'CLAUDE', '运维', '巡检线上服务', NULL, '[]', 0, 'project', '"all"', 3, ?1, ?1)"#,
                params![now],
            )?;
        }

        // Drop untouched reviewer.toml matching legacy default instructions
        std::fs::create_dir_all(data_dir.join("agents"))?;
        std::fs::write(
            data_dir.join("agents/reviewer.toml"),
            r#"
handle = "@reviewer"
name = "代码审查专家"
engine = "CLAUDE"
role = "审查"
instructions = "只读审查当前 Diff 或指定文件，优先指出逻辑缺陷、并发/资源泄漏与测试缺口，避免无意义风格挑刺。"
skills = []
"#,
        )?;

        // Reopen triggers one-time migration before TOML import
        let store = Store::open_in_dir(data_dir.clone())?;
        assert!(
            store.get_global_agent_by_handle("@reviewer")?.is_none(),
            "untouched legacy default @reviewer should be pruned"
        );
        assert!(
            !data_dir.join("agents/reviewer.toml").exists(),
            "untouched legacy reviewer.toml should be removed"
        );
        assert!(store.get_global_agent_by_handle("@architect")?.is_some());
        assert!(store.get_global_agent_by_handle("@security")?.is_some());
        assert!(store.get_global_agent_by_handle("@ops")?.is_some());
        Ok(())
    }

    #[test]
    fn test_update_thread_title_if_eligible_protects_user_renamed_title() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().join(".keel"))?;
        let mut thread = store.create_thread(CreateThreadRequest {
            id: Some("thr-title-1".into()),
            slug: "新对话".into(),
            repo: "global".into(),
            title_source: Some("default".into()),
            ..Default::default()
        })?;
        assert_eq!(thread.title_source.as_deref(), Some("default"));

        // AI title update succeeds on default title
        let updated = store.update_thread_title_if_eligible(
            "thr-title-1",
            "修复 Markdown 渲染",
            "ai_summary",
            false,
        )?;
        assert!(updated, "default title should be eligible for AI summary");
        let after_ai = store.get_thread("thr-title-1")?.unwrap();
        assert_eq!(after_ai.slug, "修复 Markdown 渲染");
        assert_eq!(after_ai.title_source.as_deref(), Some("ai_summary"));

        // Subsequent non-forced AI update on already-AI title is skipped (idempotent)
        let skipped_ai =
            store.update_thread_title_if_eligible("thr-title-1", "不应覆盖", "ai_summary", false)?;
        assert!(!skipped_ai);

        // User manually renames thread -> title_source = "user"
        thread = store.get_thread("thr-title-1")?.unwrap();
        thread.slug = "我的手动标题".into();
        thread.title_source = Some("user".into());
        store.save_thread(&thread)?;

        let skipped_user =
            store.update_thread_title_if_eligible("thr-title-1", "AI 不得覆盖", "ai_summary", false)?;
        assert!(!skipped_user);
        let final_thread = store.get_thread("thr-title-1")?.unwrap();
        assert_eq!(final_thread.slug, "我的手动标题");
        assert_eq!(final_thread.title_source.as_deref(), Some("user"));
        Ok(())
    }

    #[test]
    fn test_live_progress_checkpoint_upsert_replace_and_auto_strip_on_assistant() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().join(".keel"))?;
        let tid = "sub-ckpt-test";
        let mut thread = store.create_thread(CreateThreadRequest {
            id: Some(tid.into()),
            slug: "ckpt-worker".into(),
            repo: "global".into(),
            ..Default::default()
        })?;
        thread.thread_source = Some("subagent".into());
        thread.stream = vec![StreamItem::User {
            id: "u-init".into(),
            time: "10:00".into(),
            text: "初始任务指令".into(),
            mention: None,
            attachments: Vec::new(),
        }];
        store.save_thread(&thread)?;

        let ckpt1 = StreamItem::AutoSummary {
            id: "live-progress".into(),
            headline: "执行中 · 阶段 1/3 · 已执行 5 项操作".into(),
            duration: "12s".into(),
            steps: vec![crate::types::AutoStep {
                id: "lp-1".into(),
                actors: vec![EngineId::Agy],
                tag: "edit_file".into(),
                summary: "修改 bot_todos.rs".into(),
                time: "10:00:12".into(),
            }],
        };
        store.upsert_live_progress_stream_item(tid, Some(ckpt1))?;
        let mid1 = store.get_thread(tid)?.unwrap();
        assert_eq!(mid1.stream.len(), 2);

        // Replacing checkpoint must update in-place (still 2 items, zero duplication)
        let ckpt2 = StreamItem::AutoSummary {
            id: "live-progress".into(),
            headline: "执行中 · 阶段 2/3 · 已执行 18 项操作".into(),
            duration: "45s".into(),
            steps: Vec::new(),
        };
        store.upsert_live_progress_stream_item(tid, Some(ckpt2))?;
        let mid2 = store.get_thread(tid)?.unwrap();
        assert_eq!(mid2.stream.len(), 2);
        match &mid2.stream[1] {
            StreamItem::AutoSummary { id, headline, .. } => {
                assert_eq!(id, "live-progress");
                assert!(headline.contains("18 项操作"));
            }
            other => panic!("expected live-progress AutoSummary, got {other:?}"),
        }

        // Settling via append_stream_item(Assistant) automatically strips `"live-progress"`
        store.append_stream_item(
            tid,
            StreamItem::Assistant {
                id: "a-final".into(),
                engine: EngineId::Agy,
                author: Some("worker".into()),
                badge: None,
                time: "10:01".into(),
                text: "任务全部完成".into(),
                thought: None,
                thought_sec: None,
                tool_calls: None,
                artifact_id: None,
                artifact_ids: None,
                memory_refs: None,
                memory_write: None,
                metrics: None,
            },
        )?;
        let settled = store.get_thread(tid)?.unwrap();
        assert_eq!(settled.stream.len(), 2);
        assert!(settled.stream.iter().all(|s| {
            !matches!(s, StreamItem::AutoSummary { id, .. } if id == "live-progress")
        }));
        Ok(())
    }

    #[test]
    fn schema_migration_cleans_legacy_decision_state_on_settled_subagents_and_failed_handoffs()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let data_dir = dir.path().join("keel-legacy-decision");
        let store = Store::open_in_dir(data_dir.clone())?;

        // Seed 5 threads directly in SQLite:
        // 1. Legacy failed subagent with stale `project_state = 'decision'` + `tests_label = '需关注'` -> MUST clean to `ready` + `执行失败`
        // 2. Legacy cancelled subagent with stale `project_state = 'decision'` -> MUST clean to `ready`
        // 3. Legacy failed handoff with stale `project_state = 'decision'` + `tests_label = '需关注'` -> MUST clean to `ready` + `执行失败`
        // 4. Waiting-reply subagent with `pending_question` -> MUST keep `decision`
        // 5. Failed subagent with an unresolved `product_decision` card -> MUST keep `decision`
        let mut t_failed_sub = store.create_thread(CreateThreadRequest {
            id: Some("sub-legacy-failed".into()),
            slug: "legacy-failed".into(),
            repo: "keel".into(),
            thread_source: Some("subagent".into()),
            ..Default::default()
        })?;
        t_failed_sub.project_state = "decision".into();
        t_failed_sub.delegated_status = Some("failed".into());
        t_failed_sub.tests_label = "需关注".into();
        store.save_thread(&t_failed_sub)?;

        let mut t_cancelled_sub = store.create_thread(CreateThreadRequest {
            id: Some("sub-legacy-cancelled".into()),
            slug: "legacy-cancelled".into(),
            repo: "keel".into(),
            thread_source: Some("subagent".into()),
            ..Default::default()
        })?;
        t_cancelled_sub.project_state = "decision".into();
        t_cancelled_sub.delegated_status = Some("cancelled".into());
        store.save_thread(&t_cancelled_sub)?;

        let mut t_failed_handoff = store.create_thread(CreateThreadRequest {
            id: Some("handoff-legacy-failed".into()),
            slug: "legacy-handoff".into(),
            repo: "keel".into(),
            thread_source: Some("handoff".into()),
            ..Default::default()
        })?;
        t_failed_handoff.project_state = "decision".into();
        t_failed_handoff.tests_label = "需关注".into();
        store.save_thread(&t_failed_handoff)?;

        let mut t_waiting_sub = store.create_thread(CreateThreadRequest {
            id: Some("sub-waiting-keep".into()),
            slug: "waiting-keep".into(),
            repo: "keel".into(),
            thread_source: Some("subagent".into()),
            ..Default::default()
        })?;
        t_waiting_sub.project_state = "decision".into();
        t_waiting_sub.delegated_status = Some("waiting_reply".into());
        t_waiting_sub.pending_question = Some(crate::types::PendingDelegationQuestion {
            id: "q-1".into(),
            from_slug: "waiting-keep".into(),
            question: "确认方案？".into(),
            options: vec!["A".into(), "B".into()],
            created_at: "2026-12-17T00:00:00Z".into(),
        });
        store.save_thread(&t_waiting_sub)?;

        let mut t_with_decision_card = store.create_thread(CreateThreadRequest {
            id: Some("sub-with-dec-keep".into()),
            slug: "with-dec-keep".into(),
            repo: "keel".into(),
            thread_source: Some("subagent".into()),
            ..Default::default()
        })?;
        t_with_decision_card.project_state = "decision".into();
        t_with_decision_card.delegated_status = Some("failed".into());
        t_with_decision_card.stream.push(StreamItem::ProductDecision {
            id: "dec-keep-1".into(),
            title: "选择发布策略".into(),
            options: vec![DecisionOption {
                id: "opt-1".into(),
                label: "灰度".into(),
                primary: Some(true),
            }],
            resolved: None,
        });
        store.save_thread(&t_with_decision_card)?;
        drop(store);

        // Re-opening runs `schema::init_schema` idempotent migration
        let reopened = Store::open_in_dir(data_dir)?;
        let failed_sub = reopened.get_thread("sub-legacy-failed")?.unwrap();
        assert_eq!(failed_sub.project_state, "ready");
        assert_eq!(failed_sub.tests_label, "执行失败");

        let cancelled_sub = reopened.get_thread("sub-legacy-cancelled")?.unwrap();
        assert_eq!(cancelled_sub.project_state, "ready");

        let failed_handoff = reopened.get_thread("handoff-legacy-failed")?.unwrap();
        assert_eq!(failed_handoff.project_state, "ready");
        assert_eq!(failed_handoff.tests_label, "执行失败");

        let waiting_sub = reopened.get_thread("sub-waiting-keep")?.unwrap();
        assert_eq!(waiting_sub.project_state, "decision");
        assert!(waiting_sub.pending_question.is_some());

        let with_dec = reopened.get_thread("sub-with-dec-keep")?.unwrap();
        assert_eq!(with_dec.project_state, "decision");
        Ok(())
    }

    #[test]
    fn test_prune_legacy_browser_stage_extension_on_reopen() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        {
            let store = Store::open_in_dir(data_dir.clone())?;
            let conn = store.lock_conn()?;
            conn.execute(
                r#"
                INSERT OR REPLACE INTO extensions
                    (id, name, category, author, desc, installed, connected, panel_enabled, vendor_logo, sort_order)
                VALUES ('browser-stage', '内置浏览器预览', 'ADE 扩展', 'keel', 'legacy', 1, NULL, 1, NULL, 1)
                "#,
                [],
            )?;
            conn.execute(
                "DELETE FROM meta WHERE key = 'pruned_browser_stage_extension_v1'",
                [],
            )?;
        }

        let reopened = Store::open_in_dir(data_dir)?;
        let exts = reopened.list_extensions()?;
        assert!(exts.iter().any(|e| e.id == "swarm-orchestrator"));
        assert!(
            !exts.iter().any(|e| e.id == "browser-stage"),
            "legacy browser-stage extension must be pruned on startup migration"
        );
        Ok(())
    }
}
