use crate::state::AppState;
use crate::workspace::code_search::{
    extract_file_symbols, is_probably_binary, search_workspace_content, CodeSearchRequest,
    CodeSearchResponse, CodeSymbolItem, BINARY_PROBE_BYTES, MAX_FILE_BYTES,
};
use crate::workspace::path_guard::{collect_store_allowed_roots, validate_workspace_path};
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use tauri::State;

async fn collect_allowed_roots(state: &AppState) -> Vec<PathBuf> {
    let active_cwds: Vec<String> = state
        .acp
        .list_sessions()
        .await
        .into_iter()
        .filter(|s| s.status != "closed" && !s.cwd.trim().is_empty())
        .map(|s| s.cwd)
        .collect();
    collect_store_allowed_roots(&state.store, &active_cwds)
}

pub(crate) fn workspace_search_content_confined(
    allowed_roots: &[PathBuf],
    req: CodeSearchRequest,
) -> Result<CodeSearchResponse, String> {
    let validated_root = validate_workspace_path(allowed_roots, &req.root_path, false)?;
    if !validated_root.is_dir() {
        return Err(format!(
            "搜索根目录不是有效目录：{}",
            validated_root.display()
        ));
    }
    search_workspace_content(&validated_root, &req)
}

pub(crate) fn workspace_file_symbols_confined(
    allowed_roots: &[PathBuf],
    path: &str,
    repo_root: Option<&str>,
) -> Result<Vec<CodeSymbolItem>, String> {
    let effective_roots = if let Some(raw_root) =
        repo_root.map(str::trim).filter(|s| !s.is_empty())
    {
        let validated_root = validate_workspace_path(allowed_roots, raw_root, false)?;
        if !validated_root.is_dir() {
            return Err(format!(
                "指定工作区根目录不是有效目录：{}",
                validated_root.display()
            ));
        }
        vec![validated_root]
    } else {
        allowed_roots.to_vec()
    };

    let validated_path = validate_workspace_path(&effective_roots, path, false)?;
    let meta = std::fs::metadata(&validated_path)
        .map_err(|e| format!("无法读取文件元数据 {}：{e}", validated_path.display()))?;
    if !meta.is_file() {
        return Err(format!(
            "目标路径不是普通文件：{}",
            validated_path.display()
        ));
    }
    if meta.len() == 0 {
        return Ok(Vec::new());
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "文件过大（{} 字节），超过符号解析上限 2 MiB",
            meta.len()
        ));
    }

    let mut file = File::open(&validated_path)
        .map_err(|e| format!("打开文件失败 {}：{e}", validated_path.display()))?;
    let mut probe = [0u8; BINARY_PROBE_BYTES];
    let probe_len = file
        .read(&mut probe)
        .map_err(|e| format!("读取文件失败 {}：{e}", validated_path.display()))?;
    if probe_len == 0 || is_probably_binary(&probe[..probe_len]) {
        return Ok(Vec::new());
    }

    let mut bytes = Vec::with_capacity(meta.len() as usize);
    bytes.extend_from_slice(&probe[..probe_len]);
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("读取文件失败 {}：{e}", validated_path.display()))?;

    let content = String::from_utf8_lossy(&bytes);
    Ok(extract_file_symbols(&validated_path, &content))
}

