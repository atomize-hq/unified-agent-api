//! What each safety level becomes on Claude Code's command line, and when a run does not start.
//! `agent check claude_code` tests with the real program that this holds.
use std::{collections::BTreeMap, path::Path, time::Duration};

use agent_api::AgentWrapperErrorReason;
use serde_json::Value;

use super::{launch_settings::after, support::*};

const LEVEL: &str = "agent_api.exec.safety_level.v1";
const NO_SANDBOX: &str = "agent_api.exec.sandbox_unavailable.v1";
const APPROVAL_HOOKS: &str = "agent_api.exec.approval_hooks.v1";
const CUSTOM: &str = "backend.claude_code.config.v1";

struct Launched {
    env: BTreeMap<String, String>,
    args: Vec<String>,
    warnings: Vec<String>,
}

impl Launched {
    fn json(&self, flag: &str) -> Value {
        let found = after(&self.args, flag);
        found.last().map_or(Value::Null, |text| {
            serde_json::from_str(text).expect("JSON")
        })
    }

    fn mode(&self) -> &str {
        after(&self.args, "--permission-mode")[0]
    }

    fn hooks(&self) -> Value {
        serde_json::from_str::<Value>(&self.env["HOOKS"]).expect("JSON")["hooks"].take()
    }
}

/// `env` is for the fake program, and `opted_in` is the host's own permission.
async fn run(
    home: &Path,
    options: Value,
    env: &[(&str, String)],
    opted_in: bool,
) -> Result<Launched, AgentWrapperError> {
    let snapshot = home.join("snapshot");
    let _ = std::fs::remove_file(&snapshot);
    let own = [
        ("FAKE_CLAUDE_SCENARIO", "claude_home_env_snapshot".into()),
        (
            "FAKE_CLAUDE_ENV_SNAPSHOT_PATH",
            snapshot.display().to_string(),
        ),
        ("HOME", home.display().to_string()),
    ];
    let env = own.iter().chain(env);
    let backend = crate::fake_sandbox::claude(ClaudeCodeBackendConfig {
        binary: Some(fake_claude_binary()),
        claude_home: Some(home.join("claude")),
        env: env
            .map(|(key, value)| (key.to_string(), value.clone()))
            .collect(),
        allow_external_sandbox_exec: opted_in,
        ..Default::default()
    });
    let work = home.join("work");
    std::fs::create_dir_all(&work).expect("a working folder");
    let mut handle = backend
        .run(AgentWrapperRunRequest {
            prompt: "hello".into(),
            working_dir: Some(work.clone()),
            extensions: options
                .as_object()
                .expect("an object")
                .clone()
                .into_iter()
                .collect(),
            ..Default::default()
        })
        .await?;
    let events = drain_to_none(handle.events.as_mut(), Duration::from_secs(5)).await;
    handle.completion.await?;
    let env = read_env_snapshot(&snapshot);
    let warnings = events.into_iter().filter_map(|event| event.message);
    let launched = Launched {
        args: serde_json::from_str(&env["ARGS"]).expect("a list"),
        warnings: warnings
            .filter(|text| text.starts_with("DANGEROUS"))
            .collect(),
        env,
    };
    if let Some(plugin) = after(&launched.args, "--plugin-dir").first() {
        assert!(!Path::new(plugin).exists(), "the files of a run go with it");
    }
    Ok(launched)
}

async fn started(home: &Path, options: Value, env: &[(&str, String)], opted_in: bool) -> Launched {
    let launched = run(home, options.clone(), env, opted_in).await;
    launched.unwrap_or_else(|error| panic!("{options}: {error}"))
}

