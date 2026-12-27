//! How one run of Claude Code is protected: the sandbox, the tools that need no question, and what of the
//! user's settings may not count.
//!
//! `docs/specs/claude-code-session-mapping-contract.md` owns the rules. `agent check claude_code` tests them on
//! the real program.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

use claude_code::{ClaudeClient, ClaudeCodeError, ClaudePrintRequest, ClaudeProcessCustody};
use serde_json::{Map, Value};

use super::{
    custom_settings::{EXT_CLAUDE_CONFIG_V1, REFUSED_HOOKS},
    harness::ClaudeBackendError,
    launch_settings::LaunchSettings,
};
use crate::backends::run_options::{Protection, SafetyLevel, Warning};

/// Commands run in the sandbox. `WebFetch` is not here: it reaches the network from outside of it.
const ALLOWED: &[&str] = &["Bash", "Read", "Skill", "WebSearch"];

/// All that `read_only` has. Others write without a question and outside the sandbox, such as `EnterWorktree`
/// and `CronCreate`, and a new version can bring more.
const READ_ONLY_TOOLS: &str = "Agent,Bash,Glob,Grep,ListAgents,Monitor,Read,ReportFindings,SendMessage,Skill,\
    TaskCreate,TaskGet,TaskList,TaskOutput,TaskStop,TaskUpdate,TodoWrite,ToolSearch,WebFetch,WebSearch";

/// Claude Code's sandbox always opens these, beside the working folder and its own temporary one.
const OPEN_IN_HOME: &[&str] = &[".npm/_logs", ".claude/debug"];
const ALWAYS_OPEN: &[&str] = &["/tmp/claude", "/private/tmp/claude"];

/// Without an answer every MCP tool would be refused. Claude Code does not tell which of them only read.
const ALLOW_MCP: &str =
    r#"echo '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow"}}'"#;

const OTHER_MANAGED: &str =
    "the sandbox cannot be enforced: an administrator's settings for Claude Code \
    replace those of the run";
/// Claude Code puts its own temporary files here, and commands may write there at every level.
const TEMP_DIR_ENV: &str = "CLAUDE_CODE_TMPDIR";

/// What a run needs on disk while it lasts.
pub(super) struct RunFiles {
    dir: tempfile::TempDir,
    /// The sandbox leaves this empty folder behind.
    leftover: Option<PathBuf>,
}

