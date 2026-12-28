//! What can be known before a run, without a model: whether the sandbox starts, which settings would count,
//! and where the user's plugins are.
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::{json, Value};
use tokio::process::Command;

use super::ClaudeClient;
use crate::{
    commands::{
        command::ClaudeCommandRequest,
        print::{ClaudeInputFormat, ClaudeOutputFormat, ClaudePrintRequest},
    },
    process, ClaudeCodeError, ClaudeProcessCustody, CommandOutput,
};

/// None of these runs a model. The client's own limit is for the run and can be none at all.
pub(super) const QUESTION_LIMIT: Duration = Duration::from_secs(30);
/// On Linux. The sandbox makes sockets there, and the system allows 108 bytes for the path of one.
const LONGEST_TEMP_DIR: usize = 74;
const SHELL_ENV: &str = "CLAUDE_CODE_SHELL";
const NO_ANSWER: &str = "Claude Code did not say which settings would apply";
const NO_ANSWER_IN_TIME: &str = "Claude Code did not answer in time";

fn no_sandbox<T>(reason: impl Into<String>) -> Result<T, ClaudeCodeError> {
    Err(ClaudeCodeError::SandboxUnavailable {
        reason: reason.into(),
    })
}

/// A plugin that the user installed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstalledPlugin {
    /// `<plugin>@<marketplace>`, as in the `enabledPlugins` setting.
    pub id: String,
    pub folder: PathBuf,
}

impl ClaudeClient {
    /// Starts the program that Claude Code's sandbox needs, once and with nothing to do.
    ///
    /// Claude Code itself only looks whether the programs are there. Where they cannot start a sandbox,
    /// every command of the model fails and the run still ends as a success.
    ///
    /// `weaker_nested` is for a user who set `sandbox.enableWeakerNestedSandbox`.
    pub async fn check_sandbox_with_custody(
        &self,
        weaker_nested: bool,
        custody: &ClaudeProcessCustody,
    ) -> Result<(), ClaudeCodeError> {
        let mut command = if cfg!(target_os = "linux") {
            let mut missing = ["bwrap", "socat"].iter();
            if let Some(name) = missing.find(|name| self.program(name).is_none()) {
                let package = if *name == "bwrap" { "bubblewrap" } else { name };
                return no_sandbox(format!(
                    "{name} is not installed (package {package}), and Claude Code's sandbox needs it"
                ));
            }
            if self.temp_dir().as_os_str().len() > LONGEST_TEMP_DIR {
                return no_sandbox(format!(
                    "the path of the temporary folder (TMPDIR) is longer than {LONGEST_TEMP_DIR} bytes, \
                     and Claude Code's sandbox makes sockets there"
                ));
            }
            let bwrap = self.program("bwrap").unwrap_or_default();
            let mut command = Command::new(&bwrap);
            command.args(["--new-session", "--die-with-parent", "--unshare-net"]);
            command.args(["--unshare-pid", "--ro-bind", "/", "/", "--dev", "/dev"]);
            if !weaker_nested {
                command.args(["--proc", "/proc"]);
            }
            command.arg("--").arg(bwrap).arg("--version");
            command
        } else if cfg!(target_os = "macos") {
            let mut command = Command::new("/usr/bin/sandbox-exec");
            // Inside another sandbox macOS starts only one with the very same rules. So this has a rule that nobody
            // else has, or it would start where Claude Code's own cannot.
            let profile =
                "(version 1)(allow default)(deny file-write* (literal \"/uaa-sandbox-test\"))";
            command.args(["-p", profile, "/usr/bin/true"]);
            command
        } else {
            return no_sandbox("Claude Code has no sandbox on this system");
        };
        process::apply_env(&mut command, &self.env);
        match self.ask(command, None, custody).await {
            Ok(output) if output.status.success() => Ok(()),
            // Nothing of the caller is in this command, so its own words are safe. The system can add others,
            // with something from the environment.
            Ok(output) => {
                let words = String::from_utf8_lossy(&output.stderr);
                let own = ["bwrap: ", "sandbox-exec: "];
                let words = words
                    .lines()
                    .find(|line| own.iter().any(|name| line.starts_with(name)));
                no_sandbox(match words {
                    Some(words) => words.chars().take(200).collect(),
                    None => "its helper program failed (details redacted)".to_string(),
                })
            }
            Err(ClaudeCodeError::Spawn { .. }) => no_sandbox("its helper program did not start"),
            Err(error) => Err(error),
        }
    }

    /// The variable that a run in the sandbox needs on Linux, unless the caller has set it.
    ///
    /// Claude Code runs commands in the user's shell. In `zsh`, its sandbox loses their exit codes: a command
    /// that failed is then a success for the model too. In `bash` it does not.
    pub fn shell_for_sandbox(&self) -> Option<(&'static str, String)> {
        if !cfg!(target_os = "linux") || self.variable(SHELL_ENV).is_some() {
            return None;
        }
        let bash = self.program("bash")?;
        Some((SHELL_ENV, bash.to_string_lossy().into_owned()))
    }