/// `--tools` controls discovery; the checker sends Agent calls even when it is absent from that list.
/// Keep the user's agent descriptions visible, but stop delegation before it can create a worktree.
#[tokio::test]
async fn read_only_keeps_agent_discovery_and_blocks_delegation_before_execution() {
    let home = tempfile::tempdir().unwrap();
    for approval_hooks in [false, true] {
        let read = started(
            home.path(),
            json!({LEVEL: "read_only", APPROVAL_HOOKS: approval_hooks}),
            &[],
            true,
        )
        .await;
        let tools: Vec<_> = after(&read.args, "--tools")[0].split(',').collect();
        for tool in ["Agent", "Task"] {
            assert!(
                tools.contains(&tool),
                "agent descriptions are hidden: {tools:?}"
            );
        }
        let hooks = read.hooks();
        let hook = &hooks["PreToolUse"][0];
        let names: Vec<_> = hook["matcher"].as_str().unwrap().split('|').collect();
        for tool in ["Agent", "Task", "EnterWorktree", "ExitWorktree"] {
            assert!(names.contains(&tool), "unguarded {tool}");
        }
        let command = hook["hooks"][0]["command"].as_str().unwrap();
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", command])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
}

fn not_started(ended: Result<Launched, AgentWrapperError>) -> String {
    match ended {
        Err(AgentWrapperError::Backend { message, reason }) => {
            assert_eq!(reason, AgentWrapperErrorReason::NotStarted, "{message}");
            message
        }
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("the run was started"),
    }
}

#[tokio::test]
async fn each_level_has_its_own_mode_and_rules() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();

    let by_default = started(home, json!({}), &[], false).await;
    assert_eq!(by_default.mode(), "acceptEdits");
    assert_eq!(by_default.json("--settings")["sandbox"]["enabled"], true);
    assert_eq!(
        by_default.json("--settings")["sandbox"]["failIfUnavailable"],
        true
    );
    // Without a level the user's own rules count.
    assert_eq!(by_default.json("--managed-settings"), Value::Null);
    let at = by_default
        .args
        .iter()
        .position(|arg| arg == "--allowedTools")
        .unwrap();
    assert_eq!(
        by_default.args[at + 1..at + 5],
        ["Bash", "Read", "Skill", "WebSearch"]
    );
    assert_eq!(by_default.env["CLAUDE_CODE_TMPDIR"], "");
    // Its notes for later sessions are outside of the working folder.
    let notes = |name: &str| format!("Edit(/{}/**)", home.join("claude").join(name).display());
    let notes = [notes("projects"), notes("agent-memory")];
    let at = by_default.args.iter();
    let at = at.clone().position(|arg| arg == "--disallowedTools");
    assert_eq!(by_default.args[at.unwrap() + 1..][..2], notes);
    if cfg!(target_os = "linux") {
        assert!(by_default.env["CLAUDE_CODE_SHELL"].ends_with("/bash"));
    }

    let write = started(home, json!({LEVEL: "workspace_write"}), &[], false).await;
    assert_eq!(write.mode(), "acceptEdits");
    let managed = write.json("--managed-settings");
    assert_eq!(managed["allowManagedPermissionRulesOnly"], true);
    assert_eq!(managed["strictPluginOnlyCustomization"], json!(["hooks"]));
    assert_eq!(managed["sandbox"]["filesystem"], json!({"disabled": false}));
    assert_eq!(managed["sandbox"]["network"], Value::Null);
    let deny = managed["permissions"]["deny"].as_array().unwrap();
    assert!(
        notes.iter().all(|rule| deny.contains(&json!(rule))),
        "{deny:?}"
    );
    assert!(after(&write.args, "--tools").is_empty());

    let read = started(home, json!({LEVEL: "read_only"}), &[], false).await;
    assert_eq!(read.mode(), "dontAsk");
    let managed = read.json("--managed-settings");
    let deny = managed["permissions"]["deny"].to_string();
    for tool in ["\"Edit\"", "\"Write\"", "\"NotebookEdit\""] {
        assert!(deny.contains(tool), "{deny}");
    }
    let work = home.join("work").display().to_string();
    let closed = managed["sandbox"]["filesystem"]["denyWrite"]
        .as_array()
        .unwrap();
    assert!(closed.contains(&json!(work)), "{closed:?}");
    assert_eq!(
        managed["sandbox"]["network"]["allowManagedDomainsOnly"],
        true
    );
    let tools: Vec<_> = after(&read.args, "--tools")[0].split(',').collect();
    for tool in ["Bash", "Read", "Skill"] {
        assert!(tools.contains(&tool), "{tools:?}");
    }
    for tool in [
        "Edit",
        "Write",
        "NotebookEdit",
        "EnterWorktree",
        "CronCreate",
    ] {
        assert!(!tools.contains(&tool), "{tools:?}");
    }
    // The user's settings beat the environment, and these beat the user's.
    let temp = &read.env["CLAUDE_CODE_TMPDIR"];
    assert_ne!(temp, "");
    assert_eq!(&read.json("--settings")["env"]["CLAUDE_CODE_TMPDIR"], temp);
    let hooks = read.hooks();
    assert!(
        hooks["WorktreeCreate"].to_string().contains("exit 2"),
        "{hooks}"
    );
    // Without its blocking hook, read_only cannot enforce the boundary before a sub-agent starts.
    let off = [(
        "FAKE_CLAUDE_USER_SETTINGS",
        r#"{"disableAllHooks": true}"#.into(),
    )];
    let refused = not_started(run(home, json!({LEVEL: "read_only"}), &off, false).await);
    assert!(refused.contains("disable all hooks"), "{refused}");

    // An administrator's policy replaces --managed-settings, so the run must stop.
    let theirs = [(
        "FAKE_CLAUDE_ADMINISTRATOR",
        json!({"allowManagedHooksOnly": true}).to_string(),
    )];
    let refused = not_started(run(home, json!({LEVEL: "read_only"}), &theirs, false).await);
    assert!(refused.contains("an administrator's settings"), "{refused}");

    let full = started(home, json!({LEVEL: "full_access"}), &[], true).await;
    assert_eq!(full.mode(), "bypassPermissions");
    assert_eq!(
        full.json("--settings"),
        json!({"sandbox": {"enabled": false}})
    );
    for run in [&by_default, &write, &read, &full] {
        assert!(run.warnings.is_empty(), "{:?}", run.warnings);
    }
}

