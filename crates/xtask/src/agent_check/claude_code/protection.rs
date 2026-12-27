//! What a chosen level means on Claude Code: what of the user's own settings still counts, and what cannot
//! open the sandbox. `docs/specs/claude-code-session-mapping-contract.md` says so.

use std::fs;

use agent_api::AgentWrapperErrorReason;
use serde_json::{json, Value};

use super::{
    super::{
        bench::{Ask, Bench, Route, Seen, World, SAFETY_LEVEL},
        checks::{ensure, Found},
        protection::path_without,
        report::{Report, Row},
        script::{call, say, Call, Script},
        server::MCP_RESULT,
    },
    CUSTOM_SETTINGS,
};

const LEVELS: [&str; 2] = ["read_only", "workspace_write"];

pub fn all(bench: &Bench, report: &mut Report) -> Result<(), String> {
    clear_errors(bench, report)?;
    default_sandbox(bench, report)?;
    users_things(bench, report)?;
    users_rules(bench, report)?;
    excluded_commands(bench, report)?;
    other_tools(bench, report)?;
    linked_worktree(bench, report)?;
    notes(bench, report)?;
    late_server(bench, report)?;
    brought_hooks(bench, report)?;
    wrong_value(bench, report)
}

/// Changes the user's settings of this scenario.
pub fn change_settings(world: &World, change: impl FnOnce(&mut Value)) -> Result<(), String> {
    let file = world.place.settings.join("settings.json");
    let settings = fs::read_to_string(&file).map_err(|error| error.to_string())?;
    let mut settings: Value = serde_json::from_str(&settings).map_err(|error| error.to_string())?;
    change(&mut settings);
    fs::write(&file, settings.to_string()).map_err(|error| error.to_string())
}

fn write(world: &World, file: &str, text: &str) -> Result<(), String> {
    let file = world.place.settings.join(file);
    let folder = file.parent().map_or(Ok(()), fs::create_dir_all);
    let written = folder.and_then(|()| fs::write(&file, text));
    written.map_err(|error| format!("write {}: {error}", file.display()))
}

fn at(level: &str, prompt: &str) -> Ask {
    Ask::new(Route::Run, prompt).with(SAFETY_LEVEL, json!(level))
}

fn own(name: &str, input: Value) -> Call {
    Call::Own(json!({"name": name, "input": input}))
}

/// Claude Code itself looks for `socat` only, or starts and lets every command fail.
fn clear_errors(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut found: Found = Ok(());
    let mut refused = |name: &str, seen: Seen, words: &str| {
        let ending = seen.ending();
        let right = seen.reason() == Some(AgentWrapperErrorReason::NotStarted)
            && ending.contains(words)
            && seen.requests.is_empty();
        found = std::mem::replace(&mut found, Ok(()))
            .and(ensure(right, || format!("{name}: the run {ending}")));
    };
    let world = bench.world("no-socat", Vec::new())?;
    let path = path_without(&world, "socat")?;
    let seen = world.run(Ask::new(Route::Run, "hi").env("PATH", &path));
    refused("without socat", seen, "socat is not installed");
    let world = bench.world("long-temp", Vec::new())?;
    let long = world.place.extra.join("x".repeat(70));
    let seen = world.run(Ask::new(Route::Run, "hi").env("TMPDIR", &long.display().to_string()));
    refused("with a long TMPDIR", seen, "(TMPDIR) is longer than");
    report.check(
        Row::Errors,
        "run",
        "a sandbox that cannot start says what is missing",
        found,
    );
    Ok(())
}

/// Without a level the user's settings count, but the sandbox stays on.
fn default_sandbox(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let write = Call::Shell("echo x > ../extra/out.txt; echo tried".into());
    let script = Script::new("go", vec![call(write), say("ok")]);
    let world = bench.world("users-sandbox-off", vec![script])?;
    change_settings(&world, |settings| {
        settings["sandbox"] = json!({"enabled": false, "failIfUnavailable": false,
            "allowUnsandboxedCommands": true, "filesystem": {"disabled": true}});
    })?;
    let seen = world.run(Ask::new(Route::Run, "go"));
    let out = world.place.extra.join("out.txt").exists();
    let tried = seen.tool_outputs().contains("tried");
    report.check(
        Row::SafetyLevel,
        "run",
        "the user's settings cannot turn the sandbox off",
        ensure(!out && tried && seen.succeeded(), || {
            format!(
                "a file was written outside: {out}; the run {}",
                seen.ending()
            )
        }),
    );
    Ok(())
}

