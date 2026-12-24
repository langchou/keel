use crate::types::{
    AcpEngineOverride, AppSettings, CustomAcpAgent, EngineId, GlobalAgent, MemoryProjects,
    MemoryScope, PermissionMode, ThemeId, DEFAULT_UPDATE_GITEA_REPO, DEFAULT_UPDATE_GITEA_URL,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ConfigToml {
    #[serde(default = "default_theme")]
    theme: ThemeId,
    #[serde(default = "default_editor")]
    default_editor: String,
    #[serde(default = "default_true")]
    auto_internal_align: bool,
    #[serde(default)]
    permission_mode: Option<PermissionMode>,
    #[serde(default = "default_engine")]
    default_engine: EngineId,
    #[serde(default)]
    acp_overrides: HashMap<String, AcpOverrideToml>,
    #[serde(default)]
    custom_acp_agents: Vec<CustomAcpAgentToml>,
    #[serde(default = "default_true")]
    auto_check_updates: bool,
    #[serde(default)]
    auto_install_updates: bool,
    #[serde(default = "default_update_gitea_url")]
    update_gitea_url: String,
    #[serde(default = "default_update_gitea_repo")]
    update_gitea_repo: String,
    #[serde(default, skip_serializing)]
    update_gitea_token: Option<String>,
    #[serde(default)]
    update_include_prerelease: bool,
    #[serde(default)]
    push_webhook_url: Option<String>,
    #[serde(default = "default_true")]
    queue_follow_ups_while_busy: bool,
    #[serde(default)]
    embedded_kernel_fallback: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AcpOverrideToml {
    engine_id: EngineId,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    binary_path: String,
    #[serde(default)]
    extra_args: Vec<String>,
    #[serde(default)]
    env: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CustomAcpAgentToml {
    id: String,
    name: String,
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: HashMap<String, String>,
    #[serde(default = "default_true")]
    enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentToml {
    #[serde(default)]
    pub id: String,
    pub handle: String,
    pub name: String,
    #[serde(default = "default_engine")]
    pub engine: EngineId,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub auto_trigger: Option<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub global_memory_enabled: Option<bool>,
    #[serde(default)]
    pub memory_scope: Option<MemoryScope>,
    #[serde(default)]
    pub memory_projects: Option<MemoryProjects>,
}

fn default_theme() -> ThemeId {
    ThemeId::Geist
}

fn default_editor() -> String {
    "Zed".into()
}

fn default_engine() -> EngineId {
    EngineId::Agy
}

fn default_true() -> bool {
    true
}

fn default_update_gitea_url() -> String {
    DEFAULT_UPDATE_GITEA_URL.to_string()
}

fn default_update_gitea_repo() -> String {
    DEFAULT_UPDATE_GITEA_REPO.to_string()
}

pub fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("config.toml")
}

pub fn agents_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("agents")
}

pub fn normalize_handle(handle: &str) -> String {
    let trimmed = handle.trim();
    if trimmed.is_empty() {
        return "@agent".into();
    }
    if trimmed.starts_with('@') {
        trimmed.to_string()
    } else {
        format!("@{trimmed}")
    }
}

pub fn safe_handle_filename(handle: &str) -> String {
    let stripped = handle.trim().trim_start_matches('@').to_lowercase();
    let mut out = String::with_capacity(stripped.len());
    for ch in stripped.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let cleaned = out.trim_matches('-').to_string();
    if cleaned.is_empty() {
        "agent".into()
    } else {
        cleaned
    }
}

pub fn agent_toml_path(data_dir: &Path, handle: &str) -> PathBuf {
    agents_dir(data_dir).join(format!("{}.toml", safe_handle_filename(handle)))
}

pub fn write_config_toml(data_dir: &Path, settings: &AppSettings) -> Result<()> {
    let acp_overrides = settings
        .acp_overrides
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                AcpOverrideToml {
                    engine_id: v.engine_id,
                    enabled: v.enabled,
                    binary_path: v.binary_path.clone(),
                    extra_args: v.extra_args.clone(),
                    env: v.env.clone(),
                },
            )
        })
        .collect();

    let custom_acp_agents = settings
        .custom_acp_agents
        .iter()
        .map(|a| CustomAcpAgentToml {
            id: a.id.clone(),
            name: a.name.clone(),
            command: a.command.clone(),
            args: a.args.clone(),
            env: a.env.clone(),
            enabled: a.enabled,
        })
        .collect();

    let payload = ConfigToml {
        theme: settings.theme.clone(),
        default_editor: settings.default_editor.clone(),
        auto_internal_align: settings.auto_internal_align,
        permission_mode: Some(settings.permission_mode),
        default_engine: settings.default_engine,
        acp_overrides,
        custom_acp_agents,
        auto_check_updates: settings.auto_check_updates,
        auto_install_updates: settings.auto_install_updates,
        update_gitea_url: if settings.update_gitea_url.trim().is_empty() {
            default_update_gitea_url()
        } else {
            settings.update_gitea_url.trim().to_string()
        },
        update_gitea_repo: if settings.update_gitea_repo.trim().is_empty() {
            default_update_gitea_repo()
        } else {
            settings.update_gitea_repo.trim().to_string()
        },
        // Never write Gitea access tokens in plaintext to config.toml; persisted in SQLite.
        update_gitea_token: None,
        update_include_prerelease: settings.update_include_prerelease,
        push_webhook_url: settings
            .push_webhook_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        queue_follow_ups_while_busy: settings.queue_follow_ups_while_busy,
        embedded_kernel_fallback: settings.embedded_kernel_fallback,
    };

    let toml_text = toml::to_string_pretty(&payload).context("serialize config.toml")?;
    let header = "# Keel Configuration (~/.keel/config.toml)\n# Changes here sync bidirectionally with ~/.keel/keel.db on startup.\n\n";
    let path = config_path(data_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, format!("{header}{toml_text}"))
        .with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