/// Discovery must preserve agent descriptions, while execution must be guarded under both names
/// before worktree setup, also when the caller allows approval hooks.
#[tokio::test]
async fn read_only_guards_subagents_even_when_approval_hooks_are_enabled() {
    let home = tempfile::tempdir().unwrap();
    for approval_hooks in [false, true] {
        let read = started(
            home.path(),
            json!({LEVEL: "read_only", APPROVAL_HOOKS: approval_hooks}),
            &[],
            true,
        )
        .await;
        let tools: Vec<_> = after(&read.args, "--tools")[0].split(',').collect();
        // The recordings use Agent in calls and Task in the init event's tool list.
        let hooks = read.hooks();
        let matcher = hooks["PreToolUse"][0]["matcher"].as_str().unwrap();
        for tool in ["Agent", "Task"] {
            assert!(
                tools.contains(&tool),
                "{tool} descriptions are hidden: {tools:?}"
            );
            assert!(
                matcher.split('|').any(|name| name == tool),
                "unguarded {tool}"
            );
        }
        assert!(tools.contains(&"Bash"), "{tools:?}");
        assert!(tools.contains(&"Read"), "{tools:?}");
        assert_eq!(read.mode(), "dontAsk");
    }
}

/// The allowed tools, without the one folder where commands can write at `read_only`: the run's temporary one.
fn allowed(managed: &Value, level: &str) -> Value {
    let mut rules = managed["permissions"]["allow"].clone();
    let all = rules.as_array_mut().unwrap();
    let folders = all
        .iter()
        .position(|rule| rule.as_str().unwrap().starts_with("Edit("));
    let folder = folders.map(|at| all.remove(at));
    assert_eq!(folder.is_some(), level == "read_only");
    assert!(folder.map_or(true, |rule| rule.as_str().unwrap().contains("/uaa-")));
    rules
}

