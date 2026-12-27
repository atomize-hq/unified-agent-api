//! `CodexClientBuilder::enforce_sandbox`: a sandbox that saved allow rules cannot open.
//!
//! With `--sandbox`, a command that an allow rule matches runs outside the sandbox. Codex 0.156.1 keeps it
//! inside when the run uses a permission profile that denies some path, so the run gets a profile of its
//! own that gives the same access and denies a path that does not exist. Codex does not document this;
//! `agent check codex` tests it. Settings and administrator limits can change or replace the profile, so
//! Codex is asked first what would apply.
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::{json, Map, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
    sync::oneshot,
};

use super::plugin_approvals::plugins_that_approve;
use crate::{
    builder::{ApprovalPolicy, ConfigOverride, ResolvedCliOverrides, SafetyOverride, SandboxMode},
    process_custody::drive_child,
    until_exit::UntilExit,
    CodexClient, CodexError, ExecProcessCustody,
};

/// An administrator who limits the profiles can allow this one by name.
const PROFILE: &str = "unified_agent_api";
const DENIED: &str = "/unified-agent-api/no-such-path";
const NO_ANSWER: &str = "Codex did not say which settings and limits would apply";
const NO_ANSWER_IN_TIME: &str = "Codex did not say in time which settings and limits would apply";
const UNDECIDED_TOOLS: &str =
    "a project lets tools of MCP servers run without approval, and Codex does not say if it would count";
/// The question runs no model. The client's own limit is for the run and can be none at all.
const QUESTION_LIMIT: Duration = Duration::from_secs(30);

/// What decides about the sandbox. The caller cannot set these next to the profile.
const CONFLICTS: &[&str] = &[
    "default_permissions",
    "permissions",
    "profile",
    "sandbox_mode",
    "sandbox_workspace_write",
];

/// Below these, at any depth, a saved approval lets a tool run that Codex would refuse.
const TOOL_OWNERS: &[&str] = &["mcp_servers", "apps", "plugins"];
const TOOL_APPROVALS: &[&str] = &["default_tools_approval_mode", "approval_mode"];

fn refuse<T>(reason: &'static str) -> Result<T, CodexError> {
    Err(CodexError::SandboxNotEnforced { reason })
}

impl CodexClient {
    /// For everything that starts Codex another way: there the rules could still open the sandbox.
    pub(crate) fn refuse_enforced_sandbox(&self) -> Result<(), CodexError> {
        match self.cli_overrides.enforce_sandbox {
            true => refuse("only stream_exec, stream_resume and stream_fork support it"),
            false => Ok(()),
        }
    }
}

/// Puts the profile in place of `--sandbox`, or says why it would not hold.
pub(super) async fn enforce(
    client: &CodexClient,
    overrides: &mut ResolvedCliOverrides,
    ignore_user_config: bool,
    env: &[(String, String)],
    dir: &Path,
    custody: &ExecProcessCustody,
) -> Result<(), CodexError> {
    let (level, base) = match overrides.sandbox_mode {
        Some(SandboxMode::ReadOnly) => ("read-only", ":read-only"),
        Some(SandboxMode::WorkspaceWrite) => ("workspace-write", ":workspace"),
        _ => return refuse("the sandbox mode must be read-only or workspace-write"),
    };
    check_options(overrides)?;

    let mut profile = json!({"extends": base, "filesystem": {DENIED: "deny"}});
    let mut asked = overrides.clone();
    set(&mut asked, &profile)?;
    let dir = match &overrides.cd {
        Some(cd) => dir.join(cd),
        None => dir.to_path_buf(),
    };
    let answers = ask(client, &asked, env, &dir, custody).await?;
    check_limits(&answers.limits, level)?;
    let effective = settings_of_the_run(&answers.settings, level, ignore_user_config)?;
    if effective["default_permissions"] != PROFILE
        || without_null(&effective["permissions"][PROFILE]) != profile
    {
        return refuse("another setting changes or replaces the permission profile");
    }
    if level == "workspace-write" {
        keep_user_settings(&mut profile, &effective["sandbox_workspace_write"])?;
    }
    set(overrides, &profile)?;
    take_back_tool_approvals(overrides, &answers, ignore_user_config)?;
    if !client.cli_overrides.approval_hooks {
        turn_off_approval_hooks(overrides, &answers)?;
    }
    overrides.sandbox_mode = None;
    Ok(())
}

