//! What one run tells Claude Code when it starts, beside its flags: effort, whose settings count, and the
//! caller's own.
use serde_json::{Map, Value};

use super::custom_settings;
use crate::{
    backends::run_options::{self, EXT_EFFORT_V1},
    AgentWrapperError, AgentWrapperRunRequest,
};

/// Claude Code uses its default for any other word, and says so only on stderr.
const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
/// It beats the flag and every settings file.
const EFFORT_ENV: &str = "CLAUDE_CODE_EFFORT_LEVEL";

#[derive(Clone, Debug, Default)]
pub(super) struct LaunchSettings {
    effort: Option<String>,
    custom: Map<String, Value>,
    trust_project: bool,
}

impl LaunchSettings {
    pub(super) fn requested(
        request: &AgentWrapperRunRequest,
        approval_hooks: bool,
    ) -> Result<Self, AgentWrapperError> {
        let effort = run_options::effort(request)?;
        if effort
            .as_deref()
            .is_some_and(|word| !EFFORTS.contains(&word))
        {
            return Err(AgentWrapperError::InvalidRequest {
                message: format!("{EXT_EFFORT_V1} must be one of: {}", EFFORTS.join(" | ")),
            });
        }
        Ok(Self {
            effort,
            custom: custom_settings::requested(request, approval_hooks)?,
            trust_project: run_options::project_settings(request)?,
        })
    }

    /// The settings files that count, for `--setting-sources`. It also decides about the project's
    /// instructions, skills, agents, hooks and MCP servers.
    pub(super) fn sources(&self) -> &'static str {
        if self.trust_project {
            "user,project,local"
        } else {
            "user"
        }
    }

    pub(super) fn env(&self) -> Option<(&'static str, &str)> {
        Some((EFFORT_ENV, self.effort.as_deref()?))
    }

    pub(super) fn has_custom(&self) -> bool {
        !self.custom.is_empty()
    }

    /// For `--settings`. The effort is in here too, because the user's settings file can hold an
    /// environment that beats the one of the run. One wrong value makes Claude Code drop all of this, so
    /// it must not be the only place of the effort.
    pub(super) fn settings(&self) -> Map<String, Value> {
        let mut settings = self.custom.clone();
        if let Some((name, word)) = self.env() {
            settings.insert("env".into(), serde_json::json!({ name: word }));
        }
        settings
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use crate::backends::run_options::EXT_PROJECT_SETTINGS_V1;

    fn ask(options: Value) -> Result<LaunchSettings, AgentWrapperError> {
        let options = options.as_object().unwrap().clone();
        let request = AgentWrapperRunRequest {
            extensions: options.into_iter().collect(),
            ..Default::default()
        };
        LaunchSettings::requested(&request, false)
    }

    #[test]
    fn nothing_asked_leaves_only_the_project_out() {
        let settings = ask(json!({})).unwrap();
        assert_eq!(settings.sources(), "user");
        assert_eq!((settings.env(), settings.settings()), (None, Map::new()));
        let settings = ask(json!({ EXT_PROJECT_SETTINGS_V1: true })).unwrap();
        assert_eq!(settings.sources(), "user,project,local");
    }

    #[test]
    fn the_effort_is_in_both_places_and_beside_the_callers_settings() {
        let settings = ask(json!({
            EXT_EFFORT_V1: "low",
            custom_settings::EXT_CLAUDE_CONFIG_V1: {"language": "German"},
        }));
        let settings = settings.unwrap();
        assert_eq!(settings.env(), Some((EFFORT_ENV, "low")));
        assert_eq!(
            Value::Object(settings.settings()),
            json!({"language": "German", "env": {EFFORT_ENV: "low"}})
        );
    }

    #[test]
    fn a_word_that_claude_code_would_ignore_is_refused() {
        for word in ["banana", "HIGH", "auto"] {
            let error = ask(json!({ EXT_EFFORT_V1: word })).unwrap_err();
            let AgentWrapperError::InvalidRequest { message } = error else {
                panic!("{error:?}")
            };
            assert!(message.contains("low | medium") && !message.contains(word));
        }
    }
}
