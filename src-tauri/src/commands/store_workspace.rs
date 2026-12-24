#[cfg(feature = "desktop-gui")]
use crate::state::AppState;
#[cfg(feature = "desktop-gui")]
use crate::traits::StoreApi;
#[cfg(feature = "desktop-gui")]
use crate::types::{
    AgentMemoryItem, AppSettings, BootstrapState, CreateGlobalAgentRequest, CreatePrRequest,
    CreatePrResponse, CreateThreadRequest, GitDiffResponse, GlobalAgent, InitLocalProjectRequest,
    InlineNote, KeelExtension, LivingArtifact, MemoryQueryRequest, MemoryUpsertRequest,
    ProjectRun, PtyInfo, PtySpawnRequest, RepoWorkspace, StreamItem, ThreadUiMetaPatch,
    UpdateGlobalAgentRequest, WorktreeInfo,
};
use crate::types::{LocalDirEntry, LocalFilePreviewResponse, PromptAttachment};
#[cfg(feature = "desktop-gui")]
use tauri::State;

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn bootstrap_state(state: State<'_, AppState>) -> Result<BootstrapState, String> {
    state
        .embedded_kernel()?
        .bootstrap_state()
        .await
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Result<AppSettings, String> {
    state
        .embedded_kernel()?
        .store
        .get_settings()
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_store_workspace::update_settings_cmd(kernel, settings)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn list_repos(state: State<'_, AppState>) -> Result<Vec<RepoWorkspace>, String> {
    state
        .embedded_kernel()?
        .store
        .list_repos()
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn add_repo(
    state: State<'_, AppState>,
    name: String,
    path: String,
) -> Result<RepoWorkspace, String> {
    state
        .embedded_kernel()?
        .store
        .add_repo(name, path)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn remove_repo(state: State<'_, AppState>, repo_id: String) -> Result<(), String> {
    state
        .embedded_kernel()?
        .store
        .remove_repo(&repo_id)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn set_repo_firewall(
    state: State<'_, AppState>,
    repo_id: String,
    firewall: bool,
) -> Result<RepoWorkspace, String> {
    state
        .embedded_kernel()?
        .store
        .set_repo_firewall(&repo_id, firewall)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn init_local_project(
    state: State<'_, AppState>,
    req: InitLocalProjectRequest,
) -> Result<RepoWorkspace, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_store_workspace::init_local_project_cmd(kernel, req)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn list_threads(state: State<'_, AppState>) -> Result<Vec<ProjectRun>, String> {
    state
        .embedded_kernel()?
        .store
        .list_threads()
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn get_thread(
    state: State<'_, AppState>,
    thread_id: String,
) -> Result<Option<ProjectRun>, String> {
    state
        .embedded_kernel()?
        .store
        .get_thread(&thread_id)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn create_thread(
    state: State<'_, AppState>,
    req: CreateThreadRequest,
) -> Result<ProjectRun, String> {
    state
        .embedded_kernel()?
        .store
        .create_thread(req)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn save_thread(state: State<'_, AppState>, thread: ProjectRun) -> Result<(), String> {
    state
        .embedded_kernel()?
        .store
        .save_thread(&thread)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn patch_thread_ui_meta(
    state: State<'_, AppState>,
    thread_id: String,
    patch: ThreadUiMetaPatch,
) -> Result<(), String> {
    state
        .embedded_kernel()?
        .store
        .patch_thread_ui_meta(&thread_id, &patch)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn delete_thread(state: State<'_, AppState>, thread_id: String) -> Result<(), String> {
    let kernel = state.embedded_kernel()?;
    kernel
        .store
        .delete_thread(&thread_id)
        .map_err(|e| e.to_string())?;
    kernel.pending_approvals.clear_thread(&thread_id);
    Ok(())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn append_stream_item(
    state: State<'_, AppState>,
    thread_id: String,
    item: StreamItem,
) -> Result<(), String> {
    state
        .embedded_kernel()?
        .store
        .append_stream_item(&thread_id, item)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn publish_artifact(
    state: State<'_, AppState>,
    thread_id: String,
    artifact: LivingArtifact,
) -> Result<LivingArtifact, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_store_workspace::publish_artifact_cmd(
        kernel,
        &thread_id,
        artifact,
    )
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn resolve_decision(
    state: State<'_, AppState>,
    thread_id: String,
    decision_id: String,
    option_id: String,
) -> Result<Option<ProjectRun>, String> {
    state
        .embedded_kernel()?
        .store
        .resolve_decision(&thread_id, &decision_id, &option_id)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn add_inline_note(
    state: State<'_, AppState>,
    thread_id: String,
    note: InlineNote,
) -> Result<InlineNote, String> {
    state
        .embedded_kernel()?
        .store
        .add_inline_note(&thread_id, note)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn mark_notes_dispatched(state: State<'_, AppState>, thread_id: String) -> Result<usize, String> {
    state
        .embedded_kernel()?
        .store
        .mark_notes_dispatched(&thread_id)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn list_global_agents(state: State<'_, AppState>) -> Result<Vec<GlobalAgent>, String> {
    state
        .embedded_kernel()?
        .store
        .list_global_agents()
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn create_global_agent(
    state: State<'_, AppState>,
    req: CreateGlobalAgentRequest,
) -> Result<GlobalAgent, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_store_workspace::create_global_agent_cmd(kernel, req)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn update_global_agent(
    state: State<'_, AppState>,
    req: UpdateGlobalAgentRequest,
) -> Result<GlobalAgent, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_store_workspace::update_global_agent_cmd(kernel, req)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn delete_global_agent(state: State<'_, AppState>, agent_id: String) -> Result<(), String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_store_workspace::delete_global_agent_cmd(
        kernel,
        &agent_id,
    )
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn query_memories(
    state: State<'_, AppState>,
    req: MemoryQueryRequest,
) -> Result<Vec<AgentMemoryItem>, String> {
    state
        .embedded_kernel()?
        .store
        .query_memories(&req)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn upsert_memory(
    state: State<'_, AppState>,
    req: MemoryUpsertRequest,
) -> Result<AgentMemoryItem, String> {
    state
        .embedded_kernel()?
        .store
        .upsert_memory(&req)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn delete_memory(state: State<'_, AppState>, memory_id: String) -> Result<(), String> {
    state
        .embedded_kernel()?
        .store
        .delete_memory(&memory_id)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn toggle_memory(
    state: State<'_, AppState>,
    memory_id: String,
    enabled: bool,
) -> Result<AgentMemoryItem, String> {
    state
        .embedded_kernel()?
        .store
        .toggle_memory(&memory_id, enabled)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn list_extensions(state: State<'_, AppState>) -> Result<Vec<KeelExtension>, String> {
    state
        .embedded_kernel()?
        .extensions
        .list()
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn toggle_extension_install(
    state: State<'_, AppState>,
    ext_id: String,
    installed: bool,
) -> Result<KeelExtension, String> {
    state
        .embedded_kernel()?
        .extensions
        .set_installed(&ext_id, installed)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn toggle_extension_connect(
    state: State<'_, AppState>,
    ext_id: String,
    connected: bool,
) -> Result<KeelExtension, String> {
    state
        .embedded_kernel()?
        .extensions
        .set_connected(&ext_id, connected)
        .map_err(|e| e.to_string())
}

/* ── Git Worktree / Diff / Editor / PR / Lazy PTY ── */

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn worktree_list(
    state: State<'_, AppState>,
    repo_path: String,
) -> Result<Vec<WorktreeInfo>, String> {
    let workspace = state.embedded_kernel()?.workspace.clone();
    tokio::task::spawn_blocking(move || workspace.list_worktrees(&repo_path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn worktree_create(
    state: State<'_, AppState>,
    repo_path: String,
    branch: String,
    base_ref: Option<String>,
) -> Result<WorktreeInfo, String> {
    let workspace = state.embedded_kernel()?.workspace.clone();
    tokio::task::spawn_blocking(move || {
        workspace.create_worktree(&repo_path, &branch, base_ref.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn worktree_remove(
    state: State<'_, AppState>,
    repo_path: String,
    worktree_path: String,
    force: Option<bool>,
) -> Result<(), String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_git_files::worktree_remove_cmd(
        kernel,
        repo_path,
        worktree_path,
        force.unwrap_or(false),
    )
    .await
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn git_diff_summary(
    state: State<'_, AppState>,
    repo_path: String,
) -> Result<GitDiffResponse, String> {
    let workspace = state.embedded_kernel()?.workspace.clone();
    tokio::task::spawn_blocking(move || workspace.git_diff(&repo_path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn git_create_pr(
    state: State<'_, AppState>,
    req: CreatePrRequest,
) -> Result<CreatePrResponse, String> {
    let workspace = state.embedded_kernel()?.workspace.clone();
    tokio::task::spawn_blocking(move || workspace.create_pr(req))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn open_in_editor(
    path: String,
    editor: String,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || crate::workspace::editor::open_in_editor(&path, &editor))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn pty_spawn(state: State<'_, AppState>, req: PtySpawnRequest) -> Result<PtyInfo, String> {
    state
        .embedded_kernel()?
        .workspace
        .pty_spawn(req)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn pty_write(
    state: State<'_, AppState>,
    session_key: String,
    data: String,
) -> Result<(), String> {
    state
        .embedded_kernel()?
        .workspace
        .pty_write(&session_key, &data)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn pty_resize(
    state: State<'_, AppState>,
    session_key: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    state
        .embedded_kernel()?
        .workspace
        .pty_resize(&session_key, cols, rows)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn pty_kill(state: State<'_, AppState>, session_key: String) -> Result<(), String> {
    state
        .embedded_kernel()?
        .workspace
        .pty_kill(&session_key)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn pty_snapshot(state: State<'_, AppState>, session_key: String) -> Result<Option<String>, String> {
    Ok(state.embedded_kernel()?.workspace.pty_snapshot(&session_key))
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn pty_list(state: State<'_, AppState>) -> Result<Vec<PtyInfo>, String> {
    Ok(state.embedded_kernel()?.workspace.pty_list())
}

/* ── Prompt Attachments: Path-Only Local Files & Local Image Staging ── */

const MAX_ATTACHMENT_IMAGE_BYTES: usize = 20 * 1024 * 1024;

pub(crate) fn inspect_local_paths_metadata(paths: &[String]) -> Vec<PromptAttachment> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for raw in paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() || !seen.insert(trimmed.to_string()) {
            continue;
        }
        let p = std::path::Path::new(trimmed);
        // Metadata only — NEVER reads file content for path references!
        let is_directory = std::fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false);
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(trimmed)
            .to_string();
        let mime_type = if is_directory {
            None
        } else {
            crate::acp::guess_image_mime_from_path(p).map(str::to_string)
        };
        let kind = if mime_type.is_some() { "image" } else { "file" }.to_string();
        out.push(PromptAttachment {
            id: format!("att-{}", &uuid::Uuid::new_v4().to_string()[..8]),
            kind,
            path: trimmed.to_string(),
            name,
            mime_type,
            is_directory,
            image_index: None,
        });
    }
    out
}

pub(crate) fn save_pasted_image_to_dir(
    data_dir: &std::path::Path,
    base64_data: &str,
    mime_type: &str,
) -> Result<PromptAttachment, String> {
    use base64::Engine as _;

    let normalized_mime = mime_type.trim().to_ascii_lowercase();
    let (ext, final_mime) = match normalized_mime.as_str() {
        "image/jpeg" | "image/jpg" => ("jpg", "image/jpeg"),
        "image/webp" => ("webp", "image/webp"),
        "image/gif" => ("gif", "image/gif"),
        "image/bmp" => ("bmp", "image/bmp"),
        _ => ("png", "image/png"),
    };

    let raw_b64 = base64_data
        .trim()
        .split_once(";base64,")
        .map(|(_, rest)| rest)
        .unwrap_or(base64_data.trim());

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(raw_b64)
        .map_err(|e| format!("无法解码粘贴图片：{e}"))?;

    if bytes.is_empty() {
        return Err("粘贴图片内容为空".to_string());
    }
    if bytes.len() > MAX_ATTACHMENT_IMAGE_BYTES {
        return Err(format!(
            "图片体积超出限制（最大 {} MB）",
            MAX_ATTACHMENT_IMAGE_BYTES / (1024 * 1024)
        ));
    }

    let attachments_dir = data_dir.join("attachments");
    std::fs::create_dir_all(&attachments_dir)
        .map_err(|e| format!("无法创建图片缓存目录：{e}"))?;

    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let short_id = &uuid::Uuid::new_v4().to_string()[..6];
    let name = format!("paste-{ts}-{short_id}.{ext}");
    let full_path = attachments_dir.join(&name);

    std::fs::write(&full_path, &bytes).map_err(|e| format!("保存粘贴图片失败：{e}"))?;

    Ok(PromptAttachment {
        id: format!("att-{}", &uuid::Uuid::new_v4().to_string()[..8]),
        kind: "image".to_string(),
        path: full_path.display().to_string(),
        name,
        mime_type: Some(final_mime.to_string()),
        is_directory: false,
        image_index: None,
    })
}

pub(crate) fn read_image_preview_from_path(path: &str) -> Result<String, String> {
    use base64::Engine as _;

    let p = std::path::Path::new(path.trim());
    let mime = crate::acp::guess_image_mime_from_path(p)
        .ok_or_else(|| "仅支持预览常见图片格式 (png/jpg/webp/gif/bmp)".to_string())?;
    let meta = std::fs::metadata(p).map_err(|e| format!("无法读取图片信息：{e}"))?;
    if !meta.is_file() {
        return Err("目标路径不是文件".to_string());
    }
    if meta.len() as usize > MAX_ATTACHMENT_IMAGE_BYTES {
        return Err("图片超过预览大小上限".to_string());
    }
    let bytes = std::fs::read(p).map_err(|e| format!("无法读取图片文件：{e}"))?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(format!("data:{mime};base64,{encoded}"))
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn inspect_local_paths(paths: Vec<String>) -> Result<Vec<PromptAttachment>, String> {
    Ok(inspect_local_paths_metadata(&paths))
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn save_pasted_image(
    state: State<'_, AppState>,
    base64_data: String,
    mime_type: String,
) -> Result<PromptAttachment, String> {
    save_pasted_image_to_dir(&state.data_dir, &base64_data, &mime_type)
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn read_image_preview(path: String) -> Result<String, String> {
    read_image_preview_from_path(&path)
}

/* ── In-App Right-Panel Local File Preview ── */

const MAX_TEXT_PREVIEW_BYTES: usize = 512 * 1024;
const MAX_DIR_PREVIEW_ENTRIES: usize = 200;

fn parse_line_range_token(token: &str) -> Option<(usize, Option<usize>)> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean = trimmed
        .strip_prefix('L')
        .or_else(|| trimmed.strip_prefix('l'))
        .unwrap_or(trimmed);
    if let Some((a, b)) = clean.split_once('-') {
        let start = a.trim().parse::<usize>().ok().filter(|&n| n > 0)?;
        let b_clean = b
            .trim()
            .strip_prefix('L')
            .or_else(|| b.trim().strip_prefix('l'))
            .unwrap_or(b.trim());
        let end = b_clean.parse::<usize>().ok().filter(|&n| n >= start);
        return Some((start, end));
    }
    let start = clean.parse::<usize>().ok().filter(|&n| n > 0)?;
    Some((start, Some(start)))
}

pub(crate) fn split_path_and_lines(raw: &str) -> (String, Option<usize>, Option<usize>) {
    let trimmed = raw.trim();
    let without_scheme = trimmed
        .strip_prefix("file://")
        .or_else(|| trimmed.strip_prefix("FILE://"))
        .unwrap_or(trimmed);

    // 1. `#L10-L20` or `#L10` hash fragment
    if let Some((path_part, frag)) = without_scheme.split_once('#') {
        if let Some((start, end)) = parse_line_range_token(frag) {
            return (path_part.to_string(), Some(start), end);
        }
        return (path_part.to_string(), None, None);
    }

    // 2. Trailing `:10-20` or `:10` (avoid splitting Windows drive letters like `C:\...`)
    if let Some((path_part, suffix)) = without_scheme.rsplit_once(':') {
        if path_part.len() > 1 && !suffix.contains('/') && !suffix.contains('\\') {
            if let Some((start, end)) = parse_line_range_token(suffix) {
                return (path_part.to_string(), Some(start), end);
            }
        }
    }

    (without_scheme.to_string(), None, None)
}

fn resolve_preview_path(clean_path: &str, base_dir: Option<&str>) -> std::path::PathBuf {
    let expanded = if let Some(rest) = clean_path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            home.join(rest)
        } else {
            std::path::PathBuf::from(clean_path)
        }
    } else {
        std::path::PathBuf::from(clean_path)
    };

    if expanded.is_absolute() {
        return expanded;
    }
    if let Some(base) = base_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return std::path::Path::new(base).join(expanded);
    }
    expanded
}

pub(crate) fn read_local_file_preview(
    raw_path: &str,
    base_dir: Option<&str>,
    allowed_roots: &[std::path::PathBuf],
) -> Result<LocalFilePreviewResponse, String> {
    use std::io::Read as _;

    if raw_path.contains('\0') {
        return Err("拒绝访问：文件路径包含非法空字节".to_string());
    }

    let (clean_path, start_line, end_line) = split_path_and_lines(raw_path);
    if clean_path.trim().is_empty() {
        return Err("文件路径为空".to_string());
    }

    let resolved_str = {
        let candidate = resolve_preview_path(&clean_path, base_dir);
        candidate.to_string_lossy().into_owned()
    };
    let canonical =
        crate::workspace::path_guard::validate_workspace_path(allowed_roots, &resolved_str, false)?;
    let meta = std::fs::metadata(&canonical)
        .map_err(|e| format!("无法访问文件 {}：{e}", canonical.display()))?;

    let name = canonical
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| canonical.display().to_string());
    let ext = canonical
        .extension()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let display_path = canonical.display().to_string();

    if meta.is_dir() {
        let tcc_filter = crate::workspace::path_guard::TccPathFilter::from_system();
        if tcc_filter.is_unsafe_scan_root(&canonical) {
            return Err(format!(
                "拒绝预览系统根目录、用户主目录 ($HOME) 或 macOS 隐私媒体库目录：{}",
                canonical.display()
            ));
        }
        let walk_guard = tcc_filter.for_walk(&canonical);
        let mut entries = Vec::new();
        let mut truncated = false;
        let read_dir = std::fs::read_dir(&canonical)
            .map_err(|e| format!("无法读取目录 {}：{e}", canonical.display()))?;
        for item in read_dir.flatten() {
            let entry_path = item.path();
            let entry_name = item.file_name().to_string_lossy().to_string();
            if walk_guard.should_skip_entry(&entry_path, &entry_name) {
                continue;
            }
            if item.file_type().is_ok_and(|ft| ft.is_symlink())
                && walk_guard.is_symlink_target_tcc_protected(&entry_path)
            {
                continue;
            }
            let entry_meta = item.metadata().ok();
            let is_dir = entry_meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
            let entry_size = entry_meta.as_ref().map(|m| m.len()).unwrap_or(0);
            entries.push(LocalDirEntry {
                name: entry_name,
                path: entry_path.display().to_string(),
                is_directory: is_dir,
                size: entry_size,
            });
        }
        entries.sort_by(|a, b| {
            b.is_directory
                .cmp(&a.is_directory)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        if entries.len() > MAX_DIR_PREVIEW_ENTRIES {
            entries.truncate(MAX_DIR_PREVIEW_ENTRIES);
            truncated = true;
        }
        return Ok(LocalFilePreviewResponse {
            path: display_path,
            name,
            ext,
            kind: "directory".to_string(),
            content: None,
            entries,
            size: meta.len(),
            line_count: 0,
            truncated,
            start_line: None,
            end_line: None,
            etag: None,
        });
    }

    let file_etag = Some(crate::commands::file_explorer::compute_file_etag(&meta));

    if crate::acp::guess_image_mime_from_path(&canonical).is_some() {
        let data_uri = read_image_preview_from_path(&display_path)?;
        return Ok(LocalFilePreviewResponse {
            path: display_path,
            name,
            ext,
            kind: "image".to_string(),
            content: Some(data_uri),
            entries: Vec::new(),
            size: meta.len(),
            line_count: 0,
            truncated: false,
            start_line: None,
            end_line: None,
            etag: file_etag,
        });
    }

    let file = std::fs::File::open(&canonical)
        .map_err(|e| format!("无法打开文件 {}：{e}", canonical.display()))?;
    let mut buf = Vec::with_capacity((meta.len() as usize).min(MAX_TEXT_PREVIEW_BYTES + 1));
    file.take((MAX_TEXT_PREVIEW_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取文件失败：{e}"))?;

    let truncated = buf.len() > MAX_TEXT_PREVIEW_BYTES;
    if truncated {
        buf.truncate(MAX_TEXT_PREVIEW_BYTES);
    }

    let probe_len = buf.len().min(8192);
    if buf[..probe_len].contains(&0) {
        return Ok(LocalFilePreviewResponse {
            path: display_path,
            name,
            ext,
            kind: "binary".to_string(),
            content: None,
            entries: Vec::new(),
            size: meta.len(),
            line_count: 0,
            truncated: false,
            start_line,
            end_line,
            etag: file_etag,
        });
    }

    let text = match std::str::from_utf8(&buf) {
        Ok(valid) => valid.to_string(),
        Err(err) if truncated && err.valid_up_to() > 0 => {
            String::from_utf8_lossy(&buf[..err.valid_up_to()]).to_string()
        }
        Err(_) => {
            return Ok(LocalFilePreviewResponse {
                path: display_path,
                name,
                ext,
                kind: "binary".to_string(),
                content: None,
                entries: Vec::new(),
                size: meta.len(),
                line_count: 0,
                truncated: false,
                start_line,
                end_line,
                etag: file_etag,
            });
        }
    };

    let line_count = if text.is_empty() {
        0
    } else {
        text.lines().count()
    };
    let kind = if matches!(ext.as_str(), "md" | "markdown" | "mdx") {
        "markdown"
    } else {
        "code"
    };

    Ok(LocalFilePreviewResponse {
        path: display_path,
        name,
        ext,
        kind: kind.to_string(),
        content: Some(text),
        entries: Vec::new(),
        size: meta.len(),
        line_count,
        truncated,
        start_line,
        end_line,
        etag: file_etag,
    })
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn read_local_file(
    state: State<'_, AppState>,
    path: String,
    base_dir: Option<String>,
) -> Result<LocalFilePreviewResponse, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_store_workspace::read_local_file_cmd(
        kernel,
        path,
        base_dir,
    )
    .await
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn get_starter_prompts(
    state: State<'_, AppState>,
    req: crate::starter_prompts::GetStarterPromptsRequest,
) -> Result<crate::starter_prompts::StarterPromptsResponse, String> {
    let store = state.embedded_kernel()?.store.clone();
    tokio::task::spawn_blocking(move || crate::starter_prompts::build_starter_prompts(&store, &req))
        .await
        .map_err(|e| e.to_string())
}

/* ── Safe External Browser Preview for HTML / SVG Artifacts ── */

#[cfg(any(feature = "desktop-gui", test))]
const MAX_ARTIFACT_PREVIEW_BYTES: usize = 16 * 1024 * 1024;
#[cfg(any(feature = "desktop-gui", test))]
const MAX_ARTIFACT_PREVIEW_FILES: usize = 24;
#[cfg(any(feature = "desktop-gui", test))]
const ARTIFACT_PREVIEW_DIR_NAME: &str = "artifact-previews";
#[cfg(any(feature = "desktop-gui", test))]
const ARTIFACT_SVG_PREVIEW_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; object-src 'none'; base-uri 'none'; form-action 'none';";

#[cfg(any(feature = "desktop-gui", test))]
fn escape_html_text(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len().saturating_add(input.len() / 5));
    let mut last = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        let escaped = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&#39;",
            _ => continue,
        };
        if i > last {
            out.push_str(&input[last..i]);
        }
        out.push_str(escaped);
        last = i + 1;
    }
    if last < bytes.len() {
        out.push_str(&input[last..]);
    }
    out
}

#[cfg(any(feature = "desktop-gui", test))]
fn sanitize_artifact_slug(raw: &str) -> String {
    let mut slug = String::with_capacity(40);
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if slug.len() >= 40 {
            break;
        }
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    slug.trim_matches('-').to_string()
}

#[cfg(any(feature = "desktop-gui", test))]
fn is_full_html_document(trimmed: &str) -> bool {
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    for _ in 0..32 {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if trimmed[i..].starts_with("<!--") {
            let Some(rel_end) = trimmed[i + 4..].find("-->") else {
                return false;
            };
            i = i + 4 + rel_end + 3;
            continue;
        }
        break;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes
        .get(i..i + 9)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"<!doctype"))
    {
        let mut idx = i + 9;
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx > i + 9
            && bytes
                .get(idx..idx + 4)
                .is_some_and(|b| b.eq_ignore_ascii_case(b"html"))
        {
            let next = bytes.get(idx + 4).copied();
            if matches!(next, None | Some(b'>')) || next.is_some_and(|b| b.is_ascii_whitespace()) {
                return true;
            }
        }
    }
    if bytes
        .get(i..i + 5)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"<html"))
    {
        if let Some(&next) = bytes.get(i + 5) {
            return next == b'>' || next.is_ascii_whitespace();
        }
    }
    false
}

#[cfg(any(feature = "desktop-gui", test))]
fn is_svg_open_tag_at(bytes: &[u8], offset: usize) -> bool {
    if !bytes
        .get(offset..offset + 4)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"<svg"))
    {
        return false;
    }
    match bytes.get(offset + 4).copied() {
        Some(b) if b.is_ascii_whitespace() || b == b'>' => true,
        Some(b'/') => bytes.get(offset + 5).copied() == Some(b'>'),
        _ => false,
    }
}

#[cfg(any(feature = "desktop-gui", test))]
fn scan_svg_close_tag_at(bytes: &[u8], offset: usize) -> Option<usize> {
    if !bytes
        .get(offset..offset + 5)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"</svg"))
    {
        return None;
    }
    let mut i = offset + 5;
    let first = *bytes.get(i)?;
    if first != b'>' && !first.is_ascii_whitespace() {
        return None;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i).copied() == Some(b'>') {
        Some(i + 1)
    } else {
        None
    }
}

#[cfg(any(feature = "desktop-gui", test))]
fn scan_xml_tag_end(bytes: &[u8], tag_start: usize) -> Option<(usize, bool)> {
    let mut i = tag_start + 1;
    let mut quote: Option<u8> = None;
    let mut last_non_ws = 0u8;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => {
                    quote = Some(b);
                    last_non_ws = b;
                }
                b'>' => {
                    return Some((i + 1, last_non_ws == b'/'));
                }
                _ if !b.is_ascii_whitespace() => {
                    last_non_ws = b;
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

#[cfg(any(feature = "desktop-gui", test))]
fn contains_forbidden_meta_tag(svg_markup: &str) -> bool {
    let bytes = svg_markup.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(rel_lt) = svg_markup[i..].find('<') else {
            return false;
        };
        let lt = i + rel_lt;
        if bytes
            .get(lt..lt + 5)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"<meta"))
        {
            match bytes.get(lt + 5).copied() {
                None => return true,
                Some(b) if b.is_ascii_whitespace() || b == b'/' || b == b'>' => return true,
                _ => {}
            }
        }
        i = lt + 1;
    }
    false
}

#[cfg(any(feature = "desktop-gui", test))]
fn extract_svg_markup(source: &str) -> Result<&str, String> {
    let clean = source.strip_prefix('\u{feff}').unwrap_or(source);
    let bytes = clean.as_bytes();
    let mut i = 0usize;

    for _ in 0..32 {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return Err("仅支持有效的 SVG 内容".to_string());
        }
        if bytes
            .get(i..i + 5)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"<?xml"))
        {
            if !bytes
                .get(i + 5)
                .is_some_and(|&b| b.is_ascii_whitespace() || b == b'?')
            {
                return Err("无效的 SVG XML 声明".to_string());
            }
            let Some(rel_end) = clean[i + 5..].find("?>") else {
                return Err("无效的 SVG XML 声明".to_string());
            };
            i = i + 5 + rel_end + 2;
            continue;
        }
        if clean[i..].starts_with("<!--") {
            let Some(rel_end) = clean[i + 4..].find("-->") else {
                return Err("无效的 SVG 注释".to_string());
            };
            i = i + 4 + rel_end + 3;
            continue;
        }
        if bytes
            .get(i..i + 9)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"<!doctype"))
        {
            if !bytes.get(i + 9).is_some_and(|b| b.is_ascii_whitespace()) {
                return Err("无效的 SVG DOCTYPE 声明".to_string());
            }
            let mut idx = i + 9;
            let mut bracket_depth = 0usize;
            let mut quote: Option<u8> = None;
            let mut closed_at = None;
            while idx < bytes.len() {
                let b = bytes[idx];
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else {
                    match b {
                        b'"' | b'\'' => quote = Some(b),
                        b'[' => bracket_depth += 1,
                        b']' if bracket_depth > 0 => bracket_depth -= 1,
                        b'>' if bracket_depth == 0 => {
                            closed_at = Some(idx);
                            break;
                        }
                        _ => {}
                    }
                }
                idx += 1;
            }
            let Some(end) = closed_at else {
                return Err("无效的 SVG DOCTYPE 声明".to_string());
            };
            i = end + 1;
            continue;
        }
        break;
    }

    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if !is_svg_open_tag_at(bytes, i) {
        return Err("仅支持有效的 SVG 内容".to_string());
    }

    let svg_start = i;
    let mut depth = 0usize;
    let mut svg_end: Option<usize> = None;

    while i < bytes.len() {
        let Some(rel_lt) = clean[i..].find('<') else {
            break;
        };
        i += rel_lt;

        if clean[i..].starts_with("<![CDATA[") {
            let Some(rel_end) = clean[i + 9..].find("]]>") else {
                return Err("无效的 SVG CDATA 段落".to_string());
            };
            i = i + 9 + rel_end + 3;
            continue;
        }
        if clean[i..].starts_with("<!--") {
            let Some(rel_end) = clean[i + 4..].find("-->") else {
                return Err("无效的 SVG 注释".to_string());
            };
            i = i + 4 + rel_end + 3;
            continue;
        }
        if clean[i..].starts_with("<?") {
            let Some(rel_end) = clean[i + 2..].find("?>") else {
                return Err("无效的 SVG 处理指令".to_string());
            };
            i = i + 2 + rel_end + 2;
            continue;
        }
        if is_svg_open_tag_at(bytes, i) {
            let Some((end_idx, self_closing)) = scan_xml_tag_end(bytes, i) else {
                return Err("SVG 标签未正确闭合".to_string());
            };
            i = end_idx;
            if self_closing {
                if depth == 0 {
                    svg_end = Some(i);
                    break;
                }
            } else {
                depth += 1;
            }
            continue;
        }
        if let Some(close_end) = scan_svg_close_tag_at(bytes, i) {
            if depth == 0 {
                return Err("SVG 闭合标签不匹配".to_string());
            }
            depth -= 1;
            i = close_end;
            if depth == 0 {
                svg_end = Some(i);
                break;
            }
            continue;
        }

        if bytes
            .get(i + 1)
            .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'/')
        {
            let Some((end_idx, _)) = scan_xml_tag_end(bytes, i) else {
                return Err("SVG 标签未正确闭合".to_string());
            };
            i = end_idx;
            continue;
        }

        i += 1;
    }

    let Some(end) = svg_end else {
        return Err("SVG 根元素未正确闭合".to_string());
    };
    if depth != 0 {
        return Err("SVG 根元素嵌套未闭合".to_string());
    }

    // Reject any non-whitespace, non-comment trailing content after the closing root `</svg>`.
    let mut tail = end;
    while tail < bytes.len() {
        while tail < bytes.len() && bytes[tail].is_ascii_whitespace() {
            tail += 1;
        }
        if tail >= bytes.len() {
            break;
        }
        if clean[tail..].starts_with("<!--") {
            let Some(rel_end) = clean[tail + 4..].find("-->") else {
                return Err("无效的 SVG 尾部注释".to_string());
            };
            tail = tail + 4 + rel_end + 3;
            continue;
        }
        return Err("SVG 根元素后包含非法尾部内容".to_string());
    }

    let svg_markup = &clean[svg_start..end];
    if contains_forbidden_meta_tag(svg_markup) {
        return Err("SVG 内容不允许包含 <meta> 标签".to_string());
    }

    Ok(svg_markup)
}

#[cfg(any(feature = "desktop-gui", test))]
pub(crate) fn build_artifact_preview_document(
    title: &str,
    format: &str,
    source: &str,
    is_light_theme: bool,
) -> Result<String, String> {
    if source.len() > MAX_ARTIFACT_PREVIEW_BYTES {
        return Err(format!(
            "Artifact 体积超过外部预览上限（最大 {} MB）",
            MAX_ARTIFACT_PREVIEW_BYTES / (1024 * 1024)
        ));
    }

    let clean_source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let trimmed = clean_source.trim();
    if trimmed.is_empty() {
        return Err("Artifact 内容为空，无法在浏览器打开".to_string());
    }

    let raw_title = title.trim();
    let safe_title = escape_html_text(if raw_title.is_empty() {
        "Keel Artifact"
    } else {
        raw_title
    });
    let bg = if is_light_theme { "#FFFFFF" } else { "#14141A" };
    let fg = if is_light_theme { "#171717" } else { "#F2F3F5" };
    let link = if is_light_theme { "#0068D6" } else { "#7480F5" };

    // Both HTML and SVG artifacts are wrapped in an isolated static outer shell with a sandboxed
    // `srcdoc` iframe so local `file://` preview pages never run with top-level `file://` origin
    // privileges (blocking sibling file access, top-level OS URI redirects, popups, and forms).
    let (inner_doc, sandbox_attr) = match format.trim().to_ascii_lowercase().as_str() {
        "html" => {
            let doc = if is_full_html_document(trimmed) {
                trimmed.to_string()
            } else {
                format!(
                    "<!doctype html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\" />\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\" />\n<meta name=\"referrer\" content=\"no-referrer\" />\n<title>{safe_title}</title>\n<style>\n*,*::before,*::after{{box-sizing:border-box}}\nbody{{margin:0;padding:24px;font-family:system-ui,-apple-system,sans-serif;background:{bg};color:{fg};font-size:14px;line-height:1.6}}\na{{color:{link}}}\n</style>\n</head>\n<body>\n{clean_source}\n</body>\n</html>\n"
                )
            };
            (doc, "allow-scripts")
        }
        "svg" => {
            let svg_markup = extract_svg_markup(clean_source)?;
            // Double defense-in-depth: inner document enforces strict CSP, and outer static shell
            // renders it inside `<iframe sandbox="" referrerpolicy="no-referrer" srcdoc="...">`
            // so neither `<script>`/`onload` nor `<meta http-equiv="refresh">` can execute or redirect.
            let doc = format!(
                "<!doctype html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\" />\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\" />\n<meta name=\"referrer\" content=\"no-referrer\" />\n<meta http-equiv=\"Content-Security-Policy\" content=\"{ARTIFACT_SVG_PREVIEW_CSP}\" />\n<title>{safe_title}</title>\n<style>\n*,*::before,*::after{{box-sizing:border-box}}\nhtml,body{{margin:0;min-height:100%;background:{bg};color:{fg}}}\n.keel-svg-stage{{min-height:100vh;padding:24px;display:flex;align-items:center;justify-content:center}}\n.keel-svg-stage>svg{{max-width:100%;height:auto;display:block}}\n</style>\n</head>\n<body>\n<main class=\"keel-svg-stage\">\n{svg_markup}\n</main>\n</body>\n</html>\n"
            );
            (doc, "")
        }
        _ => return Err("仅支持在外部浏览器打开 HTML 或 SVG 类型的 Artifact".to_string()),
    };

    let escaped_srcdoc = escape_html_text(&inner_doc);
    Ok(format!(
        "<!doctype html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\" />\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\" />\n<meta name=\"referrer\" content=\"no-referrer\" />\n<title>{safe_title}</title>\n<style>\nhtml,body{{margin:0;padding:0;width:100%;height:100%;overflow:hidden;background:{bg}}}\niframe{{position:fixed;inset:0;width:100%;height:100%;border:0;display:block;background:{bg}}}\n</style>\n</head>\n<body>\n<iframe title=\"{safe_title}\" sandbox=\"{sandbox_attr}\" referrerpolicy=\"no-referrer\" srcdoc=\"{escaped_srcdoc}\"></iframe>\n</body>\n</html>\n"
    ))
}

#[cfg(any(feature = "desktop-gui", test))]
fn prune_artifact_preview_files(
    previews_dir: &std::path::Path,
    keep_path: &std::path::Path,
    max_files: usize,
) {
    let Ok(entries) = std::fs::read_dir(previews_dir) else {
        return;
    };
    let mut candidates: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep_path {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("artifact-") || !name.ends_with(".html") {
            continue;
        }
        let mtime = meta
            .modified()
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        candidates.push((mtime, path));
    }

    let keep_others = max_files.saturating_sub(1);
    if candidates.len() <= keep_others {
        return;
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, old_path) in candidates.into_iter().skip(keep_others) {
        let _ = std::fs::remove_file(old_path);
    }
}

#[cfg(any(feature = "desktop-gui", test))]
pub(crate) fn prepare_artifact_preview_file_in_dir(
    data_dir: &std::path::Path,
    title: &str,
    format: &str,
    source: &str,
    is_light_theme: bool,
) -> Result<std::path::PathBuf, String> {
    use std::io::Write as _;

    let doc = build_artifact_preview_document(title, format, source, is_light_theme)?;

    std::fs::create_dir_all(data_dir).map_err(|e| format!("无法创建 Keel 数据目录：{e}"))?;
    let previews_dir = data_dir.join(ARTIFACT_PREVIEW_DIR_NAME);
    match std::fs::symlink_metadata(&previews_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err("Artifact 预览缓存目录异常（不允许符号链接或非目录）".to_string());
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let mut dir_builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt as _;
                dir_builder.mode(0o700);
            }
            if let Err(create_err) = dir_builder.create(&previews_dir) {
                if create_err.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(format!("无法创建 Artifact 预览缓存目录：{create_err}"));
                }
            }
            let meta = std::fs::symlink_metadata(&previews_dir)
                .map_err(|e| format!("无法校验 Artifact 预览缓存目录：{e}"))?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err("Artifact 预览缓存目录异常（不允许符号链接或非目录）".to_string());
            }
        }
        Err(err) => return Err(format!("无法访问 Artifact 预览缓存目录：{err}")),
    }

    let canonical_data_dir =
        std::fs::canonicalize(data_dir).map_err(|e| format!("无法解析数据目录路径：{e}"))?;
    let canonical_previews_dir = std::fs::canonicalize(&previews_dir)
        .map_err(|e| format!("无法解析预览缓存目录路径：{e}"))?;
    if canonical_previews_dir != canonical_data_dir.join(ARTIFACT_PREVIEW_DIR_NAME) {
        return Err("Artifact 预览缓存目录超出允许范围".to_string());
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(
            &canonical_previews_dir,
            std::fs::Permissions::from_mode(0o700),
        );
    }

    let slug = sanitize_artifact_slug(title);
    let rand_hex = &uuid::Uuid::new_v4().simple().to_string()[..12];
    let file_name = if slug.is_empty() {
        format!("artifact-{rand_hex}.html")
    } else {
        format!("artifact-{slug}-{rand_hex}.html")
    };

    let mut comps = std::path::Path::new(&file_name).components();
    if !matches!(
        (comps.next(), comps.next()),
        (Some(std::path::Component::Normal(_)), None)
    ) {
        return Err("生成的预览文件名不合法".to_string());
    }

    let file_path = canonical_previews_dir.join(&file_name);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }

    let mut file = opts
        .open(&file_path)
        .map_err(|e| format!("无法写入 Artifact 预览文件：{e}"))?;
    if let Err(err) = file.write_all(doc.as_bytes()).and_then(|_| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(&file_path);
        return Err(format!("写入 Artifact 预览文件失败：{err}"));
    }
    drop(file);

    prune_artifact_preview_files(
        &canonical_previews_dir,
        &file_path,
        MAX_ARTIFACT_PREVIEW_FILES,
    );

    Ok(file_path)
}

#[cfg(any(feature = "desktop-gui", test))]
fn open_preview_file_in_system_browser(file_path: &std::path::Path) -> Result<(), String> {
    if !file_path.is_absolute()
        || file_path.extension().and_then(|ext| ext.to_str()) != Some("html")
    {
        return Err("无效的 Artifact 预览文件路径".to_string());
    }

    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("open")
            .arg(file_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("无法调用系统浏览器打开预览：{e}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(format!("系统浏览器打开预览失败：{}", stderr.trim()));
        }
    }

    #[cfg(target_os = "windows")]
    {
        let file_url = url::Url::from_file_path(file_path)
            .map_err(|_| "无法构造预览文件 URL".to_string())?;
        let mut child = std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", file_url.as_str()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("无法调用 Windows 默认浏览器打开预览：{e}"))?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let mut child = std::process::Command::new("xdg-open")
            .arg(file_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("无法调用系统默认浏览器打开预览：{e}"))?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }

    Ok(())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn open_artifact_in_browser(
    state: State<'_, AppState>,
    title: String,
    format: String,
    source: String,
    is_light_theme: Option<bool>,
) -> Result<String, String> {
    let data_dir = state.data_dir.clone();
    let light = is_light_theme.unwrap_or(true);
    tokio::task::spawn_blocking(move || {
        let file_path =
            prepare_artifact_preview_file_in_dir(&data_dir, &title, &format, &source, light)?;
        open_preview_file_in_system_browser(&file_path)?;
        Ok(file_path.display().to_string())
    })
    .await
    .map_err(|e| format!("打开预览任务异常：{e}"))?
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    #[test]
    fn test_read_local_file_preview_markdown_code_lines_and_dir() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("workspace");
        let outside = base.path().join("outside");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let md_path = dir.join("DESIGN.md");
        std::fs::write(&md_path, "# Title\n\nHello Keel.\n").unwrap();

        let rs_path = dir.join("main.rs");
        std::fs::write(&rs_path, "fn main() {\n    println!(\"hi\");\n}\n").unwrap();

        let bin_path = dir.join("blob.bin");
        std::fs::write(&bin_path, [0u8, 1, 2, 3, 255]).unwrap();

        let env_path = dir.join(".env");
        std::fs::write(&env_path, "API_SECRET=hunter2\n").unwrap();

        let outside_path = outside.join("secret.txt");
        std::fs::write(&outside_path, "do not read").unwrap();

        let roots = vec![dir.clone()];

        // 1. Markdown via relative path + base_dir
        let md = read_local_file_preview(
            "DESIGN.md",
            Some(&dir.display().to_string()),
            &roots,
        )
        .unwrap();
        assert_eq!(md.kind, "markdown");
        assert_eq!(md.ext, "md");
        assert_eq!(md.name, "DESIGN.md");
        assert!(md.content.unwrap().contains("Hello Keel."));

        // 2. Code file with `#L2-L3` line range
        let rs_href = format!("file://{}#L2-L3", rs_path.display());
        let rs = read_local_file_preview(&rs_href, None, &roots).unwrap();
        assert_eq!(rs.kind, "code");
        assert_eq!(rs.start_line, Some(2));
        assert_eq!(rs.end_line, Some(3));
        assert_eq!(rs.line_count, 3);

        // 3. Binary file detection
        let bin = read_local_file_preview(&bin_path.display().to_string(), None, &roots).unwrap();
        assert_eq!(bin.kind, "binary");
        assert!(bin.content.is_none());

        // 4. Directory listing
        let listing = read_local_file_preview(&dir.display().to_string(), None, &roots).unwrap();
        assert_eq!(listing.kind, "directory");
        assert_eq!(listing.entries.len(), 4);

        // 5. Security: reject `.env`, `~/.ssh/id_rsa`, `../escape`, and symlink escape
        assert!(read_local_file_preview(&env_path.display().to_string(), None, &roots).is_err());
        assert!(read_local_file_preview("~/.ssh/id_rsa", None, &roots).is_err());
        assert!(
            read_local_file_preview(
                "../outside/secret.txt",
                Some(&dir.display().to_string()),
                &roots,
            )
            .is_err()
        );
        assert!(read_local_file_preview(&outside_path.display().to_string(), None, &roots).is_err());

        #[cfg(unix)]
        {
            let link = dir.join("escape_link.txt");
            std::os::unix::fs::symlink(&outside_path, &link).unwrap();
            assert!(read_local_file_preview(&link.display().to_string(), None, &roots).is_err());
        }
    }

    #[test]
    fn test_artifact_preview_document_and_security_guards() {
        // 1. Full HTML doc (including leading HTML comment) is wrapped in sandboxed outer shell
        //    with `sandbox="allow-scripts"` and no `allow-same-origin` so `file://` stays isolated.
        let full_html = "<!-- banner -->\n<!DOCTYPE html><html><body><h1>Demo</h1></body></html>";
        let built_full =
            build_artifact_preview_document("Keel Visual", "html", full_html, true).unwrap();
        assert!(built_full.contains("sandbox=\"allow-scripts\""));
        assert!(!built_full.contains("allow-same-origin"));
        assert!(built_full.contains("referrerpolicy=\"no-referrer\""));
        assert!(built_full.contains("&lt;!DOCTYPE html&gt;&lt;html&gt;&lt;body&gt;&lt;h1&gt;Demo&lt;/h1&gt;&lt;/body&gt;&lt;/html&gt;"));
        assert!(!built_full.contains("padding:24px"));

        // 2. HTML fragment wraps cleanly inside sandboxed shell and HTML-escapes malicious titles
        let built_frag = build_artifact_preview_document(
            "</title><script>alert(1)</script>",
            "html",
            "<div>Hello</div>",
            false,
        )
        .unwrap();
        assert!(built_frag.contains("sandbox=\"allow-scripts\""));
        assert!(built_frag.contains("&lt;/title&gt;&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!built_frag.contains("</title><script>alert(1)</script>"));
        assert!(built_frag.contains("background:#14141A"));
        assert!(built_frag.contains("&lt;div&gt;Hello&lt;/div&gt;"));

        // 3. SVG wraps in a sandbox="" iframe + inner strict CSP, stripping XML/DOCTYPE prolog
        //    and supporting DTD internal subsets, text apostrophes, <metadata>, and nested <svg>.
        let svg_src = "<?xml version=\"1.0\"?>\n<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd\" [<!ENTITY brand \"Keel's > Lab\">]>\n<svg viewBox=\"0 0 100 100\"><metadata><info>ok</info></metadata><text>Alice's Lab</text><svg x=\"0\" y=\"0\"/><circle cx=\"50\" cy=\"50\" r=\"40\"/></svg>\n<!-- trailing comment -->";
        let built_svg =
            build_artifact_preview_document("Architecture", "svg", svg_src, true).unwrap();
        assert!(built_svg.contains("sandbox=\"\""));
        assert!(built_svg.contains("referrerpolicy=\"no-referrer\""));
        assert!(built_svg.contains("Content-Security-Policy"));
        assert!(built_svg.contains("default-src &#39;none&#39;"));
        assert!(!built_svg.contains("&lt;?xml"));
        assert!(built_svg.contains("&lt;svg viewBox=&quot;0 0 100 100&quot;&gt;"));
        assert!(built_svg.contains("&lt;metadata&gt;"));

        // Self-closing root SVG is valid
        assert!(build_artifact_preview_document("SelfClose", "svg", "<svg viewBox=\"0 0 10 10\"/>", true).is_ok());

        // 4. Reject malformed `<svg/onload=...>`, embedded/trailing `<meta>` redirect escapes
        //    (including HTML5-vs-XML CDATA/PI parser differentials), unclosed SVG,
        //    non-SVG payloads, unsupported formats, empty & oversized payloads.
        assert!(
            build_artifact_preview_document("BadAttr", "svg", "<svg/onload=alert(1)></svg>", true)
                .is_err()
        );
        assert!(
            build_artifact_preview_document(
                "BadTail",
                "svg",
                "<svg></svg><meta http-equiv=\"refresh\" content=\"0;url=https://evil.example\">",
                true
            )
            .is_err()
        );
        assert!(
            build_artifact_preview_document(
                "BadInnerMeta",
                "svg",
                "<svg><meta http-equiv=\"refresh\" content=\"0;url=https://evil.example\"></svg>",
                true
            )
            .is_err()
        );
        assert!(
            build_artifact_preview_document(
                "BadSlashMeta",
                "svg",
                "<svg><META/http-equiv=\"refresh\" content=\"0;url=https://evil.example\"></svg>",
                true
            )
            .is_err()
        );
        assert!(
            build_artifact_preview_document(
                "BadCdataMeta",
                "svg",
                "<svg><foreignObject><![CDATA[ ><meta http-equiv=\"refresh\" content=\"0;url=https://evil.example\"> ]]></foreignObject></svg>",
                true
            )
            .is_err()
        );
        assert!(
            build_artifact_preview_document(
                "BadPiMeta",
                "svg",
                "<svg><?x ><meta http-equiv=\"refresh\" content=\"0;url=https://evil.example\"> ?></svg>",
                true
            )
            .is_err()
        );
        assert!(
            build_artifact_preview_document("Unclosed", "svg", "<svg><circle r=\"5\"/>", true)
                .is_err()
        );
        assert!(
            build_artifact_preview_document("Bad", "svg", "<script>alert(1)</script>", true)
                .is_err()
        );
        assert!(build_artifact_preview_document("Bad", "js", "alert(1)", true).is_err());
        assert!(build_artifact_preview_document("Bad", "../html", "<div></div>", true).is_err());
        assert!(build_artifact_preview_document("Empty", "html", "   ", true).is_err());
        let oversized = "a".repeat(MAX_ARTIFACT_PREVIEW_BYTES + 1);
        assert!(build_artifact_preview_document("Big", "html", &oversized, true).is_err());
    }

    #[test]
    fn test_prepare_artifact_preview_file_isolation_and_pruning() {
        let base = tempfile::tempdir().unwrap();
        let data_dir = base.path().join("keel-data");
        std::fs::create_dir_all(&data_dir).unwrap();

        // Path traversal titles must never escape `artifact-previews/`
        let traversal_path = prepare_artifact_preview_file_in_dir(
            &data_dir,
            "../../etc/passwd/..\\..\\CON",
            "html",
            "<!doctype html><html><body>ok</body></html>",
            true,
        )
        .unwrap();
        let previews_dir = std::fs::canonicalize(data_dir.join(ARTIFACT_PREVIEW_DIR_NAME)).unwrap();
        assert!(traversal_path.starts_with(&previews_dir));
        assert_eq!(traversal_path.parent(), Some(previews_dir.as_path()));
        let fname = traversal_path.file_name().unwrap().to_str().unwrap();
        assert!(fname.starts_with("artifact-"));
        assert!(fname.ends_with(".html"));
        assert!(!fname.contains(".."));

        // CJK-only title falls back cleanly to `artifact-<hex>.html`
        let cjk_path = prepare_artifact_preview_file_in_dir(
            &data_dir,
            "原创视觉风格 · 视觉稿",
            "svg",
            "<svg viewBox=\"0 0 10 10\"></svg>",
            true,
        )
        .unwrap();
        assert!(cjk_path.starts_with(&previews_dir));
        assert!(std::fs::read_to_string(&cjk_path)
            .unwrap()
            .contains("default-src &#39;none&#39;"));

        // Rolling cache pruning keeps at most MAX_ARTIFACT_PREVIEW_FILES entries
        let mut last_path = cjk_path;
        for i in 0..(MAX_ARTIFACT_PREVIEW_FILES + 6) {
            last_path = prepare_artifact_preview_file_in_dir(
                &data_dir,
                &format!("concept-{i}"),
                "html",
                "<p>hi</p>",
                true,
            )
            .unwrap();
        }
        assert!(last_path.exists());
        let count = std::fs::read_dir(&previews_dir).unwrap().count();
        assert!(count <= MAX_ARTIFACT_PREVIEW_FILES);

        // Symlink attack on `artifact-previews` directory must be rejected
        #[cfg(unix)]
        {
            let victim_dir = base.path().join("victim");
            std::fs::create_dir_all(&victim_dir).unwrap();
            let poisoned_data = base.path().join("poisoned-data");
            std::fs::create_dir_all(&poisoned_data).unwrap();
            std::os::unix::fs::symlink(
                &victim_dir,
                poisoned_data.join(ARTIFACT_PREVIEW_DIR_NAME),
            )
            .unwrap();
            assert!(prepare_artifact_preview_file_in_dir(
                &poisoned_data,
                "attack",
                "html",
                "<p>x</p>",
                true,
            )
            .is_err());
            assert_eq!(std::fs::read_dir(&victim_dir).unwrap().count(), 0);
        }
    }
}