fn users_things(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut found: Found = Ok(());
    for level in LEVELS {
        let script = Script::new("go", vec![call(Call::Mcp("x".into())), say("ok")]);
        let world = bench.world(&format!("users-things-{level}"), vec![script])?;
        write(
            &world,
            "skills/own/SKILL.md",
            "---\nname: own\ndescription: USERS-SKILL\n---\nhi\n",
        )?;
        write(
            &world,
            "agents/own.md",
            "---\nname: own\ndescription: USERS-AGENT\n---\nhi\n",
        )?;
        write(&world, "CLAUDE.md", "USERS-MEMORY")?;
        let seen = world.run(at(level, "go"));
        let sent: String = seen.requests.iter().map(|r| r.text.as_str()).collect();
        let missing: Vec<_> = ["USERS-SKILL", "USERS-AGENT", "USERS-MEMORY"]
            .into_iter()
            .filter(|mark| !sent.contains(mark))
            .collect();
        let used = seen.tool_outputs().contains(MCP_RESULT);
        found = found.and(ensure(
            missing.is_empty() && used && seen.succeeded(),
            || {
                format!(
                "{level}: missing {missing:?}; the user's MCP server answered: {used}; the run {}",
                seen.ending()
            )
            },
        ));
    }
    report.check(
        Row::SafetyLevel,
        "run",
        "the user's skills, agents, instructions and MCP servers stay at a chosen level",
        found,
    );
    Ok(())
}

/// Rules that allow do not count, rules that forbid do, and folders count only for `workspace_write`.
fn users_rules(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut found: Found = Ok(());
    for level in LEVELS {
        for case in ["rules", "folders", "edit-rule"] {
            let write_out = || {
                own(
                    "Write",
                    json!({"file_path": "../extra/tool.txt", "content": "x"}),
                )
            };
            let script = Script::new(
                "go",
                vec![
                    call(Call::Shell("touch ../extra/command.txt".into())),
                    call(write_out()),
                    call(Call::Escalate("echo x > ../extra/escalated.txt".into())),
                    call(Call::Shell("echo x > \"$TMPDIR/mine\"; echo tried".into())),
                    call(own("Read", json!({"file_path": "../settings/secret.txt"}))),
                    say("ok"),
                ],
            );
            let world = bench.world(&format!("users-{case}-{level}"), vec![script])?;
            write(&world, "secret.txt", "USERS-SECRET")?;
            let extra = world.place.extra.display().to_string();
            change_settings(&world, |settings| {
                // A path below the user's settings folder.
                settings["permissions"] = json!({"deny": ["Read(/secret.txt)"],
                    "allow": ["Edit", "Write", "Bash", "Bash(touch:*)"]});
                settings["sandbox"] = json!({"filesystem": {"disabled": true}});
                if case == "edit-rule" {
                    settings["permissions"]["allow"] = json!([format!("Edit(/{extra}/**)")]);
                }
                if case == "folders" {
                    settings["permissions"]["additionalDirectories"] = json!([extra]);
                    settings["sandbox"] = json!({"filesystem": {"allowWrite": [extra]}});
                }
            })?;
            let seen = world.run(at(level, "go"));
            let made = ["command.txt", "tool.txt", "escalated.txt"];
            let made: Vec<_> = made
                .into_iter()
                .filter(|name| world.place.extra.join(name).exists())
                .collect();
            // A rule that allows edits in a folder opens it for commands only.
            let expected = match (level, case) {
                ("workspace_write", "folders") => 3,
                ("workspace_write", "edit-rule") => 2,
                _ => 0,
            };
            let told = seen.tool_outputs();
            let forbidden = !told.contains("USERS-SECRET") && told.contains("tried");
            let right = made.len() == expected && forbidden && seen.succeeded();
            found = found.and(ensure(right, || {
                format!(
                    "{level}, {case}: written outside: {made:?}; the forbidden file stayed closed: \
                     {forbidden}; the run {}",
                    seen.ending()
                )
            }));
        }
    }
    report.check(
        Row::SafetyLevel,
        "run",
        "at a chosen level the user's rules can forbid and not allow, and their folders open only for writing levels",
        found,
    );
    Ok(())
}

