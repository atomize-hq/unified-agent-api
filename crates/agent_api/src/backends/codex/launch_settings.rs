//! What a run hands Codex as `--config` when it starts.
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
    policy::{CodexExecPolicy, CodexSandboxMode, EXT_CODEX_SANDBOX_MODE, EXT_EXTERNAL_SANDBOX_V1},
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

    /// Each top-level name once, because Codex keeps only the last of two.
    ///
    /// The project's folders are always in it. Without them Codex saves a folder it doesn't know as
    /// trusted, and then uses the project's settings from the second run on.
    pub(super) fn overrides(&self, working_dir: &Path) -> BTreeMap<String, Value> {
        let mut overrides = self.custom.clone();
        overrides.insert(PROJECTS.into(), projects(working_dir, self.trust_project));
        overrides
    }
}

const PROJECTS: &str = "projects";

fn projects(working_dir: &Path, trusted: bool) -> Value {
    let level = if trusted { "trusted" } else { "untrusted" };
    let folders = project_folders(working_dir, trusted).into_iter();
    let folders = folders.map(|folder| {
        let name = folder.to_string_lossy().into_owned();
        (name, serde_json::json!({ "trust_level": level }))
    });
    Value::Object(folders.collect())
}

/// The `projects={...}` that every run hands Codex after a `--config`, for a launcher that allows only exact
/// command lines.
///
/// `working_dir` is the run's working folder as an absolute path, and `project_settings` what the run says for
/// `agent_api.exec.project_settings.v1` (`false` when it says nothing). The text depends on the folders as
/// they are at this moment: a link or a `.git` that changes before the run changes the text too.
pub fn projects_setting(working_dir: &Path, project_settings: bool) -> String {
    let value = codex::config_value(&projects(working_dir, project_settings));
    format!("{PROJECTS}={}", value.expect("TOML can hold text"))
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