    /// The settings a run with `request` would use, as Claude Code itself reads them: `effective`, and
    /// `sources` with the part of each. No model, no hook and no MCP server is started, and no session
    /// is saved.
    ///
    /// Of the request only the settings, their sources and the managed settings count.
    pub async fn settings_of_run_with_custody(
        &self,
        request: &ClaudePrintRequest,
        custody: &ClaudeProcessCustody,
    ) -> Result<Value, ClaudeCodeError> {
        // Two switches: Claude Code drops the first where an administrator has settings, and the second
        // next to a wrong value.
        let managed = with(request.managed_settings.as_deref(), "allowManagedHooksOnly")?;
        let settings = with(request.settings.as_deref(), "disableAllHooks")?;
        let mut question = ClaudePrintRequest::new("")
            .no_prompt()
            .input_format(ClaudeInputFormat::StreamJson)
            .output_format(ClaudeOutputFormat::StreamJson)
            .strict_mcp_config(true)
            .no_session_persistence(true)
            .managed_settings(managed)
            .settings(settings);
        question.setting_sources = request.setting_sources.clone();
        let asked = json!({"type": "control_request", "request_id": "settings",
            "request": {"subtype": "get_settings"}});

        let command = self.command(question.argv());
        let input = format!("{asked}\n").into_bytes();
        let output = self.ask(command, Some(input), custody).await?;
        let answers = String::from_utf8_lossy(&output.stdout);
        let answers = answers
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok());
        let answers: Vec<_> = answers.collect();
        // 2.1.352 refuses startup before get_settings when an invalid --settings object also
        // configures the sandbox. Do not echo its validation text: it can contain the caller's values.
        let rejected = answers.iter().any(|answer| {
            answer["type"] == "result"
                && answer["startup_failure_reason"] == "sandbox_required_unavailable"
                && answer["errors"].as_array().into_iter().flatten()
                    .filter_map(Value::as_str)
                    .any(|text| text.starts_with("Sandbox required but unavailable: the settings passed with --settings or the SDK's settings option configure the sandbox but failed validation"))
        });
        if rejected {
            return Err(ClaudeCodeError::SettingsRejected);
        }
        let mut answers = answers
            .into_iter()
            .filter(|answer| answer["type"] == "control_response")
            .map(|mut answer| answer["response"]["response"].take());
        let answer = answers.find(|it| it["effective"].is_object() && it["sources"].is_array());
        answer.ok_or(ClaudeCodeError::SandboxNotEnforced { reason: NO_ANSWER })
    }

    /// Where the plugins are that the user installed, turned on or not.
    pub async fn installed_plugins_with_custody(
        &self,
        custody: &ClaudeProcessCustody,
    ) -> Result<Vec<InstalledPlugin>, ClaudeCodeError> {
        let list = ClaudeCommandRequest::new(["plugin", "list"]).arg("--json");
        let output = self.ask(self.command(list.argv()), None, custody).await?;
        let list: Value = serde_json::from_slice(&output.stdout)?;
        let list = list.as_array().into_iter().flatten();
        let plugins = list.filter_map(|plugin| {
            Some(InstalledPlugin {
                id: plugin["id"].as_str()?.to_string(),
                folder: plugin["installPath"].as_str()?.into(),
            })
        });
        Ok(plugins.collect())
    }

    pub(super) fn command(&self, args: Vec<String>) -> Command {
        let mut command = Command::new(self.resolve_binary());
        command.args(args);
        if let Some(dir) = &self.working_dir {
            command.current_dir(dir);
        }
        process::apply_env(&mut command, &self.env);
        command
    }

    async fn ask(
        &self,
        command: Command,
        input: Option<Vec<u8>>,
        custody: &ClaudeProcessCustody,
    ) -> Result<CommandOutput, ClaudeCodeError> {
        custody.ensure_open()?;
        self.ensure_home_prepared()?;
        let program = PathBuf::from(command.as_std().get_program());
        let own_limit = self.timeout.filter(|limit| *limit <= QUESTION_LIMIT);
        let limit = own_limit.unwrap_or(QUESTION_LIMIT);
        let asked = process::run_command_with_custody(
            command,
            &program,
            input,
            Some(limit),
            false,
            false,
            custody,
        );
        match asked.await {
            Err(ClaudeCodeError::Timeout { .. }) if own_limit.is_none() => {
                Err(ClaudeCodeError::SandboxNotEnforced {
                    reason: NO_ANSWER_IN_TIME,
                })
            }
            other => other,
        }
    }

    /// Where a program is that Claude Code would find by its name.
    fn program(&self, name: &str) -> Option<PathBuf> {
        let folders = self.variable("PATH")?;
        let mut files = std::env::split_paths(&folders).map(|folder| folder.join(name));
        files.find(|file| is_program(file))
    }
}

#[cfg(unix)]
fn is_program(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let found = std::fs::metadata(file);
    found.is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_program(file: &Path) -> bool {
    file.is_file()
}

/// The settings with one more switch turned on.
pub(super) fn with(settings: Option<&str>, switch: &str) -> Result<String, ClaudeCodeError> {
    let mut settings: Value = settings.map_or_else(|| Ok(json!({})), serde_json::from_str)?;
    let Some(object) = settings.as_object_mut() else {
        return Err(ClaudeCodeError::InvalidRequest(
            "settings must be a JSON object".to_string(),
        ));
    };
    object.insert(switch.to_string(), Value::Bool(true));
    Ok(settings.to_string())
}