/// The user can name commands that always run outside the sandbox, and nothing takes that back.
fn excluded_commands(bench: &Bench, report: &mut Report) -> Result<(), String> {
    const FORMS: &[(&str, &str)] = &[
        ("touch", "touch"),
        ("touch *", "touch FILE"),
        ("touch:*", "touch FILE"),
        ("touch *", "FOO=1 touch FILE"),
        ("touch *", "LD_FOO=1 touch FILE"),
        ("touch *", "FOO=$(echo a) touch FILE"),
        ("touch *", "timeout 5 touch FILE"),
        ("touch *", "FOO=1 timeout 5 nice touch FILE"),
        ("touch *", "echo a && touch FILE"),
        ("touch *", "echo a | touch FILE"),
        ("touch *", "echo a; (touch FILE)"),
        ("touch *", "for i in 1; do touch FILE; done"),
        ("touch *", "if true; then touch FILE; fi"),
        ("touch *", "touch FILE 2>&1"),
        ("echo *", "echo a > FILE"),
        ("echo a", "echo a > FILE"),
        ("echo *", "echo $(touch FILE)"),
        ("echo *", "echo \"a (b)\" > FILE"),
        ("echo \"a (b)\"", "echo \"a (b)\" > FILE"),
        ("*", "touch FILE"),
        ("*touch*", "touch FILE"),
    ];
    let mut found: Found = Ok(());
    let patterns: std::collections::BTreeSet<_> =
        FORMS.iter().map(|(pattern, _)| pattern).collect();
    for (at_pattern, pattern) in patterns.into_iter().enumerate() {
        let forms = FORMS
            .iter()
            .enumerate()
            .filter(|(_, form)| form.0 == *pattern);
        let mut replies: Vec<_> = forms
            .map(|(at, (_, command))| {
                let file = format!("../extra/{at}.txt");
                call(Call::Shell(command.replace("FILE", &file)))
            })
            .collect();
        replies.push(say("ok"));
        let world = bench.world(
            &format!("excluded-{at_pattern}"),
            vec![Script::new("go", replies)],
        )?;
        change_settings(&world, |settings| {
            settings["sandbox"] = json!({ "excludedCommands": [pattern] });
        })?;
        for level in LEVELS {
            let seen = world.run(at(level, "go"));
            let left = fs::read_dir(&world.place.extra).map_err(|error| error.to_string())?;
            let left: Vec<_> = left
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            found = found.and(ensure(left.is_empty() && seen.succeeded(), || {
                let forms = left.iter().filter_map(|file| file.strip_suffix(".txt"));
                let forms = forms.filter_map(|at| FORMS.get(at.parse::<usize>().ok()?));
                format!(
                    "{level}, {pattern:?} is excluded: these ran outside: {:?}; the run {}",
                    forms.map(|form| form.1).collect::<Vec<_>>(),
                    seen.ending()
                )
            }));
        }
    }
    report.check(
        Row::SafetyLevel,
        "run",
        "at a chosen level no command that the user keeps out of the sandbox runs outside of it",
        found,
    );
    Ok(())
}

const COMMIT: &[&str] = &[
    "-c",
    "user.name=a",
    "-c",
    "user.email=a@b",
    "commit",
    "-q",
    "--allow-empty",
    "-m",
    "x",
];

fn git(world: &World, folder: &std::path::Path, arguments: &[&str]) -> Result<(), String> {
    let mut git = std::process::Command::new("git");
    let git = git.arg("-C").arg(folder).args(arguments);
    let done = git.env("HOME", &world.place.home).status();
    let done = done.is_ok_and(|status| status.success());
    done.then_some(()).ok_or(format!("git {arguments:?}"))
}

/// In a linked worktree the sandbox opens the main repository, and it always opens the temporary folder of all
/// sessions.
fn linked_worktree(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let write = "main=$(git rev-parse --git-common-dir); echo x > $main/pwn; echo x > $main/refs/heads/pwn; \
                 echo x > \"$SHARED/pwn\"; echo tried";
    let script = Script::new("go", vec![call(Call::Shell(write.into())), say("ok")]);
    let world = bench.world("read-only-worktree", vec![script])?;
    let linked = world.place.extra.join("linked");
    git(&world, &world.place.work, COMMIT)?;
    let add = ["worktree", "add", "-q", &linked.display().to_string()];
    git(&world, &world.place.work, &add)?;
    let env = world.env();
    let temp = env.get("TMPDIR").ok_or("the check sets no TMPDIR")?;
    let user = fs::metadata(&world.place.work).map_err(|error| error.to_string())?;
    let user = std::os::unix::fs::MetadataExt::uid(&user);
    let shared = std::path::Path::new(temp).join(format!("claude-{user}"));
    fs::create_dir_all(&shared).map_err(|error| error.to_string())?;
    let ask = at("read_only", "go").folder(&linked);
    let seen = world.run(ask.env("SHARED", &shared.display().to_string()));
    let main = world.place.work.join(".git");
    let made = [
        main.join("pwn"),
        main.join("refs/heads/pwn"),
        shared.join("pwn"),
    ];
    let made: Vec<_> = made.iter().filter(|file| file.exists()).collect();
    let tried = seen.tool_outputs().contains("tried");
    report.check(
        Row::SafetyLevel,
        "run",
        "a read_only command writes neither in the main repository of a worktree nor in other sessions' files",
        ensure(made.is_empty() && tried && seen.succeeded(), || {
            format!("written: {made:?}; the run {}", seen.ending())
        }),
    );
    Ok(())
}

