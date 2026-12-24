use anyhow::Result;
use rusqlite::Connection;

/// Configure SQLite pragmas (WAL, foreign keys, busy timeout) and ensure
/// all relational tables, indexes, FTS5 virtual tables, and sync triggers exist.
pub fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        PRAGMA busy_timeout = 5000;
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        PRAGMA synchronous = NORMAL;

        CREATE TABLE IF NOT EXISTS meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS settings (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            theme TEXT NOT NULL,
            default_editor TEXT NOT NULL,
            auto_internal_align INTEGER NOT NULL DEFAULT 1,
            permission_mode TEXT NOT NULL DEFAULT 'auto_edits',
            default_engine TEXT NOT NULL,
            acp_overrides_json TEXT NOT NULL DEFAULT '{}',
            custom_acp_agents_json TEXT NOT NULL DEFAULT '[]',
            auto_check_updates INTEGER NOT NULL DEFAULT 1,
            auto_install_updates INTEGER NOT NULL DEFAULT 0,
            update_gitea_url TEXT NOT NULL DEFAULT 'https://github.com',
            update_gitea_repo TEXT NOT NULL DEFAULT 'langchou/keel',
            update_gitea_token TEXT,
            update_include_prerelease INTEGER NOT NULL DEFAULT 0,
            push_webhook_url TEXT,
            queue_follow_ups_while_busy INTEGER NOT NULL DEFAULT 1,
            embedded_kernel_fallback INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS repos (
            id TEXT PRIMARY KEY,
            short TEXT NOT NULL,
            name TEXT NOT NULL,
            path TEXT NOT NULL,
            accent TEXT NOT NULL,
            default_branch TEXT,
            firewall INTEGER NOT NULL DEFAULT 0,
            sort_order INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS threads (
            id TEXT PRIMARY KEY,
            slug TEXT NOT NULL,
            title_source TEXT,
            repo TEXT NOT NULL,
            project_state TEXT NOT NULL,
            ambient TEXT NOT NULL,
            selected_worker_id TEXT NOT NULL DEFAULT '',
            active_file_idx INTEGER NOT NULL DEFAULT 0,
            pr_number INTEGER,
            pr_url TEXT,
            worktree_path TEXT,
            branch_name TEXT,
            acp_session_id TEXT,
            acp_engine TEXT,
            parent_thread_id TEXT,
            thread_source TEXT,
            delegated_role TEXT,
            delegated_status TEXT,
            delegated_engine TEXT,
            delegated_model TEXT,
            delegated_effort TEXT,
            delegated_agent_handle TEXT,
            linked_todo_id TEXT,
            pending_question_json TEXT,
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
        CREATE INDEX IF NOT EXISTS idx_threads_repo ON threads(repo);
        CREATE INDEX IF NOT EXISTS idx_threads_sort ON threads(sort_order, updated_at DESC);

        CREATE TABLE IF NOT EXISTS global_agents (
            id TEXT PRIMARY KEY,
            handle TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            engine TEXT NOT NULL,
            role TEXT NOT NULL,
            instructions TEXT NOT NULL,
            auto_trigger TEXT,
            skills_json TEXT NOT NULL DEFAULT '[]',
            global_memory_enabled INTEGER NOT NULL DEFAULT 0,
            memory_scope TEXT NOT NULL DEFAULT 'project',
            memory_projects_json TEXT NOT NULL DEFAULT '"all"',
            sort_order INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_global_agents_handle ON global_agents(handle);

        CREATE TABLE IF NOT EXISTS memories (
            id TEXT PRIMARY KEY,
            agent_id TEXT,
            tier TEXT NOT NULL CHECK (tier IN ('L1', 'L2', 'L3')),
            scope TEXT NOT NULL,
            text TEXT NOT NULL,
            tags_json TEXT NOT NULL DEFAULT '[]',
            tags_text TEXT NOT NULL DEFAULT '',
            source_repo TEXT,
            target_repo TEXT,
            enabled INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_memories_agent_id ON memories(agent_id);
        CREATE INDEX IF NOT EXISTS idx_memories_tier ON memories(tier);
        CREATE INDEX IF NOT EXISTS idx_memories_enabled ON memories(enabled);
        CREATE INDEX IF NOT EXISTS idx_memories_repos ON memories(source_repo, target_repo);

        CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(
            scope,
            text,
            tags_text,
            source_repo,
            target_repo,
            tokenize = 'unicode61'
        );

        CREATE TRIGGER IF NOT EXISTS memories_ai AFTER INSERT ON memories BEGIN
            INSERT INTO memories_fts(rowid, scope, text, tags_text, source_repo, target_repo)
            VALUES (
                new.rowid,
                new.scope,
                new.text,
                new.tags_text,
                COALESCE(new.source_repo, ''),
                COALESCE(new.target_repo, '')
            );
        END;

        CREATE TRIGGER IF NOT EXISTS memories_ad AFTER DELETE ON memories BEGIN
            DELETE FROM memories_fts WHERE rowid = old.rowid;
        END;

        CREATE TRIGGER IF NOT EXISTS memories_au AFTER UPDATE ON memories BEGIN
            DELETE FROM memories_fts WHERE rowid = old.rowid;
            INSERT INTO memories_fts(rowid, scope, text, tags_text, source_repo, target_repo)
            VALUES (
                new.rowid,
                new.scope,
                new.text,
                new.tags_text,
                COALESCE(new.source_repo, ''),
                COALESCE(new.target_repo, '')
            );
        END;

        CREATE TABLE IF NOT EXISTS extensions (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            category TEXT NOT NULL,
            author TEXT NOT NULL,
            desc TEXT NOT NULL,
            installed INTEGER NOT NULL DEFAULT 0,
            connected INTEGER,
            panel_enabled INTEGER,
            vendor_logo TEXT,
            sort_order INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_extensions_category ON extensions(category);

        CREATE TABLE IF NOT EXISTS paired_devices (
            endpoint_id TEXT PRIMARY KEY,
            device_name TEXT NOT NULL,
            platform TEXT NOT NULL,
            scopes_json TEXT NOT NULL DEFAULT '[]',
            paired_at TEXT NOT NULL,
            last_seen_at TEXT NOT NULL,
            revoked_at TEXT
        );

        CREATE TABLE IF NOT EXISTS remote_hosts (
            endpoint_id TEXT PRIMARY KEY,
            host_name TEXT NOT NULL,
            endpoint_addr_json TEXT NOT NULL,
            scopes_json TEXT NOT NULL DEFAULT '[]',
            always_on INTEGER NOT NULL DEFAULT 1,
            last_seq INTEGER NOT NULL DEFAULT 0,
            paired_at TEXT NOT NULL,
            last_connected_at TEXT
        );

        -- Personal Mesh v2 Identity & Governance (KEEL_MESH_PROTOCOL_SPEC Section 7.4)
        CREATE TABLE IF NOT EXISTS mesh_identity (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            mesh_id TEXT NOT NULL,
            mesh_name TEXT NOT NULL,
            root_recovery_pubkey TEXT NOT NULL,
            self_node_id TEXT NOT NULL,
            self_enc_pubkey TEXT NOT NULL,
            self_cert_bundle_blob BLOB NOT NULL,
            effective_revocation_epoch INTEGER NOT NULL DEFAULT 1,
            active_data_key_id TEXT NOT NULL,
            last_revocation_sync_at INTEGER,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS mesh_node_certs (
            node_id TEXT PRIMARY KEY,
            mesh_id TEXT NOT NULL,
            enc_pubkey TEXT NOT NULL,
            role TEXT NOT NULL,
            platform TEXT NOT NULL,
            display_name TEXT NOT NULL,
            granted_scopes_mask INTEGER NOT NULL,
            issuer_node_id TEXT,
            issued_at INTEGER NOT NULL,
            expires_at INTEGER NOT NULL,
            cert_epoch INTEGER NOT NULL,
            cert_bundle_blob BLOB NOT NULL,
            last_endpoint_addr_json TEXT,
            last_seen_at INTEGER,
            is_revoked INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_mesh_certs_issuer ON mesh_node_certs(issuer_node_id);

        CREATE TABLE IF NOT EXISTS mesh_revocations (
            record_hash TEXT PRIMARY KEY,
            mesh_id TEXT NOT NULL,
            revocation_epoch INTEGER NOT NULL,
            target_node_id TEXT NOT NULL,
            target_cert_expires_at INTEGER NOT NULL,
            revoked_at INTEGER NOT NULL,
            reason TEXT NOT NULL,
            cascade_issued_certs INTEGER NOT NULL DEFAULT 1,
            issuer_node_id TEXT,
            bundle_blob BLOB NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_mesh_rev_target ON mesh_revocations(target_node_id);
        CREATE INDEX IF NOT EXISTS idx_mesh_rev_epoch ON mesh_revocations(revocation_epoch DESC);

        CREATE TABLE IF NOT EXISTS mesh_key_rotations (
            bundle_hash TEXT PRIMARY KEY,
            mesh_id TEXT NOT NULL,
            revocation_epoch INTEGER NOT NULL,
            data_key_id TEXT NOT NULL,
            issued_at INTEGER NOT NULL,
            bundle_blob BLOB NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_mesh_krot_epoch ON mesh_key_rotations(revocation_epoch DESC);

        CREATE TABLE IF NOT EXISTS mesh_inbound_policy (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            policy_json TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS mesh_audit_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            timestamp INTEGER NOT NULL,
            event_kind TEXT NOT NULL,
            actor_node_id TEXT,
            target_node_id TEXT,
            scope_mask INTEGER,
            detail_json TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_mesh_audit_ts ON mesh_audit_log(timestamp DESC);

        CREATE TABLE IF NOT EXISTS mesh_enroll_tickets (
            token_hash TEXT PRIMARY KEY,
            mesh_id TEXT NOT NULL,
            target_role TEXT NOT NULL,
            scopes_mask INTEGER NOT NULL,
            sas_code TEXT NOT NULL,
            relay_url TEXT,
            expires_at INTEGER NOT NULL,
            created_at TEXT NOT NULL,
            consumed_at TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_mesh_tickets_expires ON mesh_enroll_tickets(expires_at);

        CREATE TABLE IF NOT EXISTS mesh_node_transports (
            node_id TEXT PRIMARY KEY,
            transport_mode TEXT NOT NULL DEFAULT 'auto',
            ssh_target TEXT,
            ssh_port INTEGER,
            ssh_identity_file TEXT,
            remote_api_port INTEGER NOT NULL DEFAULT 8790,
            host_key_policy TEXT NOT NULL DEFAULT 'accept_new',
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS mesh_pending_ssh_prebinds (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            ssh_target TEXT NOT NULL,
            ssh_port INTEGER,
            ssh_identity_file TEXT,
            remote_api_port INTEGER NOT NULL DEFAULT 8790,
            host_key_policy TEXT NOT NULL DEFAULT 'accept_new',
            created_at TEXT NOT NULL
        );

        -- Cross-Platform Project Catalog & Local Bindings (PERSONAL_MESH_ARCHITECTURE Section 2.2)
        CREATE TABLE IF NOT EXISTS project_catalog (
            project_key TEXT PRIMARY KEY,
            display_name TEXT NOT NULL,
            short TEXT NOT NULL DEFAULT '',
            accent TEXT NOT NULL DEFAULT 'var(--accent-ink)',
            default_branch TEXT NOT NULL DEFAULT 'main',
            canonical_remote TEXT,
            aliases_json TEXT NOT NULL DEFAULT '[]',
            firewall INTEGER NOT NULL DEFAULT 0,
            sync_policy TEXT NOT NULL DEFAULT 'e2ee_mesh',
            allow_remote_wip_refs INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS project_bindings (
            project_key TEXT PRIMARY KEY,
            local_repo_id TEXT,
            local_path TEXT,
            binding_role TEXT NOT NULL DEFAULT 'primary' CHECK (binding_role IN ('primary', 'ephemeral_borrowed', 'metadata_only')),
            bare_mirror_path TEXT,
            preferred_remote TEXT NOT NULL DEFAULT 'origin',
            disk_quota_bytes INTEGER,
            estimated_disk_bytes INTEGER NOT NULL DEFAULT 0,
            last_accessed_at TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_project_bindings_role_lru ON project_bindings(binding_role, last_accessed_at ASC);

        -- Mesh-Native Shared BOTs
        CREATE TABLE IF NOT EXISTS shared_bots (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            handle TEXT NOT NULL UNIQUE,
            description TEXT NOT NULL DEFAULT '',
            host_node_id TEXT NOT NULL,
            host_node_name TEXT NOT NULL,
            engine TEXT NOT NULL,
            model_id TEXT,
            effort TEXT,
            schedule_cron TEXT,
            status TEXT NOT NULL DEFAULT 'online',
            scope_summary TEXT NOT NULL DEFAULT '',
            thread_id TEXT,
            last_run_at TEXT,
            last_summary TEXT,
            is_native INTEGER NOT NULL DEFAULT 0,
            is_supervisor INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_shared_bots_handle ON shared_bots(handle);
        CREATE INDEX IF NOT EXISTS idx_shared_bots_host ON shared_bots(host_node_id);
        "#,
    )?;

    migrate_schema(conn)?;
    Ok(())
}

/// Idempotent column migrations for existing `~/.keel/keel.db` databases.
fn migrate_schema(conn: &Connection) -> Result<()> {
    if !has_column(conn, "repos", "firewall")? {
        conn.execute(
            "ALTER TABLE repos ADD COLUMN firewall INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }

    if !has_column(conn, "global_agents", "memory_scope")? {
        conn.execute(
            "ALTER TABLE global_agents ADD COLUMN memory_scope TEXT NOT NULL DEFAULT 'project'",
            [],
        )?;
        conn.execute(
            "UPDATE global_agents SET memory_scope = CASE WHEN global_memory_enabled != 0 THEN 'global' ELSE 'project' END",
            [],
        )?;
    }

    if !has_column(conn, "global_agents", "memory_projects_json")? {
        conn.execute(
            "ALTER TABLE global_agents ADD COLUMN memory_projects_json TEXT NOT NULL DEFAULT '\"all\"'",
            [],
        )?;
    }

    if !has_column(conn, "settings", "permission_mode")? {
        conn.execute(
            "ALTER TABLE settings ADD COLUMN permission_mode TEXT NOT NULL DEFAULT 'auto_edits'",
            [],
        )?;
        conn.execute(
            "UPDATE settings SET permission_mode = CASE WHEN auto_internal_align != 0 THEN 'auto_edits' ELSE 'supervised' END",
            [],
        )?;
    }

    if !has_column(conn, "settings", "custom_acp_agents_json")? {
        conn.execute(
            "ALTER TABLE settings ADD COLUMN custom_acp_agents_json TEXT NOT NULL DEFAULT '[]'",
            [],
        )?;
    }

    ensure_column(conn, "settings", "auto_check_updates", "INTEGER NOT NULL DEFAULT 1")?;
    ensure_column(conn, "settings", "auto_install_updates", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(
        conn,
        "settings",
        "update_gitea_url",
        "TEXT NOT NULL DEFAULT 'https://github.com'",
    )?;
    ensure_column(
        conn,
        "settings",
        "update_gitea_repo",
        "TEXT NOT NULL DEFAULT 'langchou/keel'",
    )?;
    ensure_column(conn, "settings", "update_gitea_token", "TEXT")?;
    ensure_column(
        conn,
        "settings",
        "update_include_prerelease",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "settings", "push_webhook_url", "TEXT")?;

    if !has_column(conn, "threads", "acp_session_id")? {
        conn.execute("ALTER TABLE threads ADD COLUMN acp_session_id TEXT", [])?;
    }

    if !has_column(conn, "threads", "acp_engine")? {
        conn.execute("ALTER TABLE threads ADD COLUMN acp_engine TEXT", [])?;
    }

    ensure_column(conn, "threads", "parent_thread_id", "TEXT")?;
    ensure_column(conn, "threads", "thread_source", "TEXT")?;
    ensure_column(conn, "threads", "delegated_role", "TEXT")?;
    ensure_column(conn, "threads", "delegated_status", "TEXT")?;
    ensure_column(conn, "threads", "delegated_engine", "TEXT")?;
    ensure_column(conn, "threads", "delegated_model", "TEXT")?;
    ensure_column(conn, "threads", "delegated_effort", "TEXT")?;
    ensure_column(conn, "threads", "delegated_agent_handle", "TEXT")?;
    ensure_column(conn, "threads", "linked_todo_id", "TEXT")?;
    ensure_column(conn, "threads", "pending_question_json", "TEXT")?;
    ensure_column(conn, "threads", "title_source", "TEXT")?;
    ensure_column(
        conn,
        "shared_bots",
        "is_native",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "shared_bots",
        "is_supervisor",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "settings",
        "queue_follow_ups_while_busy",
        "INTEGER NOT NULL DEFAULT 1",
    )?;
    ensure_column(
        conn,
        "settings",
        "embedded_kernel_fallback",
        "INTEGER NOT NULL DEFAULT 0",
    )?;

    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS thread_queued_messages (
            id TEXT PRIMARY KEY,
            thread_id TEXT NOT NULL,
            position INTEGER NOT NULL,
            source TEXT NOT NULL CHECK (source IN ('user', 'agent_wake', 'automation', 'remote')),
            delivery_mode TEXT NOT NULL CHECK (delivery_mode IN ('queue', 'steer')),
            state TEXT NOT NULL CHECK (state IN ('waiting', 'dispatched', 'returned', 'withdrawn')),
            hold_reason TEXT,
            returned_reason TEXT,
            engine TEXT NOT NULL,
            custom_agent_id TEXT,
            mention TEXT,
            cwd TEXT,
            agent_handle TEXT,
            model_override TEXT,
            effort_override TEXT,
            skip_orchestration_hint INTEGER NOT NULL DEFAULT 0,
            text TEXT NOT NULL,
            attachments_json TEXT NOT NULL DEFAULT '[]',
            body_fingerprint TEXT NOT NULL,
            steer_into_turn_id TEXT,
            queued_seq INTEGER NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_tqm_thread_active
            ON thread_queued_messages(thread_id, state, position, id);

        CREATE TABLE IF NOT EXISTS thread_queue_state (
            thread_id TEXT PRIMARY KEY,
            queue_seq INTEGER NOT NULL DEFAULT 0,
            pause_reason TEXT CHECK (pause_reason IN ('stopped', 'failed', 'cleared', 'restarted')),
            pause_seq INTEGER NOT NULL DEFAULT 0,
            resumed_seq INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS thread_queue_edit_leases (
            thread_id TEXT NOT NULL,
            message_id TEXT NOT NULL,
            editor_id TEXT NOT NULL,
            expected_fingerprint TEXT NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            PRIMARY KEY (thread_id, message_id, editor_id)
        );
        CREATE INDEX IF NOT EXISTS idx_tqel_expiry
            ON thread_queue_edit_leases(thread_id, expires_at_ms);
        "#,
    )?;

    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_threads_parent ON threads(parent_thread_id)",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_threads_linked_todo ON threads(linked_todo_id) WHERE linked_todo_id IS NOT NULL",
        [],
    )?;

    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS bot_todos (
            id TEXT PRIMARY KEY,
            seq INTEGER NOT NULL UNIQUE,
            bot_id TEXT NOT NULL,
            bot_handle TEXT NOT NULL,
            bot_name TEXT NOT NULL,
            thread_id TEXT NOT NULL,
            repo_id TEXT,
            child_thread_id TEXT,
            question_set_id TEXT,
            title TEXT NOT NULL,
            acceptance_criteria TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL CHECK (status IN ('todo', 'in_progress', 'waiting', 'done', 'cancelled')),
            priority TEXT CHECK (priority IS NULL OR priority IN ('P0', 'P1', 'P2', 'P3')),
            resolution_summary TEXT,
            created_by TEXT NOT NULL CHECK (created_by IN ('bot', 'user', 'system')),
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            closed_at TEXT
        );

        CREATE INDEX IF NOT EXISTS idx_bot_todos_bot_status_updated
            ON bot_todos(bot_id, status, updated_at DESC);
        CREATE INDEX IF NOT EXISTS idx_bot_todos_thread_updated
            ON bot_todos(thread_id, updated_at DESC);
        CREATE INDEX IF NOT EXISTS idx_bot_todos_child_thread
            ON bot_todos(child_thread_id) WHERE child_thread_id IS NOT NULL;
        CREATE INDEX IF NOT EXISTS idx_bot_todos_question_set
            ON bot_todos(question_set_id) WHERE question_set_id IS NOT NULL;

        CREATE TABLE IF NOT EXISTS bot_todo_activities (
            id TEXT PRIMARY KEY,
            todo_id TEXT NOT NULL REFERENCES bot_todos(id) ON DELETE CASCADE,
            actor_kind TEXT NOT NULL CHECK (actor_kind IN ('bot', 'user', 'system')),
            actor_id TEXT,
            actor_name TEXT NOT NULL,
            actor_handle TEXT,
            kind TEXT NOT NULL CHECK (kind IN (
                'created',
                'status_changed',
                'delegated',
                'subtask_settled',
                'question_asked',
                'question_answered',
                'comment',
                'reassigned'
            )),
            from_status TEXT,
            to_status TEXT,
            body TEXT NOT NULL DEFAULT '',
            thread_id TEXT,
            child_thread_id TEXT,
            question_set_id TEXT,
            meta_json TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_bot_todo_activities_timeline
            ON bot_todo_activities(todo_id, created_at ASC);
        "#,
    )?;

    // Idempotently ensure `structured_question_sets` and its Bot Todo / surface columns & indexes
    // exist on every Store open so hot-path queue and todo queries never need catalog pragma checks.
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS structured_question_sets (
            id TEXT PRIMARY KEY,
            thread_id TEXT NOT NULL,
            title TEXT NOT NULL,
            context_markdown TEXT,
            questions_json TEXT NOT NULL,
            answers_json TEXT,
            status TEXT NOT NULL CHECK (status IN ('pending', 'answered', 'cancelled')),
            created_at TEXT NOT NULL,
            answered_at TEXT,
            todo_id TEXT,
            surface TEXT NOT NULL DEFAULT 'chat_dock'
        );
        CREATE INDEX IF NOT EXISTS idx_structured_question_sets_thread
            ON structured_question_sets(thread_id, created_at DESC);
        "#,
    )?;
    ensure_column(conn, "structured_question_sets", "todo_id", "TEXT")?;
    ensure_column(
        conn,
        "structured_question_sets",
        "surface",
        "TEXT NOT NULL DEFAULT 'chat_dock'",
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_structured_question_sets_todo ON structured_question_sets(todo_id, created_at DESC) WHERE todo_id IS NOT NULL",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_structured_question_sets_thread_pending ON structured_question_sets(thread_id, surface) WHERE status = 'pending'",
        [],
    )?;

    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS mesh_node_transports (
            node_id TEXT PRIMARY KEY,
            transport_mode TEXT NOT NULL DEFAULT 'auto',
            ssh_target TEXT,
            ssh_port INTEGER,
            ssh_identity_file TEXT,
            remote_api_port INTEGER NOT NULL DEFAULT 8790,
            host_key_policy TEXT NOT NULL DEFAULT 'accept_new',
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS mesh_pending_ssh_prebinds (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            ssh_target TEXT NOT NULL,
            ssh_port INTEGER,
            ssh_identity_file TEXT,
            remote_api_port INTEGER NOT NULL DEFAULT 8790,
            host_key_policy TEXT NOT NULL DEFAULT 'accept_new',
            created_at TEXT NOT NULL
        );
        "#,
    )?;

    // Clean legacy `project_state = 'decision'` left behind on settled failed/completed/cancelled
    // subagents and failed handoff threads that carry no pending question or product_decision card.
    conn.execute(
        "UPDATE threads
         SET project_state = 'ready',
             tests_label = CASE WHEN tests_label = '需关注' THEN '执行失败' ELSE tests_label END
         WHERE project_state = 'decision'
           AND COALESCE(TRIM(pending_question_json), '') IN ('', 'null')
           AND stream_json NOT LIKE '%\"product_decision\"%'
           AND (
               (thread_source = 'subagent' AND LOWER(COALESCE(delegated_status, '')) IN ('failed', 'error'))
               OR (thread_source = 'handoff' AND tests_label IN ('需关注', '执行失败'))
           )",
        [],
    )?;
    conn.execute(
        "UPDATE threads
         SET project_state = 'ready'
         WHERE project_state = 'decision'
           AND COALESCE(TRIM(pending_question_json), '') IN ('', 'null')
           AND stream_json NOT LIKE '%\"product_decision\"%'
           AND thread_source = 'subagent'
           AND LOWER(COALESCE(delegated_status, '')) IN ('done', 'completed', 'cancelled', 'canceled')",
        [],
    )?;

    // External extension multi-source lifecycle state & capability/origin grant ledger
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS extension_states (
            ext_id TEXT PRIMARY KEY,
            source_kind TEXT NOT NULL CHECK (source_kind IN ('builtin', 'directory', 'local_link', 'archive', 'git_url')),
            manifest_format TEXT NOT NULL DEFAULT 'bundle_v1' CHECK (manifest_format IN ('builtin', 'toml_legacy', 'bundle_v1')),
            manifest_version INTEGER NOT NULL DEFAULT 1,
            version TEXT NOT NULL DEFAULT '0.0.0',
            installed INTEGER NOT NULL DEFAULT 0,
            source_path TEXT,
            bundle_sha256 TEXT,
            installed_at TEXT NOT NULL,
            enabled_at TEXT,
            disabled_at TEXT,
            last_reloaded_at TEXT,
            last_error TEXT,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS extension_grants (
            ext_id TEXT PRIMARY KEY,
            capability_fingerprint TEXT NOT NULL,
            granted_capabilities_json TEXT NOT NULL DEFAULT '[]',
            approved_origins_json TEXT NOT NULL DEFAULT '[]',
            granted_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        "#,
    )?;

    // Bot Todo external idempotency key & cross-project firewall taint columns
    ensure_column(conn, "bot_todos", "client_op_id", "TEXT")?;
    ensure_column(
        conn,
        "bot_todos",
        "firewall_tainted",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_bot_todos_client_op_id \
         ON bot_todos(client_op_id) WHERE client_op_id IS NOT NULL",
        [],
    )?;

    // Queue card & thread-level firewall taint columns
    ensure_column(
        conn,
        "thread_queued_messages",
        "firewall_tainted",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "threads",
        "firewall_tainted",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "threads",
        "active_turn_firewall_tainted",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "threads",
        "unresolved_decision_count",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_threads_unresolved_decisions \
         ON threads(id) WHERE unresolved_decision_count > 0",
        [],
    )?;

    // Orca Bot v2 authoritative config, IANA timezone & 3-failure circuit breaker columns
    ensure_column(
        conn,
        "shared_bots",
        "config_json",
        "TEXT NOT NULL DEFAULT '{}'",
    )?;
    ensure_column(
        conn,
        "shared_bots",
        "timezone",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(
        conn,
        "shared_bots",
        "consecutive_failures",
        "INTEGER NOT NULL DEFAULT 0",
    )?;

    // Bot Todo deliverable unread inbox, optimistic version lock, close-guard metadata & open-todo dedup_key
    ensure_column(
        conn,
        "bot_todos",
        "deliverable_unread",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(conn, "bot_todos", "deliverable_json", "TEXT")?;
    ensure_column(
        conn,
        "bot_todos",
        "version",
        "INTEGER NOT NULL DEFAULT 1",
    )?;
    ensure_column(conn, "bot_todos", "dedup_key", "TEXT")?;
    ensure_column(conn, "bot_todos", "waiting_note", "TEXT")?;
    ensure_column(conn, "bot_todos", "closed_by", "TEXT")?;
    conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_bot_todos_open_dedup \
         ON bot_todos(bot_id, dedup_key) \
         WHERE dedup_key IS NOT NULL AND status NOT IN ('done', 'cancelled')",
        [],
    )?;

    // Ensure `bot_runs` table & `precheck_exit_code` column exist on Store open
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS bot_runs (
            id TEXT PRIMARY KEY,
            bot_id TEXT NOT NULL,
            bot_name TEXT NOT NULL,
            trigger_kind TEXT NOT NULL,
            engine TEXT NOT NULL,
            host_node_id TEXT NOT NULL,
            status TEXT NOT NULL,
            prompt TEXT NOT NULL,
            output_summary TEXT NOT NULL DEFAULT '',
            thread_id TEXT,
            started_at TEXT NOT NULL,
            finished_at TEXT,
            duration_ms INTEGER,
            precheck_exit_code INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_bot_runs_bot_started
            ON bot_runs(bot_id, started_at DESC);
        CREATE INDEX IF NOT EXISTS idx_bot_runs_started
            ON bot_runs(started_at DESC);
        "#,
    )?;
    ensure_column(conn, "bot_runs", "precheck_exit_code", "INTEGER")?;

    // Control-plane pending ACP permission approvals light persistence table (M1-C).
    // Cleared automatically on process startup by PendingApprovalsRegistry.
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS pending_acp_permissions (
            request_id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            thread_id TEXT NOT NULL,
            engine TEXT NOT NULL,
            title TEXT NOT NULL,
            description TEXT NOT NULL,
            options_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_pending_acp_permissions_thread
            ON pending_acp_permissions(thread_id, created_at ASC);
        "#,
    )?;

    // Lossless migration: drop legacy `REFERENCES global_agents(id)` FK on `memories.agent_id`
    // so pure `SharedBot` private memories (`agent_id = shared_bots.id`) persist without falling to NULL.
    let memories_sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'memories'",
            [],
            |r| r.get(0),
        )
        .ok();
    if memories_sql
        .as_deref()
        .is_some_and(|s| s.to_ascii_lowercase().contains("references global_agents"))
    {
        conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let mig_res = conn.execute_batch(
            r#"
            BEGIN IMMEDIATE;
            CREATE TABLE memories_migrated (
                id TEXT PRIMARY KEY,
                agent_id TEXT,
                tier TEXT NOT NULL CHECK (tier IN ('L1', 'L2', 'L3')),
                scope TEXT NOT NULL,
                text TEXT NOT NULL,
                tags_json TEXT NOT NULL DEFAULT '[]',
                tags_text TEXT NOT NULL DEFAULT '',
                source_repo TEXT,
                target_repo TEXT,
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            INSERT INTO memories_migrated
                (rowid, id, agent_id, tier, scope, text, tags_json, tags_text, source_repo, target_repo, enabled, created_at, updated_at)
            SELECT rowid, id, agent_id, tier, scope, text, tags_json, tags_text, source_repo, target_repo, enabled, created_at, updated_at
            FROM memories;
            DROP TRIGGER IF EXISTS memories_ai;
            DROP TRIGGER IF EXISTS memories_ad;
            DROP TRIGGER IF EXISTS memories_au;
            DROP TABLE memories;
            ALTER TABLE memories_migrated RENAME TO memories;
            CREATE INDEX IF NOT EXISTS idx_memories_agent_id ON memories(agent_id);
            CREATE INDEX IF NOT EXISTS idx_memories_tier ON memories(tier);
            CREATE INDEX IF NOT EXISTS idx_memories_enabled ON memories(enabled);
            CREATE INDEX IF NOT EXISTS idx_memories_repos ON memories(source_repo, target_repo);
            CREATE TRIGGER IF NOT EXISTS memories_ai AFTER INSERT ON memories BEGIN
                INSERT INTO memories_fts(rowid, scope, text, tags_text, source_repo, target_repo)
                VALUES (new.rowid, new.scope, new.text, new.tags_text, COALESCE(new.source_repo, ''), COALESCE(new.target_repo, ''));
            END;
            CREATE TRIGGER IF NOT EXISTS memories_ad AFTER DELETE ON memories BEGIN
                DELETE FROM memories_fts WHERE rowid = old.rowid;
            END;
            CREATE TRIGGER IF NOT EXISTS memories_au AFTER UPDATE ON memories BEGIN
                DELETE FROM memories_fts WHERE rowid = old.rowid;
                INSERT INTO memories_fts(rowid, scope, text, tags_text, source_repo, target_repo)
                VALUES (new.rowid, new.scope, new.text, new.tags_text, COALESCE(new.source_repo, ''), COALESCE(new.target_repo, ''));
            END;
            DELETE FROM memories_fts;
            INSERT INTO memories_fts(rowid, scope, text, tags_text, source_repo, target_repo)
            SELECT rowid, scope, text, tags_text, COALESCE(source_repo, ''), COALESCE(target_repo, '')
            FROM memories;
            COMMIT;
            "#,
        );
        if mig_res.is_err() {
            let _ = conn.execute_batch("ROLLBACK;");
        }
        let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
        mig_res?;
    }

    Ok(())
}

fn ensure_column(conn: &Connection, table: &str, column: &str, sql_type: &str) -> Result<()> {
    if !has_column(conn, table, column)? {
        conn.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {column} {sql_type}"),
            [],
        )?;
    }
    Ok(())
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for c in cols {
        if c?.eq_ignore_ascii_case(column) {
            return Ok(true);
        }
    }
    Ok(false)
}
