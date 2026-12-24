use crate::acp::hooks_runner::recent_hook_runs;
use crate::commands::permissions_mcp::{
    default_external_mcp_config_paths, delete_external_mcp_server_in_dir,
    delete_permission_rule_in_dir, import_external_mcp_configs_from_paths,
    list_external_mcp_servers_in_dir, list_permission_rules_in_dir, load_extended_settings,
    probe_external_mcp_server_in_dir, update_extended_settings_in_dir,
    upsert_external_mcp_server_in_dir, upsert_permission_rule_in_dir,
    UpsertExternalMcpServerRequest, UpsertPermissionRuleRequest,
};
use crate::commands::rules_skills::{
    collect_repo_roots, delete_lifecycle_hook_in_dir, list_lifecycle_hooks_in_dir,
    list_rules_and_skills_in, read_rule_or_skill_in, save_rule_or_skill_in,
    upsert_lifecycle_hook_in_dir, RuleOrSkillDocument, UpsertLifecycleHookRequest,
};
use crate::control_plane::dispatcher::{opt_str, opt_usize, parse_arg, req_str};
use crate::remote::rpc::KernelServices;
use crate::security::{
    classify_shell_command, classify_tool_call, clear_tool_audit_log, get_sandbox_policy,
    list_tool_audit_log, probe_os_sandbox, redact_secrets, upsert_sandbox_policy,
    UpsertSandboxPolicyRequest,
};
use crate::traits::StoreApi;
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::sync::Arc;

pub(crate) async fn read_rule_or_skill_cmd(
    kernel: &Arc<KernelServices>,
    path: String,
    repo_path: Option<String>,
) -> Result<RuleOrSkillDocument> {
    let registered: Vec<String> = kernel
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
    .map_err(|e| anyhow!(e))?
    .map_err(|e| anyhow!(e))
}

pub(crate) async fn save_rule_or_skill_cmd(
    kernel: &Arc<KernelServices>,
    path: String,
    content: String,
    repo_path: Option<String>,
) -> Result<RuleOrSkillDocument> {
    let registered: Vec<String> = kernel
        .store
        .list_repos()
        .map(|repos| repos.into_iter().map(|r| r.path).collect())
        .unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        let home = dirs::home_dir();
        let roots = if repo_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some()
        {
            collect_repo_roots(repo_path.as_deref(), Vec::new(), home.as_deref())
        } else {
            collect_repo_roots(None, registered, home.as_deref())
        };
        save_rule_or_skill_in(&path, &content, &roots, home.as_deref())
    })
    .await
    .map_err(|e| anyhow!(e))?
    .map_err(|e| anyhow!(e))
}

