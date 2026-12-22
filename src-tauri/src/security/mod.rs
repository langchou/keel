pub mod audit;
pub mod risk_classifier;
pub mod sandbox;
pub mod secret_redactor;

pub(crate) use audit::{insert_tool_audit_event_conn, open_security_db};
pub use audit::{
    clear_tool_audit_log, delete_sandbox_policy, get_sandbox_policy, init_security_tables,
    list_sandbox_policies, list_tool_audit_log, record_tool_audit_event, upsert_sandbox_policy,
    RecordToolAuditInput, ToolAuditEntry, UpsertSandboxPolicyRequest,
};
pub use risk_classifier::{
    classify_shell_command, classify_tool_call, should_hard_block_destructive,
    CommandRiskAssessment, CommandRiskLevel,
};
pub use sandbox::{
    build_bwrap_args, build_bwrap_args_with_home, build_seatbelt_profile,
    build_seatbelt_profile_with_home, escape_sbpl_string, prepare_sandboxed_command,
    prepare_sandboxed_command_guarded, probe_os_sandbox, SandboxCapabilityStatus, SandboxPolicy,
    SandboxedCommandGuard, SandboxedCommandPlan, PROTECTED_HOME_SUBPATHS,
};
pub use secret_redactor::{contains_secrets, redact_secrets, RedactionResult};