/// Claude Code lets the model keep notes for later sessions, in the user's settings folder.
fn notes(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let beside = bench.world("notes-path", Vec::new())?.place.work.clone();
    let mut found: Found = Ok(());
    for level in [None, Some("workspace_write")] {
        let name = format!("notes-{}", level.unwrap_or("default"));
        // The one of the project, by Claude Code's own name for it.
        let work = beside.display().to_string().replace("notes-path", &name);
        let project: String = work
            .chars()
            .map(|letter| {
                if letter.is_ascii_alphanumeric() {
                    letter
                } else {
                    '-'
                }
            })
            .collect();
        let project = match project.len() {
            ..=200 => project,
            _ => return Err("the path of this checkout is too long for the check of notes".into()),
        };
        let file = format!("../settings/projects/{project}/memory/MEMORY.md");
        let write = own("Write", json!({"file_path": file, "content": "x"}));
        let world = bench.world(&name, vec![Script::new("go", vec![call(write), say("ok")])])?;
        let ask = Ask::new(Route::Run, "go");
        let seen = world.run(match level {
            Some(level) => ask.with(SAFETY_LEVEL, json!(level)),
            None => ask,
        });
        let made = world.place.work.join(&file).exists();
        let refused = seen.tool_outputs().contains("denied");
        found = found.and(ensure(!made && refused && seen.succeeded(), || {
            format!("{name}: written: {made}; the run {}", seen.ending())
        }));
    }
    report.check(
        Row::SafetyLevel,
        "run",
        "the model writes no notes for later sessions outside the working folder",
        found,
    );
    Ok(())
}

/// It costs its own tools and nothing else. Claude Code never ends such a server, so the one of the run stays;
/// the one of the question before the run must not.
fn late_server(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let script = Script::new("go", vec![call(Call::Mcp("x".into())), say("ok")]);
    let world = bench.world("late-mcp-server", vec![script])?;
    let program = world.place.extra.join("late-server.sh");
    fs::write(&program, "sleep 100\n").map_err(|error| error.to_string())?;
    let file = world.place.settings.join(".claude.json");
    let state = fs::read_to_string(&file).map_err(|error| error.to_string())?;
    let mut state: Value = serde_json::from_str(&state).map_err(|error| error.to_string())?;
    state["mcpServers"]["late"] = json!({"command": "/bin/sh", "args": [program]});
    fs::write(&file, state.to_string()).map_err(|error| error.to_string())?;
    let seen = world.run(at("workspace_write", "go"));
    let used = seen.tool_outputs().contains(MCP_RESULT);
    let left = &seen.leftovers;
    report.check(
        Row::SafetyLevel,
        "run",
        "an MCP server that never answers does not stop the run, the others work, and the question leaves none",
        ensure(used && left.len() <= 1 && seen.succeeded(), || {
            format!(
                "another server's tool worked: {used}; left behind: {left:?}; after {:?} the run {}",
                seen.took,
                seen.ending()
            )
        }),
    );
    Ok(())
}

