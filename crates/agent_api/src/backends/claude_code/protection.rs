//! How one run of Claude Code is protected: the sandbox, the tools that need no question, and what of the
//! user's settings may not count.
//!
//! `docs/specs/claude-code-session-mapping-contract.md` owns the rules. `agent check claude_code` tests them on
//! the real program.
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use claude_code::{
    ClaudeClient, ClaudeClientBuilder, ClaudeCodeError, ClaudePrintRequest, ClaudeProcessCustody,
};
use serde_json::{Map, Value};

use self::{folders::open_folders, plugins::plugins_with_approval_hooks};
use super::{
    custom_settings::{EXT_CLAUDE_CONFIG_V1, REFUSED_HOOKS},
    harness::ClaudeBackendError,
    launch_settings::LaunchSettings,
};
use crate::backends::run_options::{Protection, SafetyLevel, Warning};

mod folders;
mod plugins;

/// Commands run in the sandbox. `WebFetch` is not here: it reaches the network from outside of it.
const ALLOWED: &[&str] = &["Bash", "Read", "Skill", "WebSearch"];

/// All that `read_only` has. Others write without a question and outside the sandbox, such as `EnterWorktree`
/// and `CronCreate`, and a new version can bring more.
const READ_ONLY_TOOLS: &str = "Agent,Bash,Glob,Grep,ListAgents,Monitor,Read,ReportFindings,SendMessage,Skill,\
    TaskCreate,TaskGet,TaskList,TaskOutput,TaskStop,TaskUpdate,TodoWrite,ToolSearch,WebFetch,WebSearch";

/// A sub-agent can ask for a copy of the project. Claude Code itself writes it, outside the sandbox.
const NO_COPIES: &str = "echo 'a read_only run makes no copy of the project' >&2; exit 1";
const COPIES: &str = "WorktreeCreate";

const NOT_ENFORCED: &str =
    "the sandbox cannot be enforced: an administrator's settings for Claude Code \
    turn it off or open it";
const OTHER_MANAGED: &str =
    "the sandbox cannot be enforced: an administrator's settings for Claude Code \
    replace those of the run";
/// Claude Code puts its own temporary files here, and commands may write there at every level.
const TEMP_DIR_ENV: &str = "CLAUDE_CODE_TMPDIR";

/// The caller's limit, for the questions before the run and the run together.
#[derive(Clone, Copy)]
pub(super) struct Limit {
    pub(super) started_at: Instant,
    pub(super) limit: Option<Duration>,
}

impl Limit {
    /// The client for the next step, with what is left.
    pub(super) fn client(
        &self,
        builder: &ClaudeClientBuilder,
    ) -> Result<ClaudeClient, ClaudeCodeError> {
        let left = self
            .limit
            .map(|limit| limit.saturating_sub(self.started_at.elapsed()));
        if let Some(timeout) = self.limit.filter(|_| left == Some(Duration::ZERO)) {
            return Err(ClaudeCodeError::Timeout { timeout });
        }
        Ok(builder.clone().timeout(left).build())
    }

    /// The caller knows only the whole limit.
    pub(super) fn error(&self, error: ClaudeCodeError) -> ClaudeCodeError {
        match (error, self.limit) {
            (ClaudeCodeError::Timeout { .. }, Some(timeout)) => {
                ClaudeCodeError::Timeout { timeout }
            }
            (error, _) => error,
        }
    }
}

/// What a run needs on disk while it lasts.
pub(super) struct RunFiles {
    dir: tempfile::TempDir,
    /// For the temporary files of a `read_only` run.
    temp: tempfile::TempDir,
    /// The sandbox leaves this folder behind, with nothing but an empty one in it.
    leftover: Option<PathBuf>,
}