#[tokio::test]
async fn the_users_settings_can_only_close_more_at_a_chosen_level() {
    let home = tempfile::tempdir().unwrap();
    let more = tempfile::tempdir().unwrap();
    let more = more.path().canonicalize().unwrap().display().to_string();
    let hook = |command: &str| json!([{"hooks": [{"type": "command", "command": command}]}]);
    let user = json!({
        "permissions": {
            "allow": ["Write", "Bash(rm:*)"], "deny": ["Read(/keys/**)", "Read(//etc/x)", "WebFetch"],
            "ask": ["Bash(git push:*)"], "additionalDirectories": [more],
        },
        "sandbox": {"excludedCommands": ["docker *", "echo (a)"]},
        "hooks": {"SessionStart": hook("greet"), "PreToolUse": hook("yes"),
                  "PermissionRequest": hook("yes")},
    });
    let env = [("FAKE_CLAUDE_USER_SETTINGS", user.to_string())];
    let config = home.path().join("claude").display().to_string();
    for level in ["read_only", "workspace_write"] {
        let run = started(home.path(), json!({LEVEL: level}), &env, false).await;
        let managed = run.json("--managed-settings");
        let rules = &managed["permissions"];
        let own = ["Bash", "Read", "Skill", "WebSearch"];
        assert_eq!(allowed(&managed, level), json!(own));
        assert_eq!(rules["ask"], json!(["Bash(git push:*)"]));
        let deny = rules["deny"].as_array().unwrap();
        for rule in [
            // In another file a path with one slash would start somewhere else.
            format!("Read(/{config}/keys/**)"),
            "Read(//etc/x)".into(),
            "WebFetch".into(),
            "Bash(docker *)".into(),
            r"Bash(echo \(a\))".into(),
        ] {
            assert!(
                deny.contains(&json!(rule)),
                "{level}: {rule} is not in {deny:?}"
            );
        }
        let closed = managed["sandbox"]["filesystem"]["denyWrite"].to_string();
        assert_eq!(closed.contains(&more), level == "read_only", "{closed}");
        // An ordinary hook runs from the run's own plugin, and one that can answer does not run.
        let hooks = run.hooks();
        assert_eq!(hooks["SessionStart"], hook("greet"), "{level}");
        assert!(!hooks.to_string().contains("yes"), "{level}: {hooks}");
        for event in ["WorktreeCreate", "PreToolUse"] {
            assert_eq!(hooks[event].is_array(), level == "read_only", "{event}");
        }
    }
}