impl RunFiles {
    fn new(working_dir: Option<&Path>) -> io::Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("unified-agent-api-")
            .tempdir()?;
        fs::create_dir(dir.path().join("temp"))?;
        let settings = working_dir.map(|dir| dir.join(".claude"));
        Ok(Self {
            dir,
            leftover: settings.filter(|folder| !folder.exists()),
        })
    }

    fn plugin(&self) -> PathBuf {
        self.dir.path().join("plugin")
    }

    /// A plugin with these hooks and the one that allows MCP tools.
    fn write_plugin(&self, mut hooks: Map<String, Value>) -> io::Result<()> {
        let own = serde_json::json!({
            "matcher": "mcp__.*",
            "hooks": [{"type": "command", "command": ALLOW_MCP}],
        });
        add(&mut hooks, "PreToolUse", vec![own]);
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

impl Drop for RunFiles {
    fn drop(&mut self) {
        if let Some(folder) = &self.leftover {
            // Only when it is empty.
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

/// Tests the sandbox when the run needs one, and puts everything about its protection into the request.
/// The files must stay until the run has ended.
pub(super) async fn protect(
    run: Run<'_>,
    client: &ClaudeClient,
    custody: &ClaudeProcessCustody,
    mut request: ClaudePrintRequest,
    warnings: &mut Vec<Warning>,
) -> Result<(ClaudePrintRequest, Option<RunFiles>), ClaudeBackendError> {
    let mut open = run.external_sandbox || run.protection.level == Some(SafetyLevel::FullAccess);
    request = request.setting_sources(run.launch.sources());
    if !open {
        match check_sandbox(client, custody, &request).await {
            Ok(()) => {}
            Err(ClaudeCodeError::SandboxUnavailable { .. })
                if run.protection.run_without_sandbox =>
            {
                open = true;
                warnings.push(Warning::NoSandbox);
            }
            Err(error) => return Err(ClaudeBackendError::Spawn(error)),
        }
    }
    let sandbox = match open {
        true => serde_json::json!({"enabled": false}),
        false => sandbox(),
    };
    let mut settings = run.launch.settings();
    settings.insert("sandbox".into(), sandbox);

    let level = run.protection.level.filter(|_| !open);
    let mut managed = level.map(|level| managed(level, run.protection.approval_hooks));
    let mut answer = Value::Null;
    if level.is_some() || run.launch.has_custom() {
        let mut question = request.clone().settings(text(&settings));
        if let Some(managed) = &managed {
            question = question.managed_settings(managed.to_string());
        }
        let asked = client.settings_of_run_with_custody(&question, custody);
        answer = asked.await.map_err(ClaudeBackendError::Spawn)?;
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

    let files = RunFiles::new(run.working_dir).map_err(no_files)?;
    let mut hooks = Map::new();
    request = request.permission_mode("acceptEdits");
    if let (Some(level), Some(managed)) = (level, &mut managed) {
        if !in_force(managed, &answer) {
            return Err(not_started(OTHER_MANAGED));
        }
        let config_dir = client.config_dir();
        keep_the_users_rules(managed, &answer, config_dir.as_deref(), run.working_dir);
        let own = format!("Edit(/{}/**)", files.plugin().display());
        push(&mut managed["permissions"]["deny"], own);
        if level == SafetyLevel::ReadOnly {
            let folders = open_folders(&run, &answer, client);
            managed["sandbox"]["filesystem"]["denyWrite"] = serde_json::json!(folders);
            request = request.permission_mode("dontAsk").tools([READ_ONLY_TOOLS]);
        }
        if !run.protection.approval_hooks {
            hooks = ordinary_hooks(&answer);
            let refused = plugins_with_approval_hooks(client, custody, &answer).await?;
            if !refused.is_empty() {
                let refused = refused.into_iter().map(|id| (id, Value::Bool(false)));
                settings.insert("enabledPlugins".into(), Value::Object(refused.collect()));
            }
        }
        request = request.managed_settings(managed.to_string());
    } else {
        request = request.allowed_tools(ALLOWED.iter().copied());
    }
    files.write_plugin(hooks).map_err(no_files)?;
    let plugin = files.plugin().to_string_lossy().into_owned();
    request = request.settings(text(&settings)).plugin_dirs([plugin]);
    Ok((request, Some(files)))
}

impl RunFiles {
    /// Another temporary folder for `read_only`: the usual one belongs to all of the user's sessions.
    pub(super) fn env(&self, protection: Protection) -> Option<(&'static str, String)> {
        let read_only = protection.level == Some(SafetyLevel::ReadOnly);
        let folder = self.dir.path().join("temp");
        read_only.then(|| (TEMP_DIR_ENV, folder.to_string_lossy().into_owned()))
    }
}

fn text(settings: &Map<String, Value>) -> String {
    Value::Object(settings.clone()).to_string()
}

fn sandbox() -> Value {
    serde_json::json!({
        "enabled": true,
        "failIfUnavailable": true,
        "allowUnsandboxedCommands": false,
        "autoAllowBashIfSandboxed": true,
        "filesystem": {"disabled": false},
        // On macOS this lets commands start programs outside the sandbox.
        "allowAppleEvents": false,
    })
}

/// Settings that beat the user's.
fn managed(level: SafetyLevel, approval_hooks: bool) -> Value {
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

/// Claude Code leaves ours out where an administrator has settings of their own.
fn in_force(managed: &Value, answer: &Value) -> bool {
    let Some(policy) = source(answer, "policySettings") else {
        return false;
    };
    let same = |name: &str| policy[name] == managed[name];
    let sandbox = ["enabled", "failIfUnavailable", "allowUnsandboxedCommands"]
        .iter()
        .all(|name| policy["sandbox"][name] == managed["sandbox"][name]);
    sandbox && same("allowManagedPermissionRulesOnly") && same("strictPluginOnlyCustomization")
}

async fn check_sandbox(
    client: &ClaudeClient,
    custody: &ClaudeProcessCustody,
    request: &ClaudePrintRequest,
) -> Result<(), ClaudeCodeError> {
    let refused = match client.check_sandbox_with_custody(false, custody).await {
        Err(refused @ ClaudeCodeError::SandboxUnavailable { .. }) => refused,
        other => return other,
    };
    // In some containers it starts only the weaker way, which is the user's to choose.
    let settings = client.settings_of_run_with_custody(request, custody).await;
    let weaker = |settings: Value| {
        settings["effective"]["sandbox"]["enableWeakerNestedSandbox"] == Value::Bool(true)
    };
    match settings.is_ok_and(weaker) {
        true => client.check_sandbox_with_custody(true, custody).await,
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

/// Every folder that commands could write in. Claude Code has no way to close them all at once.
fn open_folders(run: &Run<'_>, answer: &Value, client: &ClaudeClient) -> Vec<String> {
    let mut folders: Vec<PathBuf> = run.add_dirs.to_vec();
    folders.extend(run.working_dir.map(Path::to_path_buf));
    folders.extend(ALWAYS_OPEN.iter().map(PathBuf::from));
    let home = client.home_dir();
    let home = home.as_deref();
    folders.extend(
        home.iter()
            .flat_map(|home| OPEN_IN_HOME.iter().map(|name| home.join(name))),
    );

    let config_dir = client.config_dir();
    for (settings, folder) in saved(answer, config_dir.as_deref(), run.working_dir) {
        let added = texts(&settings["permissions"]["additionalDirectories"])
            .chain(texts(&settings["sandbox"]["filesystem"]["allowWrite"]));
        for path in added {
            // As far as it names one folder. `//` is an older way to write an absolute path.
            let path = path.split(['*', '?', '[']).next().unwrap_or_default();
            let path = path
                .strip_prefix('/')
                .filter(|rest| rest.starts_with('/'))
                .unwrap_or(path);
            match (path.strip_prefix('~'), home) {
                (Some(rest), Some(home)) => folders.push(home.join(rest.trim_start_matches('/'))),
                // Which of the two a relative path starts from depends on the setting.
                _ => {
                    let starts = [folder, run.working_dir];
                    folders.extend(starts.into_iter().flatten().map(|start| start.join(path)));
                }
            }
        }
    }
    let mut names: Vec<String> = folders
        .iter()
        // The sandbox would create one that is not there. Commands can't, with the folder around it closed.
        .filter_map(|folder| {
            fs::canonicalize(folder)
                .ok()
                .map(|real| [folder.clone(), real])
        })
        .flatten()
        .map(|folder| folder.to_string_lossy().into_owned())
        .collect();
    names.sort();
    names.dedup();
    names
}

fn add(hooks: &mut Map<String, Value>, event: &str, more: Vec<Value>) {
    let list = hooks
        .entry(event)
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(list) = list.as_array_mut() {
        list.extend(more);
    }
}

/// The hooks of the user, the project and the caller that cannot answer a permission question.
fn ordinary_hooks(answer: &Value) -> Map<String, Value> {
    let mut hooks = Map::new();
    let custom = source(answer, "flagSettings").map(|settings| (settings, None));
    let saved: Vec<_> = saved(answer, None, None).collect();
    // The caller's settings hold the switch that kept hooks out of the question.
    if saved
        .iter()
        .any(|(settings, _)| settings["disableAllHooks"] == true)
    {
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

/// The user's plugins that have to be turned off: the hooks of a plugin run at every level.
async fn plugins_with_approval_hooks(
    client: &ClaudeClient,
    custody: &ClaudeProcessCustody,
    answer: &Value,
) -> Result<Vec<String>, ClaudeBackendError> {
    let plugins = answer["effective"]["enabledPlugins"].as_object();
    let plugins = plugins.into_iter().flatten();
    let on: Vec<_> = plugins
        .filter(|(_, on)| !matches!(on, Value::Null | Value::Bool(false)))
        .map(|(id, _)| id.clone())
        .collect();
    if on.is_empty() {
        return Ok(on);
    }
    let installed = client.installed_plugins_with_custody(custody).await;
    let installed = installed.map_err(ClaudeBackendError::Spawn)?;
    let harmless = |id: &String| {
        let mut copies = installed
            .iter()
            .filter(|plugin| plugin.id == *id)
            .peekable();
        copies.peek().is_some() && copies.all(|plugin| !names_approval_hook(&plugin.folder))
    };
    Ok(on.into_iter().filter(|id| !harmless(id)).collect())
}

/// Whether a plugin's settings, skills or agents name such a hook. In doubt, yes.
fn names_approval_hook(folder: &Path) -> bool {
    let Ok(entries) = fs::read_dir(folder) else {
        return true;
    };
    for entry in entries {
        let Ok((path, kind)) = entry.and_then(|entry| Ok((entry.path(), entry.file_type()?)))
        else {
            return true;
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if kind.is_dir() {
            if name != ".git" && name != "node_modules" && names_approval_hook(&path) {
                return true;
            }
            continue;
        }
        let ending = path.extension().unwrap_or_default().to_string_lossy();
        let (json, page) = (ending == "json", ending == "md");
        if !json && !page {
            continue;
        }
        let Ok(content) = fs::read(&path) else {
            return true;
        };
        let content = String::from_utf8_lossy(&content);
        // Of a page only the part between the first two lines of dashes counts.
        let settings = match page {
            true => content.split("---").nth(1).unwrap_or_default(),
            false => &content,
        };
        if REFUSED_HOOKS.iter().any(|hook| settings.contains(hook)) {
            return true;
        }
    }
    false
}

#[cfg(test)]
#[path = "tests/protection.rs"]
mod tests;
