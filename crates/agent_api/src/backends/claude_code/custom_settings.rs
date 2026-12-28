//! `backend.claude_code.config.v1`: settings in Claude Code's own format for one run.
//!
//! `docs/specs/claude-code-custom-settings-contract.md` owns the rules. What a shared option decides is
//! refused here, also when the run doesn't use that option.
use serde_json::{Map, Value};

use super::super::custom_settings::{keys, same, CustomSettings};
use crate::{AgentWrapperError, AgentWrapperRunRequest};

pub(super) const EXT_CLAUDE_CONFIG_V1: &str = "backend.claude_code.config.v1";
const OPTION: CustomSettings = CustomSettings(EXT_CLAUDE_CONFIG_V1);

const REFUSED: &[&str] = &[
    // Model and effort. A named agent brings its own model and tools, and fast mode can change the model.
    "model",
    "fallbackModel",
    "modelOverrides",
    "availableModels",
    "availableModelsMatch",
    "deniedModels",
    "modelCatalogUrl",
    "modelCatalogPublicKey",
    "enforceAvailableModels",
    "switchModelsOnFlag",
    "fastMode",
    "agent",
    "effortLevel",
    "lockedEffortLevel",
    "maxEffortLevel",
    "alwaysThinkingEnabled",
    "modelSettings",
    "ultracode",
    // The run has an environment of its own, and names in here decide the model, the effort and more.
    "env",
    // Safety level and extra folders.
    "permissions",
    "sandbox",
    "isolation",
    "processWrapper",
    // Approval prompts.
    "autoMode",
    "useAutoModeDuringPlan",
    "skipAutoPermissionPrompt",
    "skipDangerousModePermissionPrompt",
    "askUserQuestionTimeout",
    "dialogExpiry",
    "isolatePeerMachines",
    // Turning hooks on again also brings back an approval hook.
    "disableAllHooks",
    // A plugin can hold an approval hook, and Claude Code asks nobody whether to trust it.
    "enabledPlugins",
    "prependPlugins",
    "appendPlugins",
    "extraKnownMarketplaces",
    "additionalMarketplaces",
    "pluginRedirects",
    // Someone else could answer or prompt in the caller's place.
    "crossSessionInbound",
    "channelsEnabled",
    "allowedChannelPlugins",
    "remoteControlAtStartup",
    "remoteControl",
    "remoteTools",
    "disableReplyCheck",
    "allowClaudeInChromeWithManagedMcp",
    "allowNestedModelAccessUnderForceLogin",
    "allowedProviders",
    "allowedAdminConsoleOrgUUIDs",
    // Project switch.
    "additionalDirectoryConfigRoots",
    "enableAllProjectMcpServers",
    "enabledMcpjsonServers",
    // Any of these, from another place.
    "policyHelper",
    "policyHelpers",
    "parentSettingsBehavior",
    "managedSourcesBehavior",
    "wslInheritsWindowsSettings",
    "managedMcpServers",
    // Where resume and fork find a session, and for how long.
    "cleanupPeriodDays",
];

/// The first two answered a permission question in a test of every hook of 2.1.274. The others are for
/// questions too.
pub(super) const REFUSED_HOOKS: &[&str] = &[
    "PreToolUse",
    "PermissionRequest",
    "PermissionDenied",
    "Elicitation",
    "ElicitationResult",
    "PreSkillShellCommand",
];

/// The settings, or why the run is refused. `approval_hooks` lets hooks in that can answer a permission
/// question.
pub(super) fn requested(
    request: &AgentWrapperRunRequest,
    approval_hooks: bool,
) -> Result<Map<String, Value>, AgentWrapperError> {
    let Some(settings) = OPTION.requested(request)? else {
        return Ok(Map::new());
    };
    for (name, value) in settings {
        if let Some(name) = REFUSED.iter().find(|refused| same(refused, name)) {
            return Err(OPTION.refused(name));
        }
        if same("hooks", name) && !approval_hooks {
            let mut hooks = keys(value);
            let refused =
                hooks.find_map(|hook| REFUSED_HOOKS.iter().find(|refused| same(refused, hook)));
            if let Some(hook) = refused {
                return Err(OPTION.refused(&format!("hooks.{hook}")));
            }
        }
    }
    Ok(settings.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn new_model_approval_and_plugin_controls_are_refused_without_their_values() {
        for name in [
            "availableModelsMatch",
            "deniedModels",
            "lockedEffortLevel",
            "allowNestedModelAccessUnderForceLogin",
            "allowedProviders",
            "allowClaudeInChromeWithManagedMcp",
            "pluginRedirects",
            "disableReplyCheck",
            "alwaysThinkingEnabled",
            "dialogExpiry",
            "isolatePeerMachines",
            // Not in the program's own list of settings.
            "additionalDirectoryConfigRoots",
            "allowedAdminConsoleOrgUUIDs",
            "isolation",
            "modelCatalogPublicKey",
            "modelCatalogUrl",
            "remoteControl",
            "remoteTools",
            "policyHelpers",
        ] {
            assert_eq!(
                ask(json!({name: "SECRET"})),
                Err(format!("{EXT_CLAUDE_CONFIG_V1} must not set {name}"))
            );
        }
        assert_eq!(
            ask(json!({"hooks": {"PreSkillShellCommand": []}})),
            Err(format!(
                "{EXT_CLAUDE_CONFIG_V1} must not set hooks.PreSkillShellCommand"
            ))
        );
    }

    fn ask(value: Value) -> Result<Map<String, Value>, String> {
        let request = AgentWrapperRunRequest {
            extensions: [(EXT_CLAUDE_CONFIG_V1.to_string(), value)].into(),
            ..Default::default()
        };
        requested(&request, false).map_err(|error| match error {
            AgentWrapperError::InvalidRequest { message } => message,
            other => panic!("{other:?}"),
        })
    }

    #[test]
    fn harmless_settings_and_ordinary_hooks_go_through_as_they_are() {
        for settings in [
            json!({}),
            json!({"language": "German", "somethingNew": {"model": 1}}),
            json!({"hooks": {"PostToolUse": [{"hooks": [{"type": "command", "command": "log"}]}],
                             "SessionStart": []}}),
        ] {
            assert_eq!(Value::Object(ask(settings.clone()).unwrap()), settings);
        }
    }

    #[test]
    fn what_a_shared_option_decides_is_refused_in_any_spelling_and_without_the_value() {
        for (settings, name) in [
            (json!({"model": "SECRET"}), "model"),
            (json!({"Effort_Level": "SECRET"}), "effortLevel"),
            (json!({"env": {"A": "SECRET"}}), "env"),
            (json!({"sandbox": {"enabled": false}}), "sandbox"),
            (json!({"disableAllHooks": false}), "disableAllHooks"),
            (json!({"hooks": {"PreToolUse": []}}), "hooks.PreToolUse"),
            (
                json!({"hooks": {"Stop": [], "permission_request": ["SECRET"]}}),
                "hooks.PermissionRequest",
            ),
        ] {
            let expected = format!("{EXT_CLAUDE_CONFIG_V1} must not set {name}");
            assert_eq!(ask(settings), Err(expected));
        }
        for wrong in [json!(null), json!("SECRET"), json!([1])] {
            let expected = format!("{EXT_CLAUDE_CONFIG_V1} must be an object");
            assert_eq!(ask(wrong), Err(expected));
        }
        let large = ask(json!({"language": "x".repeat(33 * 1024)}));
        assert!(large
            .unwrap_err()
            .ends_with("must not be larger than 32 KiB"));
    }
}