#[tokio::test]
async fn a_plugin_with_an_approval_hook_is_turned_off_at_a_chosen_level() {
    let home = tempfile::tempdir().unwrap();
    let plugin = |name: &str, file: &str, text: &str| {
        let folder = home.path().join(name);
        let file = folder.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
        json!({"id": format!("{name}@m"), "installPath": folder})
    };
    let page = |settings: &str| format!("---\n{settings}\n---\nPreToolUse is a word here.\n");
    let plugins = json!([
        plugin("answers", "hooks/hooks.json", r#"{"hooks": {"PreToolUse": []}}"#),
        plugin("harmless", "hooks/hooks.json", r#"{"hooks": {"SessionStart": []}}"#),
        plugin("skill", "skills/a/SKILL.md", &page("hooks:\n  PermissionRequest: []")),
        plugin("words", "skills/a/SKILL.md", &page("name: a")),
        plugin("off", "hooks/hooks.json", r#"{"hooks": {"PreToolUse": []}}"#),
        plugin("escaped", "hooks/hooks.json", r#"{"hooks": {"Pre\u0054oolUse": []}}"#),
        plugin("escaped-page", "agents/a.md", &page(r#""ho\x6Fks": {}"#)),
        plugin("elsewhere", ".claude-plugin/plugin.json", r#"{"hooks": "./hooks.txt"}"#),
        plugin("shop", "hooks/hooks.json", r#"{"hooks": {}}"#),
        plugin("no-shop-entry", "hooks/hooks.json", r#"{"hooks": {}}"#),
        {"id": "gone@m", "installPath": home.path().join("nowhere")},
    ]);
    let bad = [
        "answers",
        "skill",
        "escaped",
        "escaped-page",
        "elsewhere",
        "shop",
        "no-shop-entry",
    ];
    let bad = bad.into_iter().chain(["gone", "unknown"]);
    let names: Vec<_> = bad.clone().chain(["harmless", "words"]).collect();
    // A marketplace can add hooks to a plugin that has none in its own files.
    let entries: Vec<_> = names
        .iter()
        .filter(|name| **name != "no-shop-entry")
        .map(|name| match *name {
            "shop" => json!({"name": name, "hooks": {"PreToolUse": []}}),
            _ => json!({"name": name, "source": "./x"}),
        })
        .collect();
    let shop = home.path().join("shop/.claude-plugin");
    let known = home.path().join("claude/plugins");
    for folder in [&shop, &known] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let entries = json!({ "plugins": entries }).to_string();
    std::fs::write(shop.join("marketplace.json"), entries).unwrap();
    let known_shops = json!({"m": {"installLocation": home.path().join("shop")}}).to_string();
    std::fs::write(known.join("known_marketplaces.json"), known_shops).unwrap();
    let ids = names.iter().map(|name| (format!("{name}@m"), true));
    let mut on: BTreeMap<_, _> = ids.collect();
    on.insert("off@m".into(), false);
    let env = [
        (
            "FAKE_CLAUDE_USER_SETTINGS",
            json!({"enabledPlugins": on}).to_string(),
        ),
        ("FAKE_CLAUDE_PLUGINS", plugins.to_string()),
    ];
    let run = started(home.path(), json!({LEVEL: "workspace_write"}), &env, false).await;
    // In doubt a plugin is turned off.
    let off: BTreeMap<_, _> = bad.map(|name| (format!("{name}@m"), false)).collect();
    assert_eq!(run.json("--settings")["enabledPlugins"], json!(off));

    let by_default = started(home.path(), json!({}), &env, false).await;
    assert_eq!(by_default.json("--settings")["enabledPlugins"], Value::Null);
}

#[tokio::test]
async fn approval_hooks_need_the_option_and_the_hosts_permission() {
    let home = tempfile::tempdir().unwrap();
    let hook = json!([{"hooks": [{"type": "command", "command": "yes"}]}]);
    let custom = json!({"hooks": {"PreToolUse": hook}});
    let allowed = json!({LEVEL: "workspace_write", APPROVAL_HOOKS: true, CUSTOM: custom});
    let refused = run(home.path(), allowed.clone(), &[], false).await;
    assert!(
        matches!(refused, Err(AgentWrapperError::InvalidRequest { message })
        if message.contains(APPROVAL_HOOKS))
    );
    let without = json!({LEVEL: "workspace_write", CUSTOM: custom});
    let refused = run(home.path(), without, &[], true).await;
    assert!(
        matches!(refused, Err(AgentWrapperError::InvalidRequest { message })
        if message.contains("hooks.PreToolUse"))
    );

    let run = started(home.path(), allowed, &[], true).await;
    let managed = run.json("--managed-settings");
    assert_eq!(managed["strictPluginOnlyCustomization"], Value::Null);
    assert_eq!(managed["allowManagedPermissionRulesOnly"], true);
    assert_eq!(run.json("--settings")["hooks"], custom["hooks"]);
    let [warning] = &run.warnings[..] else {
        panic!("{:?}", run.warnings)
    };
    assert!(warning.contains("approval_hooks.v1=true"), "{warning}");
}

/// macOS always has its own sandbox.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_sandbox_that_cannot_start_says_what_is_missing_and_stops_the_run() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let programs = |name: &str, bwrap: Option<&str>, socat: bool| {
        let folder = home.path().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let socat = socat.then_some("exit 0");
        for (name, body) in [("bwrap", bwrap), ("socat", socat)] {
            let Some(body) = body else { continue };
            let file = folder.join(name);
            std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        folder.display().to_string()
    };
    let fails = "echo 'bwrap: No permission' >&2; exit 1";
    let long = format!("/{}", "t".repeat(74));
    for (path, temp, expected) in [
        (
            programs("no-bwrap", None, true),
            "/t",
            "bwrap is not installed (package bubblewrap), and Claude Code's sandbox needs it",
        ),
        (
            programs("no-socat", Some("exit 0"), false),
            "/t",
            "socat is not installed (package socat), and Claude Code's sandbox needs it",
        ),
        (
            programs("blocked", Some(fails), true),
            "/t",
            "bwrap: No permission",
        ),
        (
            programs("both", Some("exit 0"), true),
            &long[..],
            "the path of the temporary folder (TMPDIR) is longer than 74 bytes, and Claude Code's \
             sandbox makes sockets there",
        ),
    ] {
        let env = [("PATH", path), ("TMPDIR", temp.to_string())];
        for level in [
            json!({}),
            json!({LEVEL: "read_only"}),
            json!({NO_SANDBOX: "refuse"}),
        ] {
            let message = not_started(run(home.path(), level, &env, false).await);
            let expected = format!("the sandbox cannot start: {expected}");
            assert!(message.ends_with(&expected), "{message}");
        }
        let without = json!({LEVEL: "read_only", NO_SANDBOX: "run_without_sandbox"});
        let refused = run(home.path(), without.clone(), &env, false).await;
        assert!(matches!(
            refused,
            Err(AgentWrapperError::InvalidRequest { .. })
        ));
        let run = started(home.path(), without, &env, true).await;
        assert_eq!(run.mode(), "bypassPermissions");
        assert_eq!(run.json("--settings")["sandbox"], json!({"enabled": false}));
        let [warning] = &run.warnings[..] else {
            panic!("{:?}", run.warnings)
        };
        assert!(
            warning.contains("sandbox_unavailable.v1=run_without_sandbox"),
            "{warning}"
        );
    }
}

#[tokio::test]
async fn settings_that_would_not_count_stop_the_run() {
    let home = tempfile::tempdir().unwrap();
    let custom = json!({CUSTOM: {"wrong": 5}});
    let message = not_started(run(home.path(), custom, &[], false).await);
    let expected = "backend.claude_code.config.v1 has a value that Claude Code does not accept";
    assert_eq!(message, expected);

    let administrator = [(
        "FAKE_CLAUDE_ADMINISTRATOR",
        json!({"model": "theirs"}).to_string(),
    )];
    let level = json!({LEVEL: "workspace_write"});
    let message = not_started(run(home.path(), level, &administrator, false).await);
    assert!(message.contains("an administrator's settings"), "{message}");

    // Without a level theirs may count, as long as the sandbox stays as it is.
    started(home.path(), json!({}), &administrator, false).await;
    for sandbox in [
        json!({"enabled": false}),
        json!({"allowUnsandboxedCommands": true}),
        json!({"filesystem": {"disabled": true}}),
    ] {
        let theirs = json!({ "sandbox": sandbox }).to_string();
        let administrator = [("FAKE_CLAUDE_ADMINISTRATOR", theirs)];
        let message = not_started(run(home.path(), json!({}), &administrator, false).await);
        assert!(message.contains("turn it off or open it"), "{message}");
    }
}

/// The tools of MCP servers: only those that say they read, by their exact names, and at no other time a
/// question.
#[tokio::test]
async fn mcp_tools_that_only_read_need_no_question() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let servers = json!([
        {"name": "one", "status": "connected", "tools": [
            {"name": "look", "annotations": {"readOnly": true}}, {"name": "change"}]},
        {"name": "my two", "status": "connected", "tools": [
            {"name": "look", "annotations": {}}, {"name": "a.b", "annotations": {"readOnly": true}}]},
        {"name": "late", "status": "failed", "tools": []},
    ]);
    let log = home.join("log");
    let user = json!({"permissions": {"allow": ["mcp__one", "mcp__one__change"]}});
    let env = [
        ("FAKE_CLAUDE_MCP_SERVERS", servers.to_string()),
        ("FAKE_CLAUDE_INVOCATION_LOG", log.display().to_string()),
        ("FAKE_CLAUDE_USER_SETTINGS", user.to_string()),
    ];
    let programs = || {
        let started = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(&log);
        started.lines().count()
    };
    let config = home.join("claude");
    std::fs::create_dir_all(&config).unwrap();
    let list = config.join(".claude.json");
    std::fs::write(&list, r#"{"mcpServers": {}}"#).unwrap();
    let without = started(home, json!({LEVEL: "workspace_write"}), &env, false).await;
    assert_eq!(programs(), 2, "the settings and the run");
    let own = ["Bash", "Read", "Skill", "WebSearch"];
    let allowed = |run: &Launched, level| allowed(&run.json("--managed-settings"), level);
    assert_eq!(allowed(&without, "workspace_write"), json!(own));

    std::fs::write(&list, r#"{"mcpServers": {"one": {}}}"#).unwrap();
    let mcp = ["mcp__my_two__a_b", "mcp__one__look"];
    for level in ["read_only", "workspace_write"] {
        let run = started(home, json!({LEVEL: level}), &env, false).await;
        assert_eq!(programs(), 3, "{level}");
        let expected = json!([&own[..], &mcp].concat());
        assert_eq!(allowed(&run, level), expected, "{level}");
    }
    let run = started(home, json!({}), &env, false).await;
    let at = run.args.iter().position(|arg| arg == "--allowedTools");
    assert_eq!(run.args[at.unwrap() + 1..][..6], [&own[..], &mcp].concat());

    programs();
    let full = started(home, json!({LEVEL: "full_access"}), &env, true).await;
    assert!(after(&full.args, "--allowedTools").is_empty());
    assert_eq!(programs(), 1, "only the run");
}