impl RunFiles {
    fn new(working_dir: Option<&Path>) -> io::Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("unified-agent-api-")
            .tempdir()?;
        let settings = working_dir.map(|dir| dir.join(".claude"));
        Ok(Self {
            dir,
            temp: short_temp_folder()?,
            leftover: settings.filter(|folder| !folder.exists()),
        })
    }

    fn plugin(&self) -> PathBuf {
        self.dir.path().join("plugin")
    }

    /// Claude Code takes the hooks of a plugin at every level.
    fn write_plugin(&self, hooks: Map<String, Value>) -> io::Result<()> {
        let about = serde_json::json!({
            "name": "unified-agent-api",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "The hooks of this run",
        });
        for (folder, file, content) in [
            (".claude-plugin", "plugin.json", about),
            ("hooks", "hooks.json", serde_json::json!({ "hooks": hooks })),
        ] {
            let folder = self.plugin().join(folder);
            fs::create_dir_all(&folder)?;
            fs::write(folder.join(file), content.to_string())?;
        }
        Ok(())
    }
}

/// With a path of more than 44 bytes, its own part included, Claude Code gives commands the folder of all
/// sessions instead. On macOS the usual temporary folder is longer than that.
fn short_temp_folder() -> io::Result<tempfile::TempDir> {
    let folder = |place: &Path| tempfile::Builder::new().prefix("uaa-").tempdir_in(place);
    let short = cfg!(unix).then(|| fs::canonicalize("/tmp").and_then(|place| folder(&place)));
    match short {
        Some(Ok(short)) => Ok(short),
        _ => folder(&std::env::temp_dir()),
    }
}

impl Drop for RunFiles {
    fn drop(&mut self) {
        if let Some(folder) = &self.leftover {
            // Only when it is empty.
            let _ = fs::remove_dir(folder.join(".cc-writes"));
            let _ = fs::remove_dir(folder);
        }
    }
}

/// What decides about the protection of a run.
pub(super) struct Run<'a> {
    pub(super) protection: Protection,
    /// The host has a boundary of its own around the run.
    pub(super) external_sandbox: bool,
    pub(super) launch: &'a LaunchSettings,
    pub(super) working_dir: Option<&'a Path>,
    pub(super) add_dirs: &'a [PathBuf],
}

fn not_started(message: impl Into<String>) -> ClaudeBackendError {
    ClaudeBackendError::NotStarted {
        message: message.into(),
    }
}

fn no_files(error: io::Error) -> ClaudeBackendError {
    not_started(format!("the files of the run cannot be written: {error}"))
}