#[tauri::command]
pub async fn workspace_search_content(
    state: State<'_, AppState>,
    req: CodeSearchRequest,
) -> Result<CodeSearchResponse, String> {
    let allowed_roots = collect_allowed_roots(&state).await;
    tauri::async_runtime::spawn_blocking(move || {
        workspace_search_content_confined(&allowed_roots, req)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn workspace_file_symbols(
    state: State<'_, AppState>,
    path: String,
    repo_root: Option<String>,
) -> Result<Vec<CodeSymbolItem>, String> {
    let allowed_roots = collect_allowed_roots(&state).await;
    tauri::async_runtime::spawn_blocking(move || {
        workspace_file_symbols_confined(&allowed_roots, &path, repo_root.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn test_commands_enforce_path_guard_confinement() {
        let base = TempDir::new().expect("tempdir");
        let workspace = base.path().join("workspace");
        let outside = base.path().join("outside");
        let sibling = base.path().join("workspace-evil");
        fs::create_dir_all(workspace.join("src")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&sibling).unwrap();

        let valid_rs = workspace.join("src/lib.rs");
        fs::write(&valid_rs, "pub struct AllowedItem;\npub fn find_me() {}\n").unwrap();
        let dot_env = workspace.join(".env");
        fs::write(&dot_env, "API_KEY=find_me_secret\n").unwrap();
        let pem_file = workspace.join("cert.pem");
        let pem_payload = ["-----", "BEGIN ", "PRIVATE ", "KEY-----\nfind_me\n"].concat();
        fs::write(&pem_file, pem_payload).unwrap();
        let bin_file = workspace.join("src/data.bin");
        fs::write(&bin_file, b"\0binary\0fn fake() {}\n").unwrap();

        let outside_rs = outside.join("secret.rs");
        fs::write(&outside_rs, "pub fn find_me() {}\n").unwrap();
        let sibling_rs = sibling.join("peek.rs");
        fs::write(&sibling_rs, "pub fn find_me() {}\n").unwrap();

        let allowed_roots = vec![workspace.clone()];

        // 1. Valid workspace search succeeds and excludes `.env` / `.pem`
        let search_ok = workspace_search_content_confined(
            &allowed_roots,
            CodeSearchRequest {
                root_path: workspace.to_string_lossy().into_owned(),
                query: "find_me".to_string(),
                case_sensitive: Some(true),
                use_regex: Some(false),
                file_glob: None,
                max_results: Some(50),
            },
        )
        .expect("confined workspace search should succeed");
        assert_eq!(search_ok.total_matches, 1);
        assert_eq!(search_ok.files[0].relative_path, "src/lib.rs");

        // 2. Rejects searching outside root, via traversal, or sibling prefix collision
        for bad_root in [
            outside.to_string_lossy().into_owned(),
            sibling.to_string_lossy().into_owned(),
            format!("{}/../outside", workspace.display()),
            "~/.ssh".to_string(),
        ] {
            assert!(
                workspace_search_content_confined(
                    &allowed_roots,
                    CodeSearchRequest {
                        root_path: bad_root.clone(),
                        query: "find_me".to_string(),
                        case_sensitive: Some(true),
                        use_regex: Some(false),
                        file_glob: None,
                        max_results: Some(10),
                    },
                )
                .is_err(),
                "expected search root '{bad_root}' to be rejected by path_guard"
            );
        }

        // 3. Valid workspace symbol extraction succeeds (absolute & repo-relative)
        let syms_abs = workspace_file_symbols_confined(
            &allowed_roots,
            &valid_rs.to_string_lossy(),
            Some(&workspace.to_string_lossy()),
        )
        .expect("valid file symbols should succeed");
        assert_eq!(syms_abs.len(), 2);
        assert_eq!(syms_abs[0].name, "AllowedItem");
        assert_eq!(syms_abs[1].name, "find_me");

        let syms_rel = workspace_file_symbols_confined(
            &allowed_roots,
            "src/lib.rs",
            Some(&workspace.to_string_lossy()),
        )
        .expect("relative file symbols should succeed");
        assert_eq!(syms_rel.len(), 2);

        // 4. Binary file returns empty symbols cleanly
        let syms_bin = workspace_file_symbols_confined(
            &allowed_roots,
            &bin_file.to_string_lossy(),
            None,
        )
        .expect("binary file should return empty symbols");
        assert!(syms_bin.is_empty());

        // 5. Rejects escaping files, untrusted repo_root, and sensitive files
        assert!(
            workspace_file_symbols_confined(&allowed_roots, &outside_rs.to_string_lossy(), None)
                .is_err()
        );
        assert!(
            workspace_file_symbols_confined(
                &allowed_roots,
                "secret.rs",
                Some(&outside.to_string_lossy()),
            )
            .is_err()
        );
        assert!(
            workspace_file_symbols_confined(
                &allowed_roots,
                "../outside/secret.rs",
                Some(&workspace.to_string_lossy()),
            )
            .is_err()
        );
        assert!(
            workspace_file_symbols_confined(&allowed_roots, &dot_env.to_string_lossy(), None)
                .is_err()
        );
        assert!(
            workspace_file_symbols_confined(&allowed_roots, &pem_file.to_string_lossy(), None)
                .is_err()
        );
        assert!(workspace_file_symbols_confined(&allowed_roots, "~/.ssh/id_rsa", None).is_err());
    }
}
