use crate::security::{
    classify_shell_command, classify_tool_call, clear_tool_audit_log, get_sandbox_policy,
    list_tool_audit_log, probe_os_sandbox, redact_secrets, upsert_sandbox_policy,
    CommandRiskAssessment, RedactionResult, SandboxCapabilityStatus, SandboxPolicy, ToolAuditEntry,
    UpsertSandboxPolicyRequest,
};
use crate::state::AppState;
use tauri::State;

/// Probes host OS sandboxing capability (macOS Seatbelt / Linux Bubblewrap / Windows degraded).
#[tauri::command]
pub async fn security_probe_sandbox() -> Result<SandboxCapabilityStatus, String> {
    tokio::task::spawn_blocking(probe_os_sandbox)
        .await
        .map_err(|e| format!("failed to probe OS sandbox capability: {e}"))
}

/// Fetches the persisted sandbox policy for `repo_id` (or safe defaults if not yet saved).
#[tauri::command]
pub async fn security_get_sandbox_policy(
    state: State<'_, AppState>,
    repo_id: String,
) -> Result<SandboxPolicy, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || get_sandbox_policy(&data_dir, &repo_id))
        .await
        .map_err(|e| format!("failed to load sandbox policy: {e}"))?
}

/// Persists a repository's OS sandbox & destructive-command guard policy in SQLite.
#[tauri::command]
pub async fn security_upsert_sandbox_policy(
    state: State<'_, AppState>,
    req: UpsertSandboxPolicyRequest,
) -> Result<SandboxPolicy, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || upsert_sandbox_policy(&data_dir, req))
        .await
        .map_err(|e| format!("failed to save sandbox policy: {e}"))?
}

/// Classifies a shell command (or tool call when `tool_name` is provided) into the 4-level risk model.
#[tauri::command]
pub fn security_classify_command(
    command: String,
    tool_name: Option<String>,
) -> Result<CommandRiskAssessment, String> {
    let assessment = match tool_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(tool) => classify_tool_call(tool, &command),
        None => classify_shell_command(&command),
    };
    Ok(assessment)
}

/// Scans and redacts secrets/credentials from arbitrary text using the zero-dependency redactor.
#[tauri::command]
pub fn security_redact_text(text: String) -> Result<RedactionResult, String> {
    Ok(redact_secrets(&text))
}

/// Lists persisted tool invocation & permission audit records newest-first with optional filters.
#[tauri::command]
pub async fn security_list_audit_log(
    state: State<'_, AppState>,
    thread_id: Option<String>,
    repo_id: Option<String>,
    risk_level: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<ToolAuditEntry>, String> {
    let data_dir = state.store.data_dir().clone();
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
    .map_err(|e| format!("failed to list tool audit log: {e}"))?
}

/// Clears historical tool audit log entries (all entries or those older than `before_iso`).
#[tauri::command]
pub async fn security_clear_audit_log(
    state: State<'_, AppState>,
    before_iso: Option<String>,
) -> Result<u64, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || clear_tool_audit_log(&data_dir, before_iso.as_deref()))
        .await
        .map_err(|e| format!("failed to clear tool audit log: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::CommandRiskLevel;

    #[test]
    fn test_command_classify_and_redact_and_camel_case_json() {
        let assess = security_classify_command(
            "FOO=1 rm -r -f ./dist".to_string(),
            None,
        )
        .expect("classify command");
        assert_eq!(assess.level, CommandRiskLevel::DestructiveOrPrivilege);
        assert!(assess.requires_hard_confirmation);

        let assess_json = serde_json::to_value(&assess).expect("serialize assessment");
        assert_eq!(assess_json["level"], "destructive_or_privilege");
        assert!(assess_json.get("requiresHardConfirmation").is_some());

        let tool_assess = security_classify_command(
            r#"{"path":"README.md"}"#.to_string(),
            Some("read_file".to_string()),
        )
        .expect("classify tool");
        assert_eq!(tool_assess.level, CommandRiskLevel::ReadOnly);

        let token = ["sk-", "proj-", "abcdefghijklmnopqrstuvwxyz012345"].concat();
        let redacted =
            security_redact_text(format!("OPENAI_API_KEY={token}")).expect("redact text");
        let redact_json = serde_json::to_value(&redacted).expect("serialize redaction");
        assert_eq!(redact_json["findingsCount"], 1);
        assert_eq!(redact_json["redactedText"], "OPENAI_API_KEY=[REDACTED:openai_key]");
        assert_eq!(redact_json["categories"], serde_json::json!(["openai_key"]));

        let cap = probe_os_sandbox();
        let cap_json = serde_json::to_value(&cap).expect("serialize capability");
        assert!(cap_json.get("platform").is_some());
        assert!(cap_json.get("backend").is_some());
        assert!(cap_json.get("supported").is_some());
        assert!(cap_json.get("binaryPath").is_some());
        assert!(cap_json.get("detail").is_some());

        let policy = SandboxPolicy::default_for_repo("repo-1");
        let policy_json = serde_json::to_value(&policy).expect("serialize policy");
        assert_eq!(policy_json["repoId"], "repo-1");
        assert_eq!(policy_json["enabled"], false);
        assert_eq!(policy_json["allowNetwork"], false);
        assert_eq!(policy_json["extraWritableDirs"], serde_json::json!([]));
        assert_eq!(policy_json["hardBlockDestructiveInFullAccess"], true);
        assert!(policy_json.get("updatedAt").is_some());
    }
}