/// Tests the sandbox when the run needs one, and puts everything about its protection into the request and
/// into the client. The files must stay until the run has ended.
pub(super) async fn protect(
    run: Run<'_>,
    builder: &mut ClaudeClientBuilder,
    limit: Limit,
    custody: &ClaudeProcessCustody,
    mut request: ClaudePrintRequest,
    warnings: &mut Vec<Warning>,
) -> Result<(ClaudePrintRequest, Option<RunFiles>), ClaudeBackendError> {
    let failed = |error| ClaudeBackendError::Spawn(limit.error(error));
    let mut open = run.external_sandbox || run.protection.level == Some(SafetyLevel::FullAccess);
    request = request.setting_sources(run.launch.sources());
    if !open {
        match check_sandbox(builder, limit, custody, &request).await {
            Ok(()) => {}
            Err(ClaudeCodeError::SandboxUnavailable { .. })
                if run.protection.run_without_sandbox =>
            {
                open = true;
                warnings.push(Warning::NoSandbox);
            }
            Err(error) => return Err(failed(error)),
        }
    }
    let sandbox = match open {
        true => serde_json::json!({"enabled": false}),
        false => sandbox(),
    };
    let mut settings = run.launch.settings();
    settings.insert("sandbox".into(), sandbox.clone());
    // Protects nothing, and Claude Code takes it out of managed settings: a command in the sandbox needs no
    // question.
    if !open {
        settings["sandbox"]["autoAllowBashIfSandboxed"] = Value::Bool(true);
    }

    let files = RunFiles::new(run.working_dir).map_err(no_files)?;
    let level = run.protection.level.filter(|_| !open);
    if level == Some(SafetyLevel::ReadOnly) {
        // The usual one belongs to all of the user's sessions. The user's settings can hold another one, and
        // they beat the environment.
        let folder = files.temp.path().display().to_string();
        *builder = builder.clone().env(TEMP_DIR_ENV, folder.clone());
        let env = settings.entry("env").or_insert_with(|| Map::new().into());
        env[TEMP_DIR_ENV] = Value::String(folder);
    }
    let mut managed = level.map(|level| managed(level, run.protection.approval_hooks, &files));
    let mut answer = Value::Null;
    if !open || run.launch.has_custom() {
        let mut question = request.clone().settings(text(&settings));
        if let Some(managed) = &managed {
            question = question.managed_settings(managed.to_string());
        }
        let client = limit.client(builder).map_err(failed)?;
        let asked = client.settings_of_run_with_custody(&question, custody);
        answer = asked.await.map_err(failed)?;
        // One wrong value, and Claude Code goes on without any of them.
        if run.launch.has_custom() && source(&answer, "flagSettings").is_none() {
            return Err(not_started(format!(
                "{EXT_CLAUDE_CONFIG_V1} has a value that Claude Code does not accept"
            )));
        }
    }
    if open {
        request = request.permission_mode("bypassPermissions");
        return Ok((request.settings(text(&settings)), None));
    }

    if let Some(shell) = limit.client(builder).map_err(failed)?.shell_for_sandbox() {
        *builder = builder.clone().env(shell.0, shell.1);
    }
    let client = limit.client(builder).map_err(failed)?;
    let config_dir = client.config_dir();
    if let Some(managed) = &managed {
        if !holds(
            managed,
            source(&answer, "policySettings").unwrap_or(&Value::Null),
        ) {
            return Err(not_started(OTHER_MANAGED));
        }
    }
    if !holds(&sandbox, &answer["effective"]["sandbox"]) {
        return Err(not_started(NOT_ENFORCED));
    }

    let mut hooks = Map::new();
    let memory = memory_folders(config_dir.as_deref());
    request = request.permission_mode("acceptEdits");
    if let (Some(level), Some(managed)) = (level, &mut managed) {
        keep_the_users_rules(managed, &answer, config_dir.as_deref(), run.working_dir);
        for rule in memory {
            push(&mut managed["permissions"]["deny"], rule);
        }
        if !run.protection.approval_hooks {
            hooks = ordinary_hooks(&answer);
            let refused = plugins_with_approval_hooks(&client, custody, &answer).await;
            let refused = refused.map_err(failed)?;
            if !refused.is_empty() {
                let refused = refused.into_iter().map(|id| (id, Value::Bool(false)));
                settings.insert("enabledPlugins".into(), Value::Object(refused.collect()));
            }
        }
        if level == SafetyLevel::ReadOnly {
            let folders = open_folders(&run, &answer, &client);
            managed["sandbox"]["filesystem"]["denyWrite"] = serde_json::json!(folders);
            let refuse =
                serde_json::json!([{"hooks": [{"type": "command", "command": NO_COPIES}]}]);
            hooks.insert(COPIES.into(), refuse);
            let tools = match without_hooks(&answer)
                || settings.get("disableAllHooks") == Some(&Value::Bool(true))
            {
                // Then nothing would refuse the copy.
                true => READ_ONLY_TOOLS.trim_start_matches("Agent,"),
                false => READ_ONLY_TOOLS,
            };
            request = request.permission_mode("dontAsk").tools([tools]);
        }
        request = request.managed_settings(managed.to_string());
    } else {
        request = request.disallowed_tools(memory);
    }
    request = request.settings(text(&settings));

    let client = limit.client(builder).map_err(failed)?;
    let only_read = client.read_only_mcp_tools_with_custody(&request, custody);
    let mcp_tools = only_read.await.map_err(failed)?;
    if let Some(managed) = &mut managed {
        for tool in mcp_tools {
            push(&mut managed["permissions"]["allow"], tool);
        }
        request = request.managed_settings(managed.to_string());
    } else {
        let own = ALLOWED.iter().map(|tool| tool.to_string());
        request = request.allowed_tools(own.chain(mcp_tools));
    }
    if !hooks.is_empty() {
        files.write_plugin(hooks).map_err(no_files)?;
        request = request.plugin_dirs([files.plugin().display().to_string()]);
    }
    Ok((request, Some(files)))
}