pub fn read_config_toml(data_dir: &Path) -> Result<Option<AppSettings>> {
    let path = config_path(data_dir);
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)
        .with_context(|| format!("read {}", path.display()))?;
    let parsed: ConfigToml =
        toml::from_str(&raw).with_context(|| format!("parse {}", path.display()))?;

    let acp_overrides = parsed
        .acp_overrides
        .into_iter()
        .map(|(k, v)| {
            (
                k,
                AcpEngineOverride {
                    engine_id: v.engine_id,
                    enabled: v.enabled,
                    binary_path: v.binary_path,
                    extra_args: v.extra_args,
                    env: v.env,
                },
            )
        })
        .collect();

    let custom_acp_agents = parsed
        .custom_acp_agents
        .into_iter()
        .map(|a| CustomAcpAgent {
            id: a.id,
            name: a.name,
            command: a.command,
            args: a.args,
            env: a.env,
            enabled: a.enabled,
        })
        .collect();

    let permission_mode = parsed.permission_mode.unwrap_or_else(|| {
        if parsed.auto_internal_align {
            PermissionMode::AutoEdits
        } else {
            PermissionMode::Supervised
        }
    });

    Ok(Some(AppSettings {
        theme: parsed.theme,
        default_editor: parsed.default_editor,
        auto_internal_align: permission_mode != PermissionMode::Supervised,
        permission_mode,
        default_engine: parsed.default_engine,
        acp_overrides,
        custom_acp_agents,
        auto_check_updates: parsed.auto_check_updates,
        auto_install_updates: parsed.auto_install_updates,
        update_gitea_url: if parsed.update_gitea_url.trim().is_empty() {
            default_update_gitea_url()
        } else {
            parsed.update_gitea_url.trim().to_string()
        },
        update_gitea_repo: if parsed.update_gitea_repo.trim().is_empty() {
            default_update_gitea_repo()
        } else {
            parsed.update_gitea_repo.trim().to_string()
        },
        update_gitea_token: parsed
            .update_gitea_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        update_include_prerelease: parsed.update_include_prerelease,
        push_webhook_url: parsed
            .push_webhook_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        queue_follow_ups_while_busy: parsed.queue_follow_ups_while_busy,
        embedded_kernel_fallback: parsed.embedded_kernel_fallback,
        data_dir: data_dir.display().to_string(),
        config_path: path.display().to_string(),
    }))
}

pub fn write_agent_toml(data_dir: &Path, agent: &GlobalAgent) -> Result<PathBuf> {
    let dir = agents_dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    let path = agent_toml_path(data_dir, &agent.handle);
    let payload = AgentToml {
        id: agent.id.clone(),
        handle: normalize_handle(&agent.handle),
        name: agent.name.clone(),
        engine: agent.engine,
        role: agent.role.clone(),
        instructions: agent.instructions.clone(),
        auto_trigger: agent.auto_trigger.clone(),
        skills: agent.skills.clone(),
        global_memory_enabled: Some(agent.memory_scope == MemoryScope::Global),
        memory_scope: Some(agent.memory_scope.clone()),
        memory_projects: Some(agent.memory_projects.clone()),
    };
    let toml_text = toml::to_string_pretty(&payload).context("serialize agent toml")?;
    let header = format!(
        "# Keel Global Specialist Agent ({})\n# Edit directly or manage inside Keel -> 智能体.\n\n",
        payload.handle
    );
    std::fs::write(&path, format!("{header}{toml_text}"))
        .with_context(|| format!("write {}", path.display()))?;
    Ok(path)
}

pub fn remove_agent_toml(data_dir: &Path, handle: &str) -> Result<()> {
    let path = agent_toml_path(data_dir, handle);
    if path.exists() {
        std::fs::remove_file(&path)
            .with_context(|| format!("remove {}", path.display()))?;
    }
    Ok(())
}

pub fn read_all_agent_tomls(data_dir: &Path) -> Result<Vec<GlobalAgent>> {
    let dir = agents_dir(data_dir);
    if !dir.exists() {
        return Ok(vec![]);
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("toml"))
        .collect();
    entries.sort();

    let mut agents = Vec::new();
    for path in entries {
        let raw = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!("Skipping unreadable agent file {}: {err}", path.display());
                continue;
            }
        };
        let parsed: AgentToml = match toml::from_str(&raw) {
            Ok(v) => v,
            Err(err) => {
                tracing::warn!("Skipping invalid agent toml {}: {err}", path.display());
                continue;
            }
        };
        let handle = normalize_handle(&parsed.handle);
        let id = if parsed.id.trim().is_empty() {
            format!("agent-{}", safe_handle_filename(&handle))
        } else {
            parsed.id.trim().to_string()
        };
        let memory_scope = match parsed.memory_scope {
            Some(scope) => scope,
            None => match parsed.global_memory_enabled {
                Some(true) => MemoryScope::Global,
                _ => MemoryScope::Project,
            },
        };
        let memory_projects = parsed.memory_projects.unwrap_or_else(MemoryProjects::all);
        let global_memory_enabled = memory_scope == MemoryScope::Global;

        agents.push(GlobalAgent {
            id,
            handle,
            name: parsed.name,
            engine: parsed.engine,
            role: parsed.role,
            instructions: parsed.instructions,
            auto_trigger: parsed.auto_trigger.filter(|s| !s.trim().is_empty()),
            skills: parsed.skills,
            global_memory_enabled,
            memory_scope,
            memory_projects,
            memory_items: vec![],
        });
    }
    Ok(agents)
}
