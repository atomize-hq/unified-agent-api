//! What a run hands Codex as `--config` when it starts, on both routes.
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

use crate::{
    backends::run_options::{self, SafetyLevel},
    AgentWrapperError, AgentWrapperRunRequest,
};

use super::{
    custom_settings,
    policy::{
        CodexApprovalPolicy, CodexExecPolicy, CodexSandboxMode, EXT_CODEX_APPROVAL_POLICY,
        EXT_CODEX_SANDBOX_MODE, EXT_EXTERNAL_SANDBOX_V1,
    },
};

#[derive(Clone, Debug, Default)]
pub(super) struct LaunchSettings {
    pub(super) effort: Option<String>,
    /// The caller's settings by top-level name. They hold nothing that a shared option decides.
    custom: BTreeMap<String, Value>,
    trust_project: bool,
}

impl LaunchSettings {
    pub(super) fn requested(request: &AgentWrapperRunRequest) -> Result<Self, AgentWrapperError> {
        Ok(Self {
            effort: run_options::effort(request)?,
            custom: custom_settings::requested(request)?,
            trust_project: run_options::project_settings(request)?,
        })
    }

    pub(super) fn trusts_project(&self) -> bool {
        self.trust_project
    }

    /// Each top-level name once, because Codex keeps only the last of two.
    ///
    /// The project's folders are always in it. Without them Codex saves a folder it doesn't know as
    /// trusted, and then uses the project's settings from the second run on.
    pub(super) fn overrides(&self, working_dir: &Path) -> BTreeMap<String, Value> {
        let level = if self.trust_project {
            "trusted"
        } else {
            "untrusted"
        };
        let folders = project_folders(working_dir, self.trust_project);
        let folders = folders.into_iter().map(|folder| {
            let name = folder.to_string_lossy().into_owned();
            (name, serde_json::json!({ "trust_level": level }))
        });
        let mut overrides = self.custom.clone();
        overrides.insert("projects".into(), Value::Object(folders.collect()));
        overrides
    }
}

/// Every folder whose trust can decide about project settings, by the name it was given and by its
/// real one. Trusted: the working folder up to the repository's root, and the main checkout's root when
/// this is a git worktree. Not trusted: all folders above too, as a user's own `project_root_markers` can
/// make any of them the root.
fn project_folders(working_dir: &Path, trusted: bool) -> Vec<PathBuf> {
    let real = fs::canonicalize(working_dir).ok();
    let mut folders = Vec::new();
    for start in [Some(working_dir.to_path_buf()), real]
        .into_iter()
        .flatten()
    {
        let root = start
            .ancestors()
            .find(|folder| folder.join(".git").exists());
        let last = trusted.then(|| root.unwrap_or(&start));
        for folder in start.ancestors() {
            folders.push(folder.to_path_buf());
            if last == Some(folder) {
                break;
            }
        }
        folders.extend(root.and_then(main_checkout));
    }
    folders.sort();
    folders.dedup();
    folders
}

/// The folder whose trust counts for `start` when it has none of its own: the repository's root, in a git
/// worktree that of the main checkout. A submodule has none.
pub(super) fn trust_root(start: &Path) -> Option<PathBuf> {
    let mut folders = start.ancestors();
    let root = folders.find(|folder| folder.join(".git").exists())?;
    if root.join(".git").is_dir() {
        Some(root.to_path_buf())
    } else {
        main_checkout(root)
    }
}

/// The root of the checkout that a git worktree belongs to.
fn main_checkout(root: &Path) -> Option<PathBuf> {
    let link = fs::read_to_string(root.join(".git")).ok()?;
    let git_dir = root.join(link.strip_prefix("gitdir:")?.trim());
    let common = fs::read_to_string(git_dir.join("commondir")).ok()?;
    let common = fs::canonicalize(git_dir.join(common.trim())).ok()?;
    common.parent().map(Path::to_path_buf)
}

/// Puts the shared safety level into the policy, and refuses full access that the host didn't allow.
pub(super) fn apply_safety_level(
    request: &AgentWrapperRunRequest,
    policy: &mut CodexExecPolicy,
    host_allows_full_access: bool,
) -> Result<(), AgentWrapperError> {
    let invalid = |message: String| Err(AgentWrapperError::InvalidRequest { message });
    let key = run_options::EXT_SAFETY_LEVEL_V1;
    let level = run_options::safety_level(request)?;
    if let Some(level) = level {
        for other in [EXT_CODEX_SANDBOX_MODE, EXT_EXTERNAL_SANDBOX_V1] {
            if request.extensions.contains_key(other) {
                return invalid(format!("{key} must not be combined with {other}"));
            }
        }
        // No level waits for a person.
        if !matches!(
            policy.approval_policy,
            None | Some(CodexApprovalPolicy::Never)
        ) {
            return invalid(format!(
                "{EXT_CODEX_APPROVAL_POLICY} must be \"never\" when {key} is set"
            ));
        }
        policy.approval_policy = Some(CodexApprovalPolicy::Never);
        policy.sandbox_mode = match level {
            SafetyLevel::ReadOnly => CodexSandboxMode::ReadOnly,
            SafetyLevel::WorkspaceWrite => CodexSandboxMode::WorkspaceWrite,
            SafetyLevel::FullAccess => CodexSandboxMode::DangerFullAccess,
        };
        policy.enforce_sandbox = level != SafetyLevel::FullAccess;
    }
    if policy.sandbox_mode == CodexSandboxMode::DangerFullAccess && !host_allows_full_access {
        let what = match level {
            Some(_) => format!("{key}=full_access"),
            None => format!("{EXT_CODEX_SANDBOX_MODE}=danger-full-access"),
        };
        return invalid(format!(
            "{what} needs the host's permission for full access"
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/launch_settings.rs"]
mod tests;