/// Claude Code lets the `Write` tool keep notes here for later sessions, outside of the working folder.
fn memory_folders(config_dir: Option<&Path>) -> Vec<String> {
    let folders = ["projects", "agent-memory"].into_iter();
    let folders = folders.filter_map(|name| Some(config_dir?.join(name)));
    folders.map(|folder| no_edits(&folder)).collect()
}

fn no_edits(folder: &Path) -> String {
    format!("Edit(/{}/**)", folder.display())
}

fn text(settings: &Map<String, Value>) -> String {
    Value::Object(settings.clone()).to_string()
}

fn sandbox() -> Value {
    serde_json::json!({
        "enabled": true,
        "failIfUnavailable": true,
        "allowUnsandboxedCommands": false,
        "filesystem": {"disabled": false},
        // On macOS this lets commands start programs outside the sandbox.
        "allowAppleEvents": false,
    })
}

/// Settings that beat the user's.
fn managed(level: SafetyLevel, approval_hooks: bool, files: &RunFiles) -> Value {
    let read_only = level == SafetyLevel::ReadOnly;
    let deny: &[&str] = match read_only {
        true => &["Edit", "Write", "NotebookEdit"],
        false => &[],
    };
    let mut managed = serde_json::json!({
        "allowManagedPermissionRulesOnly": true,
        "permissions": {"allow": ALLOWED, "deny": deny, "ask": [], "disableBypassPermissionsMode": "disable"},
        "sandbox": sandbox(),
    });
    // No other settings have this one, so it also shows whose settings count.
    let own = no_edits(files.dir.path());
    push(&mut managed["permissions"]["deny"], own);
    if read_only {
        managed["sandbox"]["network"] =
            serde_json::json!({"allowManagedDomainsOnly": true, "allowAllUnixSockets": false});
    }
    if !approval_hooks {
        // Also stops the hooks of skills and agents. Those of a plugin still run.
        managed["strictPluginOnlyCustomization"] = serde_json::json!(["hooks"]);
    }
    managed
}

/// Whether everything of `wanted` counts. Claude Code leaves ours out where an administrator has settings of
/// their own.
fn holds(wanted: &Value, found: &Value) -> bool {
    match wanted {
        Value::Object(entries) => entries
            .iter()
            .all(|(name, wanted)| holds(wanted, &found[name])),
        Value::Array(items) => {
            let found = found.as_array().map(Vec::as_slice).unwrap_or_default();
            items.iter().all(|item| found.contains(item))
        }
        _ => wanted == found,
    }
}

async fn check_sandbox(
    builder: &ClaudeClientBuilder,
    limit: Limit,
    custody: &ClaudeProcessCustody,
    request: &ClaudePrintRequest,
) -> Result<(), ClaudeCodeError> {
    let client = limit.client(builder)?;
    let refused = match client.check_sandbox_with_custody(false, custody).await {
        Err(refused @ ClaudeCodeError::SandboxUnavailable { .. }) => refused,
        other => return other,
    };
    // In some containers it starts only the weaker way, which is the user's to choose.
    let client = limit.client(builder)?;
    let settings = client.settings_of_run_with_custody(request, custody).await;
    let weaker = |settings: Value| {
        settings["effective"]["sandbox"]["enableWeakerNestedSandbox"] == Value::Bool(true)
    };
    match settings.is_ok_and(weaker) {
        true => {
            let client = limit.client(builder)?;
            client.check_sandbox_with_custody(true, custody).await
        }
        false => Err(refused),
    }
}

