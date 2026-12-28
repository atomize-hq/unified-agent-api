//! Shared options for one run that more than one agent has.
use crate::{AgentWrapperError, AgentWrapperRunRequest};

pub(super) const EXT_EFFORT_V1: &str = "agent_api.config.effort.v1";
pub(super) const EXT_EXTERNAL_SANDBOX_V1: &str = "agent_api.exec.external_sandbox.v1";
pub(super) const EXT_SAFETY_LEVEL_V1: &str = "agent_api.exec.safety_level.v1";
pub(super) const EXT_SANDBOX_UNAVAILABLE_V1: &str = "agent_api.exec.sandbox_unavailable.v1";
pub(super) const EXT_APPROVAL_HOOKS_V1: &str = "agent_api.exec.approval_hooks.v1";
pub(super) const EXT_PROJECT_SETTINGS_V1: &str = "agent_api.exec.project_settings.v1";

const EFFORT_MAX_BYTES: usize = 32;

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

fn safety_level(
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

/// How a run is protected, as the caller wants it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Protection {
    /// None is `workspace_write` too, but there what the user once allowed still counts.
    pub(super) level: Option<SafetyLevel>,
    /// What to do when the sandbox cannot start. Otherwise the run is refused.
    pub(super) run_without_sandbox: bool,
    /// Whether a hook may answer a permission question in the caller's place.
    pub(super) approval_hooks: bool,
}

/// What the host's own settings permit. A request can never change them.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct HostAllows {
    /// Everything that can leave a run unprotected.
    pub(super) full_access: bool,
    /// Hooks that answer permission questions, and nothing else.
    pub(super) approval_hooks: bool,
}

impl Protection {
    /// `own_keys` are the backend's own options for the same thing as a level.
    pub(super) fn requested(
        request: &AgentWrapperRunRequest,
        host_allows: HostAllows,
        own_keys: &[&str],
    ) -> Result<Self, AgentWrapperError> {
        let given = |key: &str| request.extensions.get(key);
        let level = safety_level(request)?;
        let mut others = own_keys.iter().chain([&EXT_EXTERNAL_SANDBOX_V1]);
        if let Some(other) = others.find(|key| level.is_some() && given(key).is_some()) {
            return Err(invalid(format!(
                "{EXT_SAFETY_LEVEL_V1} must not be combined with {other}"
            )));
        }
        let run_without_sandbox = match given(EXT_SANDBOX_UNAVAILABLE_V1).map(|it| it.as_str()) {
            None | Some(Some("refuse")) => false,
            Some(Some("run_without_sandbox")) => true,
            Some(_) => {
                return Err(invalid(format!(
                    "{EXT_SANDBOX_UNAVAILABLE_V1} must be one of: refuse | run_without_sandbox"
                )))
            }
        };
        let approval_hooks = flag(request, EXT_APPROVAL_HOOKS_V1)?;
        if approval_hooks && !host_allows.approval_hooks && !host_allows.full_access {
            return Err(invalid(format!(
                "{EXT_APPROVAL_HOOKS_V1}=true needs the host's permission: \
                 allow_approval_hooks or allow_external_sandbox_exec"
            )));
        }
        for (asked, what) in [
            (
                level == Some(SafetyLevel::FullAccess),
                format!("{EXT_SAFETY_LEVEL_V1}=full_access"),
            ),
            (
                run_without_sandbox,
                format!("{EXT_SANDBOX_UNAVAILABLE_V1}=run_without_sandbox"),
            ),
        ] {
            if asked && !host_allows.full_access {
                return Err(invalid(format!(
                    "{what} needs the host's permission for full access"
                )));
            }
        }
        Ok(Self {
            level,
            run_without_sandbox,
            approval_hooks,
        })
    }
}

/// What a run that is less protected than usual says first, once for each reason.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Warning {
    ExternalSandbox,
    ApprovalHooks,
    NoSandbox,
}

impl Warning {
    pub(super) fn text(self) -> &'static str {
        match self {
            Self::ExternalSandbox => {
                "DANGEROUS: external sandbox exec policy enabled \
                 (agent_api.exec.external_sandbox.v1=true)"
            }
            Self::ApprovalHooks => {
                "DANGEROUS: approval hooks are allowed, so a safety level may not hold \
                 (agent_api.exec.approval_hooks.v1=true)"
            }
            Self::NoSandbox => {
                "DANGEROUS: the sandbox cannot start, so this run has none \
                 (agent_api.exec.sandbox_unavailable.v1=run_without_sandbox)"
            }
        }
    }
}

/// Whether the project's own settings and instructions may change the run. Off unless asked for.
pub(super) fn project_settings(
    request: &AgentWrapperRunRequest,
) -> Result<bool, AgentWrapperError> {
    flag(request, EXT_PROJECT_SETTINGS_V1)
}

/// Off unless asked for.
fn flag(request: &AgentWrapperRunRequest, key: &str) -> Result<bool, AgentWrapperError> {
    match request.extensions.get(key) {
        None => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| invalid(format!("{key} must be a boolean"))),
    }
}
