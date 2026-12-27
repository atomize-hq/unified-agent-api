use serde_json::Value;

pub(super) use crate::backends::run_options::EXT_EXTERNAL_SANDBOX_V1;
use crate::backends::run_options::{
    Protection, EXT_APPROVAL_HOOKS_V1, EXT_EFFORT_V1, EXT_PROJECT_SETTINGS_V1, EXT_SAFETY_LEVEL_V1,
    EXT_SANDBOX_UNAVAILABLE_V1,
};
use crate::{AgentWrapperError, AgentWrapperRunRequest, EXT_AGENT_API_CONFIG_MODEL_V1};

pub(super) const EXT_ADD_DIRS_V1: &str = "agent_api.exec.add_dirs.v1";
pub(super) const EXT_NON_INTERACTIVE: &str = "agent_api.exec.non_interactive";
pub(super) const EXT_CODEX_APPROVAL_POLICY: &str = "backend.codex.exec.approval_policy";
pub(super) const EXT_CODEX_SANDBOX_MODE: &str = "backend.codex.exec.sandbox_mode";

pub(super) const SUPPORTED_EXTENSION_KEYS_DEFAULT: &[&str] = &[
    EXT_ADD_DIRS_V1,
    EXT_NON_INTERACTIVE,
    EXT_AGENT_API_CONFIG_MODEL_V1,
    EXT_CODEX_APPROVAL_POLICY,
    EXT_CODEX_SANDBOX_MODE,
    super::EXT_SESSION_RESUME_V1,
    super::EXT_SESSION_FORK_V1,
    super::super::tool_contents::EXT_TOOLS_CONTENTS_V1,
    EXT_EFFORT_V1,
    EXT_SAFETY_LEVEL_V1,
    EXT_SANDBOX_UNAVAILABLE_V1,
    EXT_APPROVAL_HOOKS_V1,
    EXT_PROJECT_SETTINGS_V1,
    super::custom_settings::EXT_CODEX_CONFIG_V1,
];

pub(super) const SUPPORTED_EXTENSION_KEYS_EXTERNAL_SANDBOX_OPT_IN: &[&str] = &[
    EXT_ADD_DIRS_V1,
    EXT_NON_INTERACTIVE,
    EXT_AGENT_API_CONFIG_MODEL_V1,
    EXT_CODEX_APPROVAL_POLICY,
    EXT_CODEX_SANDBOX_MODE,
    super::EXT_SESSION_RESUME_V1,
    super::EXT_SESSION_FORK_V1,
    super::super::tool_contents::EXT_TOOLS_CONTENTS_V1,
    EXT_EFFORT_V1,
    EXT_SAFETY_LEVEL_V1,
    EXT_SANDBOX_UNAVAILABLE_V1,
    EXT_APPROVAL_HOOKS_V1,
    EXT_PROJECT_SETTINGS_V1,
    super::custom_settings::EXT_CODEX_CONFIG_V1,
    EXT_EXTERNAL_SANDBOX_V1,
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum CodexSandboxMode {
    ReadOnly,
    WorkspaceWrite,
    DangerFullAccess,
}

pub(super) fn parse_bool(value: &Value, key: &str) -> Result<bool, AgentWrapperError> {
    value
        .as_bool()
        .ok_or_else(|| AgentWrapperError::InvalidRequest {
            message: format!("{key} must be a boolean"),
        })
}

fn parse_string<'a>(value: &'a Value, key: &str) -> Result<&'a str, AgentWrapperError> {
    value
        .as_str()
        .ok_or_else(|| AgentWrapperError::InvalidRequest {
            message: format!("{key} must be a string"),
        })
}

/// Nobody can answer a question during a run, so there is one policy. What was sent instead is never
/// repeated.
fn check_approval_policy(request: &AgentWrapperRunRequest) -> Result<(), AgentWrapperError> {
    match request.extensions.get(EXT_CODEX_APPROVAL_POLICY) {
        None => Ok(()),
        Some(policy) if policy == "never" => Ok(()),
        Some(_) => Err(AgentWrapperError::InvalidRequest {
            message: format!(
                "{EXT_CODEX_APPROVAL_POLICY} must be \"never\": a codex run cannot ask for approval"
            ),
        }),
    }
}

fn parse_codex_sandbox_mode(value: &Value) -> Result<CodexSandboxMode, AgentWrapperError> {
    let raw = parse_string(value, EXT_CODEX_SANDBOX_MODE)?;
    match raw {
        "read-only" => Ok(CodexSandboxMode::ReadOnly),
        "workspace-write" => Ok(CodexSandboxMode::WorkspaceWrite),
        "danger-full-access" => Ok(CodexSandboxMode::DangerFullAccess),
        _ => Err(AgentWrapperError::InvalidRequest {
            message: format!(
                "{EXT_CODEX_SANDBOX_MODE} must be one of: read-only | workspace-write | danger-full-access"
            ),
        }),
    }
}

#[derive(Clone, Debug)]
pub(super) struct CodexExecPolicy {
    pub(super) add_dirs: Vec<std::path::PathBuf>,
    pub(super) external_sandbox: bool,
    pub(super) sandbox_mode: CodexSandboxMode,
    pub(super) protection: Protection,
    pub(super) resume: Option<super::SessionSelectorV1>,
    pub(super) fork: Option<super::SessionSelectorV1>,
    pub(super) launch: super::launch_settings::LaunchSettings,
}

pub(super) fn validate_and_extract_exec_policy(
    request: &AgentWrapperRunRequest,
) -> Result<CodexExecPolicy, AgentWrapperError> {
    // Codex runs through `codex exec`, which cannot ask anybody anything.
    let non_interactive = request.extensions.get(EXT_NON_INTERACTIVE);
    let non_interactive = non_interactive.map(|value| parse_bool(value, EXT_NON_INTERACTIVE));
    if !non_interactive.transpose()?.unwrap_or(true) {
        return Err(AgentWrapperError::InvalidRequest {
            message: format!(
                "{EXT_NON_INTERACTIVE} must be true: a codex run cannot ask for approval"
            ),
        });
    }

    let external_sandbox = request
        .extensions
        .get(EXT_EXTERNAL_SANDBOX_V1)
        .map(|value| parse_bool(value, EXT_EXTERNAL_SANDBOX_V1))
        .transpose()?
        .unwrap_or(false);

    let mut keys = request.extensions.keys();
    if external_sandbox && keys.any(|key| key.starts_with("backend.codex.exec.")) {
        return Err(AgentWrapperError::InvalidRequest {
            message: format!(
                "{EXT_EXTERNAL_SANDBOX_V1}=true must not be combined with backend.codex.exec.* keys"
            ),
        });
    }

    check_approval_policy(request)?;

    let sandbox_mode = request
        .extensions
        .get(EXT_CODEX_SANDBOX_MODE)
        .map(parse_codex_sandbox_mode)
        .transpose()?
        .unwrap_or(CodexSandboxMode::WorkspaceWrite);

    Ok(CodexExecPolicy {
        add_dirs: Vec::new(),
        external_sandbox,
        sandbox_mode,
        protection: Protection::default(),
        resume: None,
        fork: None,
        launch: Default::default(),
    })
}