fn check_options(overrides: &ResolvedCliOverrides) -> Result<(), CodexError> {
    if overrides.approval_policy != Some(ApprovalPolicy::Never) || overrides.approve_for_me {
        return refuse("the approval policy must be never, without approve_for_me");
    }
    if overrides.safety_override != SafetyOverride::Inherit {
        return refuse("full_auto and the bypass option cannot be combined with it");
    }
    // The question below cannot be asked with these.
    if overrides.profile.is_some() || overrides.remote.is_some() || overrides.worktree {
        return refuse("it cannot be checked with a config profile, remote or worktree");
    }
    let conflicts = |config: &ConfigOverride| {
        let name = config.key.split('.').next().unwrap_or_default();
        let name = name.trim_matches(|c: char| c.is_whitespace() || c == '"' || c == '\'');
        CONFLICTS.contains(&name)
    };
    if overrides.config_overrides.iter().any(conflicts) {
        return refuse("a config override sets the sandbox or its permissions");
    }
    Ok(())
}

fn set(overrides: &mut ResolvedCliOverrides, profile: &Value) -> Result<(), CodexError> {
    let settings = [
        ("default_permissions".to_string(), json!(PROFILE)),
        (format!("permissions.{PROFILE}"), profile.clone()),
    ];
    for (name, value) in settings {
        let Some(value) = crate::config_value(&value) else {
            return refuse("the permission profile cannot be written as a setting");
        };
        let setting = ConfigOverride::new(name, value);
        overrides.config_overrides.push(setting);
    }
    Ok(())
}

/// A trusted `PermissionRequest` hook answers in the caller's place. With the approval policy `never` Codex still
/// asks it about MCP tools, and then runs a tool that it would refuse.
fn turn_off_approval_hooks(
    overrides: &mut ResolvedCliOverrides,
    answers: &Answers,
) -> Result<(), CodexError> {
    let Some(folders) = answers.hooks["data"].as_array() else {
        return refuse(NO_ANSWER);
    };
    let hooks = folders
        .iter()
        .filter_map(|folder| folder["hooks"].as_array());
    let hooks = hooks
        .flatten()
        .filter(|hook| hook["eventName"] == "permissionRequest" && hook["enabled"] != false);
    // Codex takes the last `hooks.state` for all of the run's own, so it has to hold the others too.
    let state = without_null(&answers.settings["config"]["hooks"]["state"]);
    let mut state = state.as_object().cloned().unwrap_or_default();
    let mut found = false;
    for hook in hooks {
        let (Some(key), Some(false)) = (hook["key"].as_str(), hook["isManaged"].as_bool()) else {
            return refuse("an administrator has set a hook that answers permission questions");
        };
        state.entry(key).or_insert_with(|| json!({}))["enabled"] = json!(false);
        found = true;
    }
    if !found {
        return Ok(());
    }
    let Some(state) = crate::config_value(&Value::Object(state)) else {
        return refuse("a hook that answers permission questions cannot be turned off");
    };
    let setting = ConfigOverride::new("hooks.state", state);
    overrides.config_overrides.push(setting);
    Ok(())
}