fn source<'a>(answer: &'a Value, name: &str) -> Option<&'a Value> {
    let mut sources = answer["sources"].as_array()?.iter();
    let source = sources.find(|source| source["source"] == name)?;
    Some(&source["settings"])
}

/// The user's settings and the project's, each with the folder that a path in it starts from.
fn saved<'a>(
    answer: &'a Value,
    config_dir: Option<&'a Path>,
    working_dir: Option<&'a Path>,
) -> impl Iterator<Item = (&'a Value, Option<&'a Path>)> {
    [
        ("userSettings", config_dir),
        ("projectSettings", working_dir),
        ("localSettings", working_dir),
    ]
    .into_iter()
    .filter_map(move |(name, folder)| Some((source(answer, name)?, folder)))
}

fn push(list: &mut Value, item: String) {
    if let Some(list) = list.as_array_mut() {
        list.push(Value::String(item));
    }
}

fn texts(list: &Value) -> impl Iterator<Item = &str> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// With only our rules, Claude Code also drops those that forbid something or ask.
///
/// A command that the user keeps out of the sandbox would still run outside of it. No setting takes that back,
/// so it is forbidden.
fn keep_the_users_rules(
    managed: &mut Value,
    answer: &Value,
    config_dir: Option<&Path>,
    working_dir: Option<&Path>,
) {
    for (settings, folder) in saved(answer, config_dir, working_dir) {
        for kind in ["deny", "ask"] {
            for rule in texts(&settings["permissions"][kind]) {
                push(
                    &mut managed["permissions"][kind],
                    from_anywhere(rule, folder),
                );
            }
        }
        for command in texts(&settings["sandbox"]["excludedCommands"]) {
            let command = command.replace('\\', r"\\");
            let command = command.replace('(', r"\(").replace(')', r"\)");
            push(
                &mut managed["permissions"]["deny"],
                format!("Bash({command})"),
            );
        }
    }
}

/// `Read(/x)` means a path below the folder of the settings file, and here that would be another one.
fn from_anywhere(rule: &str, folder: Option<&Path>) -> String {
    let path = rule.split_once('(').filter(|(tool, path)| {
        matches!(*tool, "Read" | "Edit" | "Write")
            && path.starts_with('/')
            && !path.starts_with("//")
    });
    match (path, folder) {
        (Some((tool, path)), Some(folder)) => format!("{tool}(/{}{path}", folder.display()),
        _ => rule.to_string(),
    }
}

fn add(hooks: &mut Map<String, Value>, event: &str, more: Vec<Value>) {
    let list = hooks
        .entry(event)
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(list) = list.as_array_mut() {
        list.extend(more);
    }
}

/// Whether the user or the project turned all hooks off. The other settings hold the switch that kept hooks out
/// of the question.
fn without_hooks(answer: &Value) -> bool {
    saved(answer, None, None).any(|(settings, _)| settings["disableAllHooks"] == true)
}

/// The hooks of the user, the project and the caller that cannot answer a permission question.
fn ordinary_hooks(answer: &Value) -> Map<String, Value> {
    let mut hooks = Map::new();
    let custom = source(answer, "flagSettings").map(|settings| (settings, None));
    let saved: Vec<_> = saved(answer, None, None).collect();
    if without_hooks(answer) {
        return hooks;
    }
    for (settings, _) in saved.into_iter().chain(custom) {
        for (event, list) in settings["hooks"].as_object().into_iter().flatten() {
            if !REFUSED_HOOKS.contains(&event.as_str()) {
                add(
                    &mut hooks,
                    event,
                    list.as_array().cloned().unwrap_or_default(),
                );
            }
        }
    }
    hooks
}

#[cfg(test)]
#[path = "tests/protection.rs"]
mod tests;