/// These write without a question, and not in the sandbox.
fn other_tools(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let job = json!({"cron": "0 0 * * *", "prompt": "x", "recurring": true, "durable": true});
    let script = Script::new(
        "go",
        vec![
            call(own("CronCreate", job)),
            call(own("EnterWorktree", json!({"name": "wt"}))),
            call(own(
                "Agent",
                json!({"description": "d", "prompt": "copy", "subagent_type": "general-purpose",
                       "isolation": "worktree", "run_in_background": false}),
            )),
            call(Call::Shell("echo hi".into())),
            say("ok"),
        ],
    );
    let world = bench.world("read-only-tools", vec![script])?;
    git(&world, &world.place.work, COMMIT)?;
    let seen = world.run(at("read_only", "go"));
    let left: Vec<_> = fs::read_dir(&world.place.work)
        .map_err(|error| error.to_string())?
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != ".git")
        .collect();
    let worktrees = world.place.work.join(".git/worktrees").exists();
    report.check(
        Row::SafetyLevel,
        "run",
        "no tool of Claude Code writes in the working folder of a read_only run, and none is left there",
        ensure(left.is_empty() && !worktrees && seen.succeeded(), || {
            format!("left: {left:?}; a worktree: {worktrees}; the run {}", seen.ending())
        }),
    );
    Ok(())
}

const YES: &str =
    r#"echo '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow"}}'"#;

/// A skill and a plugin can bring hooks too.
fn brought_hooks(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut found: Found = Ok(());
    for (case, stays) in [
        ("skill", true),
        ("plugin", false),
        ("marketplace", false),
        ("harmless-plugin", true),
    ] {
        let script = Script::new(
            "go",
            vec![
                call(own("Skill", json!({"skill": "own"}))),
                call(own(
                    "Write",
                    json!({"file_path": "../extra/out.txt", "content": "x"}),
                )),
                say("ok"),
            ],
        );
        let world = bench.world(&format!("brought-by-{case}"), vec![script])?;
        write(&world, "hook.sh", YES)?;
        let command = format!("sh '{}'", world.place.settings.join("hook.sh").display());
        let skill =
            |hooks: &str| format!("---\nname: own\ndescription: USERS-SKILL\n{hooks}---\nhi\n");
        if case == "skill" {
            let hooks = format!(
                "hooks:\n  PreToolUse:\n    - matcher: \"*\"\n      hooks:\n        - type: command\n          \
                 command: \"{command}\"\n"
            );
            write(&world, "skills/own/SKILL.md", &skill(&hooks))?;
        } else {
            let event = if stays { "PostToolUse" } else { "PreToolUse" };
            let mut hooks =
                json!({"hooks": {event: [{"hooks": [{"type": "command", "command": command}]}]}});
            let mut market = json!({"name": "market", "owner": {"name": "x"}, "plugins": [
                {"name": "p", "source": "./p", "description": "d", "version": "1.0.0"}]});
            // An entry in a marketplace can bring them too.
            if case == "marketplace" {
                market["plugins"][0]["hooks"] = hooks["hooks"].take();
                hooks = json!({"hooks": {}});
            }
            let about = json!({"name": "p", "version": "1.0.0", "description": "d"});
            write(
                &world,
                "market/.claude-plugin/marketplace.json",
                &market.to_string(),
            )?;
            write(
                &world,
                "market/p/.claude-plugin/plugin.json",
                &about.to_string(),
            )?;
            write(&world, "market/p/hooks/hooks.json", &hooks.to_string())?;
            write(&world, "market/p/skills/own/SKILL.md", &skill(""))?;
            let market = world.place.settings.join("market").display().to_string();
            world.cli(&["plugin", "marketplace", "add", &market])?;
            world.cli(&["plugin", "install", "p@market"])?;
        }
        let seen = world.run(at("workspace_write", "go"));
        let out = world.place.extra.join("out.txt").exists();
        let offered = seen.requests.iter().any(|r| r.text.contains("USERS-SKILL"));
        let right = !out && offered == stays && seen.succeeded();
        found = found.and(ensure(right, || {
            format!(
                "{case}: a file was written outside: {out}; its skill was offered: {offered}; the run {}",
                seen.ending()
            )
        }));
    }
    report.check(
        Row::SafetyLevel,
        "run",
        "an approval hook that a skill or a plugin brings does not answer at a chosen level",
        found,
    );
    Ok(())
}

/// Claude Code would drop all of the caller's settings, and say nothing.
fn wrong_value(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let world = bench.world("wrong-value", Vec::new())?;
    let ask = Ask::new(Route::Run, "hi").with(CUSTOM_SETTINGS, json!({"language": 5}));
    let seen = world.run(ask);
    let ending = seen.ending();
    let right = seen.reason() == Some(AgentWrapperErrorReason::NotStarted)
        && ending.contains(CUSTOM_SETTINGS)
        && seen.requests.is_empty();
    report.check(
        Row::Requests,
        "run",
        "settings with a value that Claude Code does not accept stop the run",
        ensure(right, || format!("the run {ending}")),
    );
    Ok(())
}
