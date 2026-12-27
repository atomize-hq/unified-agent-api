//! Shared options for one run that more than one agent has.
use crate::{AgentWrapperError, AgentWrapperRunRequest};

pub(super) const EXT_EFFORT_V1: &str = "agent_api.config.effort.v1";
// Codex only until Claude Code has safety levels too, like the two items below.
#[cfg(feature = "codex")]
pub(super) const EXT_SAFETY_LEVEL_V1: &str = "agent_api.exec.safety_level.v1";
pub(super) const EXT_PROJECT_SETTINGS_V1: &str = "agent_api.exec.project_settings.v1";

const EFFORT_MAX_BYTES: usize = 32;

#[cfg(feature = "codex")]
/// What the agent's own tools may change on this computer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SafetyLevel {
    ReadOnly,
    WorkspaceWrite,
    FullAccess,
}

fn invalid(message: String) -> AgentWrapperError {
    AgentWrapperError::InvalidRequest { message }
}

/// Agents and models know different words, so any plain one goes through.
pub(super) fn effort(
    request: &AgentWrapperRunRequest,
) -> Result<Option<String>, AgentWrapperError> {
    let Some(value) = request.extensions.get(EXT_EFFORT_V1) else {
        return Ok(None);
    };
    let plain = |word: &&str| {
        (1..=EFFORT_MAX_BYTES).contains(&word.len())
            && word
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    };
    match value.as_str().filter(plain) {
        Some(word) => Ok(Some(word.to_string())),
        None => Err(invalid(format!("{EXT_EFFORT_V1} must be one plain word"))),
    }
}

#[cfg(feature = "codex")]
pub(super) fn safety_level(
    request: &AgentWrapperRunRequest,
) -> Result<Option<SafetyLevel>, AgentWrapperError> {
    let Some(value) = request.extensions.get(EXT_SAFETY_LEVEL_V1) else {
        return Ok(None);
    };
    match value.as_str() {
        Some("read_only") => Ok(Some(SafetyLevel::ReadOnly)),
        Some("workspace_write") => Ok(Some(SafetyLevel::WorkspaceWrite)),
        Some("full_access") => Ok(Some(SafetyLevel::FullAccess)),
        _ => Err(invalid(format!(
            "{EXT_SAFETY_LEVEL_V1} must be one of: read_only | workspace_write | full_access"
        ))),
    }
}

/// Whether the project's own settings and instructions may change the run. Off unless asked for.
pub(super) fn project_settings(
    request: &AgentWrapperRunRequest,
) -> Result<bool, AgentWrapperError> {
    match request.extensions.get(EXT_PROJECT_SETTINGS_V1) {
        None => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| invalid(format!("{EXT_PROJECT_SETTINGS_V1} must be a boolean"))),
    }
}
