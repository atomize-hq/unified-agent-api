//! `backend.codex.config.v1`: settings in Codex's own format for one run.
//!
//! `docs/specs/codex-custom-settings-contract.md` owns the rules. What a shared option decides is
//! refused here, also when the run doesn't use that option.
use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::{AgentWrapperError, AgentWrapperRunRequest};

pub(super) const EXT_CODEX_CONFIG_V1: &str = "backend.codex.config.v1";

/// All of it goes on Codex's command line.
const MAX_BYTES: usize = 32 * 1024;

const REFUSED: &[&str] = &[
    // Model and effort.
    "model",
    "model_reasoning_effort",
    "plan_mode_reasoning_effort",
    // Safety level and extra folders.
    "sandbox_mode",
    "sandbox_workspace_write",
    "sandbox_permissions",
    "default_permissions",
    "permissions",
    "windows",
    // A feature that Codex also takes at the top.
    "use_legacy_landlock",
    // Approval prompts.
    "approval_policy",
    "approvals_reviewer",
    "auto_review",
    "browser_use",
    "computer_use",
    // Project switch.
    "projects",
    "project_root_markers",
    // Any of these, from another place.
    "profile",
    "profiles",
    // Where resume and fork find a session.
    "sqlite_home",
    "experimental_thread_store",
    "experimental_thread_store_endpoint",
];

/// Under `features`. The last four are older names that Codex still takes for others in this list.
const REFUSED_FEATURES: &[&str] = &[
    "use_legacy_landlock",
    "network_proxy",
    "windows_sandbox_service",
    "exec_permission_approvals",
    "guardian_approval",
    "guardianv2",
    "request_permissions_tool",
    "write_stdin_approval",
    // Turning hooks on again also brings back an approval hook.
    "hooks",
    "codex_hooks",
    "request_permissions",
    "enable_experimental_windows_sandbox",
    "experimental_windows_sandbox",
];

/// At any depth below these.
const TOOL_OWNERS: &[&str] = &["mcp_servers", "apps", "plugins"];
const TOOL_APPROVAL: &[&str] = &["default_tools_approval_mode", "approval_mode"];

/// Every hook of 0.156.1 but the one that answers approval questions.
const OTHER_HOOKS: &[&str] = &[
    "pre_tool_use",
    "post_tool_use",
    "pre_compact",
    "post_compact",
    "session_start",
    "session_end",
    "subagent_start",
    "subagent_stop",
    "user_prompt_submit",
    "stop",
    "interrupt",
];

fn invalid(what: &str) -> AgentWrapperError {
    AgentWrapperError::InvalidRequest {
        message: format!("{EXT_CODEX_CONFIG_V1} {what}"),
    }
}

/// Only names from the lists above get here, so no error repeats what a caller wrote.
fn refused(name: &str) -> AgentWrapperError {
    invalid(&format!("must not set {name}"))
}

/// The settings by top-level name, or why the run is refused.
pub(super) fn requested(
    request: &AgentWrapperRunRequest,
) -> Result<BTreeMap<String, Value>, AgentWrapperError> {
    let Some(value) = request.extensions.get(EXT_CODEX_CONFIG_V1) else {
        return Ok(BTreeMap::new());
    };
    let settings = value
        .as_object()
        .ok_or_else(|| invalid("must be an object"))?;
    if value.to_string().len() > MAX_BYTES {
        return Err(invalid("must not be larger than 32 KiB"));
    }
    for (name, value) in settings {
        // Codex trims a name on the command line and splits it at dots, even inside quotes.
        let plain = |byte: u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_');
        if name.is_empty() || !name.bytes().all(plain) {
            return Err(invalid(
                "must have only plain names at the top: a-z, 0-9 and _",
            ));
        }
        check(name, value)?;
        if codex::config_value(value).is_none() {
            // Without the name: it can be anything, also something pasted by mistake.
            return Err(invalid("has a value that TOML cannot hold"));
        }
    }
    Ok(settings.clone().into_iter().collect())
}

fn check(name: &str, value: &Value) -> Result<(), AgentWrapperError> {
    if let Some(name) = REFUSED.iter().find(|refused| same(refused, name)) {
        return Err(refused(name));
    }
    match name {
        "features" => {
            for feature in keys(value) {
                if let Some(name) = REFUSED_FEATURES.iter().find(|name| same(name, feature)) {
                    return Err(refused(&format!("features.{name}")));
                }
            }
        }
        "agents" => {
            if find(value, &["config_file"]).is_some() {
                return Err(refused("agents.<name>.config_file"));
            }
        }
        "hooks" => hooks(value)?,
        owner if TOOL_OWNERS.contains(&owner) => {
            if let Some(name) = find(value, TOOL_APPROVAL) {
                return Err(refused(&format!("{name} in {owner}")));
            }
        }
        _ => {}
    }
    Ok(())
}

/// A `PermissionRequest` hook answers Codex's approval questions in place of the caller. Then the
/// model's own command can leave the sandbox. Codex runs it only when it is trusted and turned on, so
/// neither may come from here, for a hook from any source.
fn hooks(value: &Value) -> Result<(), AgentWrapperError> {
    const FOLDERS: &[&str] = &["managed_dir", "windows_managed_dir"];
    for key in keys(value) {
        for name in ["PermissionRequest"].iter().chain(FOLDERS) {
            if same(name, key) {
                return Err(refused(&format!("hooks.{name}")));
            }
        }
    }
    let states = value.as_object().into_iter().flatten();
    for (_, state) in states.filter(|(name, _)| same("state", name)) {
        let clear = state
            .as_object()
            .is_some_and(|hooks| hooks.keys().all(|key| is_other_hook(key)));
        if !clear {
            return Err(refused(
                "hooks.state for an approval hook, or for one it cannot tell apart",
            ));
        }
    }
    Ok(())
}

/// Codex names a hook `<where it is from>:<event>:<number>:<number>`. The first part can hold anything.
fn is_other_hook(key: &str) -> bool {
    let mut parts = key.rsplitn(4, ':');
    let mut number = || {
        parts.next().is_some_and(|part| {
            !part.is_empty() && part.len() <= 9 && part.bytes().all(|byte| byte.is_ascii_digit())
        })
    };
    let numbered = number() && number();
    let event = parts.next();
    let source = parts.next();
    numbered
        && event.is_some_and(|event| OTHER_HOOKS.contains(&event))
        && source.is_some_and(|source| !source.is_empty())
}

fn keys(value: &Value) -> impl Iterator<Item = &str> {
    let keys = value.as_object().into_iter().flat_map(Map::keys);
    keys.map(String::as_str)
}

/// The first of `names` that is a name anywhere in `value`.
fn find<'a>(value: &Value, names: &[&'a str]) -> Option<&'a str> {
    match value {
        Value::Object(object) => object.iter().find_map(|(key, value)| {
            let here = names.iter().find(|name| *name == key);
            here.copied().or_else(|| find(value, names))
        }),
        Value::Array(items) => items.iter().find_map(|item| find(item, names)),
        _ => None,
    }
}

/// Reads a name more widely than Codex does: case, spaces and `-` or `_` change nothing.
fn same(refused: &str, name: &str) -> bool {
    let plain = |name: &str| -> Vec<u8> {
        let bytes = name.bytes().filter(u8::is_ascii_alphanumeric);
        bytes.map(|byte| byte.to_ascii_lowercase()).collect()
    };
    plain(refused) == plain(name)
}

#[cfg(test)]
#[path = "tests/custom_settings.rs"]
mod tests;