pub(crate) async fn try_dispatch(
    kernel: &Arc<KernelServices>,
    method: &str,
    params: &Value,
) -> Option<Result<Value>> {
    let res: Result<Value> = match method {
        "security_probe_sandbox" => tokio::task::spawn_blocking(probe_os_sandbox)
            .await
            .map_err(|e| anyhow!("failed to probe OS sandbox capability: {e}"))
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "security_get_sandbox_policy" => match req_str(params, &["repoId", "repo_id"]) {
            Ok(repo_id) => {
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || get_sandbox_policy(&data_dir, &repo_id))
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r.map_err(|e| anyhow!(e)))
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "security_upsert_sandbox_policy" => {
            match parse_arg::<UpsertSandboxPolicyRequest>(params, &["req"]) {
                Ok(req) => {
                    let data_dir = kernel.store.data_dir().clone();
                    tokio::task::spawn_blocking(move || upsert_sandbox_policy(&data_dir, req))
                        .await
                        .map_err(|e| anyhow!(e))
                        .and_then(|r| r.map_err(|e| anyhow!(e)))
                        .and_then(|v| Ok(serde_json::to_value(v)?))
                }
                Err(e) => Err(e),
            }
        }
        "security_classify_command" => match req_str(params, &["command"]) {
            Ok(command) => {
                let tool_name = opt_str(params, &["toolName", "tool_name"]);
                let assessment = match tool_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(tool) => classify_tool_call(tool, &command),
                    None => classify_shell_command(&command),
                };
                serde_json::to_value(assessment).map_err(Into::into)
            }
            Err(e) => Err(e),
        },
        "security_redact_text" => match req_str(params, &["text"]) {
            Ok(text) => serde_json::to_value(redact_secrets(&text)).map_err(Into::into),
            Err(e) => Err(e),
        },
        "security_list_audit_log" => match opt_usize(params, &["limit"]) {
            Ok(limit) => {
                let thread_id = opt_str(params, &["threadId", "thread_id"]);
                let repo_id = opt_str(params, &["repoId", "repo_id"]);
                let risk_level = opt_str(params, &["riskLevel", "risk_level"]);
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || {
                    list_tool_audit_log(
                        &data_dir,
                        thread_id.as_deref(),
                        repo_id.as_deref(),
                        risk_level.as_deref(),
                        limit,
                    )
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r.map_err(|e| anyhow!(e)))
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "security_clear_audit_log" => {
            let before_iso = opt_str(params, &["beforeIso", "before_iso"]);
            let data_dir = kernel.store.data_dir().clone();
            tokio::task::spawn_blocking(move || {
                clear_tool_audit_log(&data_dir, before_iso.as_deref())
            })
            .await
            .map_err(|e| anyhow!(e))
            .and_then(|r| r.map_err(|e| anyhow!(e)))
            .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "list_permission_rules" => {
            let repo_id = opt_str(params, &["repoId", "repo_id"]);
            let data_dir = kernel.store.data_dir().clone();
            tokio::task::spawn_blocking(move || {
                list_permission_rules_in_dir(&data_dir, repo_id.as_deref())
            })
            .await
            .map_err(|e| anyhow!(e))
            .and_then(|r| r.map_err(|e| anyhow!(e)))
            .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "upsert_permission_rule" => {
            match parse_arg::<UpsertPermissionRuleRequest>(params, &["req"]) {
                Ok(req) => {
                    let data_dir = kernel.store.data_dir().clone();
                    tokio::task::spawn_blocking(move || {
                        upsert_permission_rule_in_dir(&data_dir, req)
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r.map_err(|e| anyhow!(e)))
                    .and_then(|v| Ok(serde_json::to_value(v)?))
                }
                Err(e) => Err(e),
            }
        }
        "delete_permission_rule" => match req_str(params, &["id"]) {
            Ok(id) => {
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || delete_permission_rule_in_dir(&data_dir, &id))
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r.map_err(|e| anyhow!(e)))
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "list_external_mcp_servers" => {
            let bot_id = opt_str(params, &["botId", "bot_id"]);
            let data_dir = kernel.store.data_dir().clone();
            tokio::task::spawn_blocking(move || {
                list_external_mcp_servers_in_dir(&data_dir, bot_id.as_deref())
            })
            .await
            .map_err(|e| anyhow!(e))
            .and_then(|r| r.map_err(|e| anyhow!(e)))
            .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "upsert_external_mcp_server" => {
            match parse_arg::<UpsertExternalMcpServerRequest>(params, &["req"]) {
                Ok(req) => {
                    let data_dir = kernel.store.data_dir().clone();
                    tokio::task::spawn_blocking(move || {
                        upsert_external_mcp_server_in_dir(&data_dir, req)
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r.map_err(|e| anyhow!(e)))
                    .and_then(|v| Ok(serde_json::to_value(v)?))
                }
                Err(e) => Err(e),
            }
        }
        "delete_external_mcp_server" => match req_str(params, &["id"]) {
            Ok(id) => {
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || {
                    delete_external_mcp_server_in_dir(&data_dir, &id)
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r.map_err(|e| anyhow!(e)))
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "probe_external_mcp_server" => match req_str(params, &["id"]) {
            Ok(id) => {
                let data_dir = kernel.store.data_dir().clone();
                probe_external_mcp_server_in_dir(&data_dir, &id)
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "import_external_mcp_configs" => {
            let data_dir = kernel.store.data_dir().clone();
            tokio::task::spawn_blocking(move || {
                let paths = default_external_mcp_config_paths();
                import_external_mcp_configs_from_paths(&data_dir, &paths)
            })
            .await
            .map_err(|e| anyhow!(e))
            .and_then(|r| r.map_err(|e| anyhow!(e)))
            .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "get_extended_settings" => {
            let data_dir = kernel.store.data_dir().clone();
            tokio::task::spawn_blocking(move || load_extended_settings(&data_dir))
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r.map_err(|e| anyhow!(e)))
                .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "update_extended_settings" => {
            let settings = params
                .get("settings")
                .cloned()
                .unwrap_or_else(|| params.clone());
            let data_dir = kernel.store.data_dir().clone();
            tokio::task::spawn_blocking(move || {
                update_extended_settings_in_dir(&data_dir, settings)
            })
            .await
            .map_err(|e| anyhow!(e))
            .and_then(|r| r.map_err(|e| anyhow!(e)))
            .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "list_rules_and_skills" => {
            let repo_path = opt_str(params, &["repoPath", "repo_path"]);
            tokio::task::spawn_blocking(move || {
                let home = dirs::home_dir();
                list_rules_and_skills_in(repo_path.as_deref(), home.as_deref())
            })
            .await
            .map_err(|e| anyhow!(e))
            .and_then(|r| r.map_err(|e| anyhow!(e)))
            .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "read_rule_or_skill" => match req_str(params, &["path"]) {
            Ok(path) => {
                let repo_path = opt_str(params, &["repoPath", "repo_path"]);
                read_rule_or_skill_cmd(kernel, path, repo_path)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "save_rule_or_skill" => match (req_str(params, &["path"]), req_str(params, &["content"])) {
            (Ok(path), Ok(content)) => {
                let repo_path = opt_str(params, &["repoPath", "repo_path"]);
                save_rule_or_skill_cmd(kernel, path, content, repo_path)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "list_lifecycle_hooks" => {
            let repo_id = opt_str(params, &["repoId", "repo_id"]);
            let data_dir = kernel.store.data_dir().clone();
            tokio::task::spawn_blocking(move || {
                list_lifecycle_hooks_in_dir(&data_dir, repo_id.as_deref())
            })
            .await
            .map_err(|e| anyhow!(e))
            .and_then(|r| r.map_err(|e| anyhow!(e)))
            .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "upsert_lifecycle_hook" => {
            match parse_arg::<UpsertLifecycleHookRequest>(params, &["req"]) {
                Ok(req) => {
                    let data_dir = kernel.store.data_dir().clone();
                    tokio::task::spawn_blocking(move || {
                        upsert_lifecycle_hook_in_dir(&data_dir, req)
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r.map_err(|e| anyhow!(e)))
                    .and_then(|v| Ok(serde_json::to_value(v)?))
                }
                Err(e) => Err(e),
            }
        }
        "delete_lifecycle_hook" => match req_str(params, &["id"]) {
            Ok(id) => {
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || delete_lifecycle_hook_in_dir(&data_dir, &id))
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r.map_err(|e| anyhow!(e)))
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "hooks_list_recent_runs" => match opt_usize(params, &["limit"]) {
            Ok(limit) => serde_json::to_value(recent_hook_runs(limit)).map_err(Into::into),
            Err(e) => Err(e),
        },
        _ => return None,
    };
    Some(res)
}