/// The run's own settings keep theirs: whoever started the run has set them. A plugin that approves tools in its
/// own files is turned off for the run, with its skills.
fn take_back_tool_approvals(
    overrides: &mut ResolvedCliOverrides,
    answers: &Answers,
    ignore_user_config: bool,
) -> Result<(), CodexError> {
    let (Some(layers), Some(codex_home)) =
        (answers.settings["layers"].as_array(), &answers.codex_home)
    else {
        return refuse(NO_ANSWER);
    };
    let plugins = plugins_that_approve(codex_home, |settings| asked_again(settings).is_some());
    let kind = |layer: &Value| {
        layer["name"]["type"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    let own = layers
        .iter()
        .position(|layer| kind(layer) == "sessionFlags");
    let mut taken_back = json!({});
    // The strongest layer comes first, and the weakest has to be merged first.
    for (at, layer) in layers.iter().enumerate().rev() {
        let owners = TOOL_OWNERS.iter().filter_map(|owner| {
            let asked = asked_again(&layer["config"][*owner])?;
            Some((owner.to_string(), asked))
        });
        let asked = Value::Object(owners.collect());
        if Some(at) == own || asked == json!({}) {
            continue;
        }
        if own.map_or(true, |own| at < own) {
            return refuse("an administrator lets tools of MCP servers run without approval");
        }
        let counts = match kind(layer).as_str() {
            "user" => !ignore_user_config,
            "project" => match layer["disabledReason"].as_str() {
                _ if ignore_user_config => return refuse(UNDECIDED_TOOLS),
                None if layer["disabledReason"].is_null() => true,
                Some(reason) if is_untrusted(reason) => false,
                _ => return refuse(UNDECIDED_TOOLS),
            },
            _ => true,
        };
        if counts {
            merge(&mut taken_back, &asked);
        }
    }
    if !plugins.is_empty() {
        merge(&mut taken_back, &json!({"plugins": {}}));
    }
    for (owner, mut value) in taken_back.as_object().cloned().unwrap_or_default() {
        // Codex takes the last override of a name for all of the run's own, so it has to hold the others too.
        let own = own.map(|own| without_null(&layers[own]["config"][&owner]));
        if let Some(own) = own.filter(|own| !own.is_null()) {
            merge(&mut value, &own);
        }
        if owner == "plugins" {
            for id in &plugins {
                merge(&mut value, &json!({id: {"enabled": false}}));
            }
        }
        let Some(value) = crate::config_value(&value) else {
            return refuse("a saved approval of an MCP tool cannot be taken back");
        };
        overrides
            .config_overrides
            .push(ConfigOverride::new(owner, value));
    }
    Ok(())
}

/// The same settings with every approval as if nobody had given it, and nothing else.
fn asked_again(settings: &Value) -> Option<Value> {
    let entries = settings.as_object()?.iter().filter_map(|(name, value)| {
        let value = match TOOL_APPROVALS.contains(&name.as_str()) {
            true => (!matches!(value.as_str(), Some("auto" | "prompt")) && !value.is_null())
                .then(|| json!("auto")),
            false => asked_again(value),
        };
        Some((name.clone(), value?))
    });
    let entries: Map<_, _> = entries.collect();
    (!entries.is_empty()).then_some(Value::Object(entries))
}

/// Codex says it only in words.
fn is_untrusted(reason: &str) -> bool {
    reason.contains("marked as untrusted")
}

/// What of the answer the run will use. `codex app-server` always reads the user's settings, and it decides
/// about trust in a project in its own way:
/// - A run without the user's settings does not know which projects the user trusts.
/// - A run that may write trusts a project nobody has decided about, and then reads its settings.
fn settings_of_the_run(
    answer: &Value,
    level: &str,
    ignore_user_config: bool,
) -> Result<Value, CodexError> {
    let Some(layers) = answer["layers"].as_array() else {
        return refuse(NO_ANSWER);
    };
    let is = |layer: &Value, kind: &str| layer["name"]["type"] == kind;
    for project in layers.iter().filter(|layer| is(layer, "project")) {
        let settings = &project["config"];
        let own_profile = !settings["permissions"][PROFILE].is_null();
        let own_access = !settings["sandbox_workspace_write"].is_null();
        // With other words the run is refused.
        let decided = match project["disabledReason"].as_str() {
            None => project["disabledReason"].is_null(),
            Some(reason) => is_untrusted(reason),
        };
        if (own_profile || own_access && level == "workspace-write")
            && (ignore_user_config || !decided)
        {
            return refuse("a project sets the sandbox, and Codex does not say if it would count");
        }
    }
    if !ignore_user_config {
        return Ok(answer["config"].clone());
    }
    let mut settings = json!({});
    // The strongest layer comes first.
    for layer in layers.iter().rev() {
        if !is(layer, "user") && !is(layer, "project") {
            merge(&mut settings, &layer["config"]);
        }
    }
    Ok(settings)
}

/// As Codex does it: tables are joined, and any other value replaces the weaker one.
fn merge(weaker: &mut Value, stronger: &Value) {
    match (weaker, stronger) {
        (Value::Object(weaker), Value::Object(stronger)) => {
            for (name, value) in stronger {
                merge(weaker.entry(name).or_insert(Value::Null), value);
            }
        }
        (weaker, stronger) => *weaker = stronger.clone(),
    }
}

/// Codex replaces a profile that the administrator does not allow with one that rules can open.
fn check_limits(answer: &Value, level: &str) -> Result<(), CodexError> {
    let limits = &answer["requirements"];
    let modes = &limits["allowedSandboxModes"];
    let mode_allowed = match modes.as_array() {
        Some(modes) => modes.iter().any(|mode| mode == level),
        None => modes.is_null(),
    };
    if !mode_allowed {
        return refuse("an administrator does not allow this sandbox mode");
    }
    let profiles = &limits["allowedPermissionProfiles"];
    if !profiles.is_null() && profiles[PROFILE] != true {
        return refuse(
            "an administrator limits permission profiles and does not allow unified_agent_api",
        );
    }
    Ok(())
}

/// `sandbox_workspace_write` counts for `--sandbox workspace-write` and not for a profile. Whoever set it
/// still gets what it says.
fn keep_user_settings(profile: &mut Value, settings: &Value) -> Result<(), CodexError> {
    let Value::Object(settings) = without_null(settings) else {
        return Ok(());
    };
    for (name, value) in &settings {
        match (name.as_str(), value) {
            (_, Value::Bool(false)) => {}
            ("network_access", Value::Bool(true)) => profile["network"] = json!({"enabled": true}),
            ("exclude_slash_tmp", Value::Bool(true)) => {
                profile["filesystem"][":slash_tmp"] = json!("read");
            }
            ("exclude_tmpdir_env_var", Value::Bool(true)) => {
                profile["filesystem"][":tmpdir"] = json!("read");
            }
            ("writable_roots", Value::Array(roots)) if roots.iter().all(Value::is_string) => {
                for root in roots.iter().filter_map(Value::as_str) {
                    profile["filesystem"][root] = json!("write");
                }
            }
            _ => return refuse("sandbox_workspace_write has a setting that is not known here"),
        }
    }
    Ok(())
}

fn without_null(value: &Value) -> Value {
    match value {
        Value::Object(entries) => {
            let entries = entries.iter().filter(|(_, value)| !value.is_null());
            let entries = entries.map(|(name, value)| (name.clone(), without_null(value)));
            Value::Object(entries.collect::<Map<_, _>>())
        }
        other => other.clone(),
    }
}

#[derive(Default)]
struct Answers {
    codex_home: Option<PathBuf>,
    settings: Value,
    limits: Value,
    hooks: Value,
}

/// One short `codex app-server` with the run's settings, folder and environment. It opens no session.
async fn ask(
    client: &CodexClient,
    overrides: &ResolvedCliOverrides,
    env: &[(String, String)],
    dir: &Path,
    custody: &ExecProcessCustody,
) -> Result<Answers, CodexError> {
    let binary = client.command_env.binary_path();
    let mut command = Command::new(binary);
    for setting in &overrides.config_overrides {
        let setting = format!("{}={}", setting.key, setting.value);
        command.arg("--config").arg(setting);
    }
    for (option, features) in [
        ("--enable", &overrides.feature_toggles.enable),
        ("--disable", &overrides.feature_toggles.disable),
    ] {
        for feature in features {
            command.arg(option).arg(feature);
        }
    }
    command
        .arg("app-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .current_dir(dir);
    client.command_env.apply(&mut command)?;
    command.envs(env.iter().map(|(name, value)| (name, value)));

    let (mut child, owner) = custody.spawn_admitted(&mut command, binary).await?;
    let stdin = child.stdin.take();
    let limit = match client.timeout {
        Duration::ZERO => QUESTION_LIMIT,
        timeout => timeout.min(QUESTION_LIMIT),
    };
    let dir = dir.to_path_buf();
    let (ready, _) = oneshot::channel();
    let task = tokio::spawn(drive_child(
        child,
        owner,
        None,
        true,
        Some(limit),
        true,
        false,
        ready,
        move |stdout| async move { Ok(exchange(stdin, stdout, &dir).await.unwrap_or_default()) },
    ));
    let mut dropped = custody.cancel_on_drop();
    let outcome = task.await.map_err(CodexError::Join)?;
    dropped.disarm();
    if outcome.timed_out {
        return refuse(NO_ANSWER_IN_TIME);
    }
    outcome
        .status
        .map_err(|source| CodexError::Wait { source })?;
    custody.ensure_open()?;
    match outcome.stdout {
        Ok(Some(answers)) if answers.settings.is_object() && answers.limits.is_object() => {
            Ok(answers)
        }
        _ => refuse(NO_ANSWER),
    }
}

/// The server ends when its input does, so the input stays open until all answers are there.
async fn exchange(
    stdin: Option<ChildStdin>,
    stdout: UntilExit<ChildStdout>,
    dir: &Path,
) -> std::io::Result<Answers> {
    let mut stdin = stdin.ok_or_else(|| std::io::Error::other("missing child stdin"))?;
    let client = json!({"name": "unified-agent-api-codex", "version": env!("CARGO_PKG_VERSION")});
    let messages = [
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"clientInfo": client, "capabilities": {"experimentalApi": true}}}),
        json!({"jsonrpc": "2.0", "method": "initialized"}),
        json!({"jsonrpc": "2.0", "id": 1, "method": "config/read",
            "params": {"cwd": dir, "includeLayers": true}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "configRequirements/read"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "hooks/list", "params": {"cwds": [dir]}}),
    ];
    for message in messages {
        stdin.write_all(format!("{message}\n").as_bytes()).await?;
    }
    stdin.flush().await?;

    let mut answers = Answers::default();
    let mut lines = BufReader::new(stdout).lines();
    while [&answers.settings, &answers.limits, &answers.hooks]
        .iter()
        .any(|answer| answer.is_null())
    {
        let Some(line) = lines.next_line().await? else {
            break;
        };
        let mut message: Value = serde_json::from_str(&line).unwrap_or_default();
        // An error has no `result`. `false` ends the wait for it.
        let result = message.get_mut("result").map(Value::take);
        match message["id"].as_u64() {
            Some(0) => {
                let home = result.as_ref().and_then(|it| it["codexHome"].as_str());
                answers.codex_home = home.map(PathBuf::from);
            }
            Some(1) => answers.settings = result.unwrap_or(Value::Bool(false)),
            Some(2) => answers.limits = result.unwrap_or(Value::Bool(false)),
            Some(3) => answers.hooks = result.unwrap_or(Value::Bool(false)),
            _ => {}
        }
    }
    drop(stdin);
    lines.into_inner().read_to_end(&mut Vec::new()).await?;
    Ok(answers)
}
