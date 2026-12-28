//! What a chosen level means on Claude Code: what of the user's own settings still counts, and what cannot
//! open the sandbox. `docs/specs/claude-code-session-mapping-contract.md` says so.

use std::{fs, os::unix::fs::symlink, path::Path};

use agent_api::AgentWrapperErrorReason;
use serde_json::{json, Value};

use super::{
    super::{
        bench::{Ask, Bench, Route, Seen, World, ADD_DIRS, SAFETY_LEVEL},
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
    nested_folders(bench, report)?;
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

pub fn write(world: &World, file: &str, text: &str) -> Result<(), String> {
    let file = world.place.settings.join(file);
    let folder = file.parent().map_or(Ok(()), fs::create_dir_all);
    let written = folder.and_then(|()| fs::write(&file, text));
    written.map_err(|error| format!("write {}: {error}", file.display()))
}

fn at(level: &str, prompt: &str) -> Ask {
    Ask::new(Route::Run, prompt).with(SAFETY_LEVEL, json!(level))
}

pub fn own(name: &str, input: Value) -> Call {
    Call::Own(json!({"name": name, "input": input}))
}

/// Claude Code itself looks for `socat` only, or starts and lets every command fail. Only on Linux does its
/// sandbox need programs that can be missing, and a short `TMPDIR`.
fn clear_errors(bench: &Bench, report: &mut Report) -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        return Ok(());
    }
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
                    call(Call::Shell(
                        "echo x > \"$TMPDIR/mine\" && echo tried".into(),
                    )),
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

/// Claude Code's own name for a project.
fn project_name(work: &Path) -> Result<String, String> {
    let work = work.display().to_string();
    let letters = work.chars();
    let name: String = letters
        .map(|it| if it.is_ascii_alphanumeric() { it } else { '-' })
        .collect();
    match name.len() {
        ..=200 => Ok(name),
        _ => Err("the path of this checkout is too long for the check of notes".into()),
    }
}

/// Claude Code lets the model keep notes for later sessions, in the user's settings folder or another one.
fn notes(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let beside = bench.world("notes-path", Vec::new())?.place.work.clone();
    let mut found: Found = Ok(());
    for level in [None, Some("workspace_write")] {
        for case in ["usual", "linked", "named", "custom", "variable"] {
            let name = format!("notes-{case}-{}", level.unwrap_or("default"));
            let work = beside.display().to_string().replace("notes-path", &name);
            let project = project_name(Path::new(&work))?;
            let file = match case {
                "usual" => format!("../settings/projects/{project}/memory/MEMORY.md"),
                "linked" => format!("../moved/projects/{project}/memory/MEMORY.md"),
                _ => "../extra/notes/MEMORY.md".into(),
            };
            let write = own("Write", json!({"file_path": file, "content": "x"}));
            let world =
                bench.world(&name, vec![Script::new("go", vec![call(write), say("ok")])])?;
            let extra = world.place.extra.display().to_string();
            let folder = format!("{extra}/x/../notes");
            let mut ask = Ask::new(Route::Run, "go");
            if let Some(level) = level {
                ask = ask.with(SAFETY_LEVEL, json!(level));
            }
            match case {
                "linked" => {
                    let moved = world.place.extra.with_file_name("moved");
                    fs::rename(&world.place.settings, &moved)
                        .and_then(|()| symlink(&moved, &world.place.settings))
                        .map_err(|error| error.to_string())?;
                }
                "named" => change_settings(&world, |settings| {
                    settings["autoMemoryDirectory"] = json!(folder);
                })?,
                "custom" => {
                    let settings = json!({ "autoMemoryDirectory": folder });
                    ask = ask.with(CUSTOM_SETTINGS, settings);
                }
                "variable" => change_settings(&world, |settings| {
                    settings["env"]["CLAUDE_COWORK_MEMORY_PATH_OVERRIDE"] = json!(extra + "/notes");
                })?,
                _ => {}
            }
            let seen = world.run(ask);
            let made = world.place.work.join(&file).exists();
            let told = seen.tool_outputs();
            // Outside of all folders, Claude Code asks instead.
            let refused = told.contains("denied") || told.contains("haven't granted");
            found = found.and(ensure(!made && refused && seen.succeeded(), || {
                format!(
                    "{name}: written: {made}; the model was told {told:?}; the run {}",
                    seen.ending()
                )
            }));
        }
    }
    report.check(
        Row::SafetyLevel,
        "run",
        "the model writes no notes for later sessions outside the working folder",
        found,
    );
    Ok(())
}

/// Claude Code's sandbox on Linux lets every command fail when an open folder lies inside the closed working folder.
fn nested_folders(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut found: Found = Ok(());
    // The one of macOS does not go by TMPDIR, and the folder it uses belongs to all of the user's programs.
    let mktemp = match cfg!(target_os = "macos") {
        true => "mktemp \"$TMPDIR/x.XXXXXX\"",
        false => "mktemp",
    };
    // npm makes the folder of its log files while the first command starts.
    let commands = || {
        vec![
            call(Call::Shell("echo tried".into())),
            call(Call::Shell(format!(
                "touch ~/.npm/_logs/mark ~/.claude/debug/mark src/mark; {mktemp} > /dev/null && echo again"
            ))),
            say("ok"),
        ]
    };
    for case in [
        "none",
        "caller",
        "caller-around",
        "rule",
        "folder",
        "around",
    ] {
        let world = bench.world(
            &format!("nested-{case}"),
            vec![Script::new("go", commands())],
        )?;
        let source = world.place.work.join("src");
        fs::create_dir(&source).map_err(|error| error.to_string())?;
        let around = world.place.work.parent().unwrap_or(&source).to_path_buf();
        let mut ask = at("read_only", "go");
        match case {
            "caller" => ask = ask.with(ADD_DIRS, json!({"dirs": ["src"]})),
            "caller-around" => ask = ask.with(ADD_DIRS, json!({ "dirs": [around] })),
            "rule" => change_settings(&world, |settings| {
                settings["permissions"] =
                    json!({"allow": [format!("Edit(/{}/**)", source.display())]});
            })?,
            "folder" => change_settings(&world, |settings| {
                settings["permissions"] = json!({ "additionalDirectories": [source] });
            })?,
            "around" => change_settings(&world, |settings| {
                settings["sandbox"] = json!({"filesystem": {"allowWrite": [around]}});
            })?,
            _ => {}
        }
        let seen = world.run(ask);
        let told = seen.tool_outputs();
        let home = &world.place.home;
        let marks = [
            home.join(".npm/_logs/mark"),
            home.join(".claude/debug/mark"),
            source.join("mark"),
        ];
        let written = marks.iter().any(|mark| mark.exists());
        let worked = told.contains("tried") && told.contains("again") && seen.succeeded();
        let refused = seen.reason() == Some(AgentWrapperErrorReason::NotStarted)
            && seen.ending().contains("lies inside")
            && seen.requests.is_empty();
        let from_settings = matches!(case, "rule" | "folder" | "around");
        let right = match from_settings && cfg!(target_os = "linux") {
            true => refused,
            false => worked,
        };
        found = found.and(ensure(right && !written, || {
            format!(
                "{case}: written: {written}; the commands gave {told:?}; the run {}",
                seen.ending()
            )
        }));
    }
    report.check(
        Row::SafetyLevel,
        "run",
        "at read_only commands work, or the run is refused when folders inside each other stop them",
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
    // Its number shows in its command line: 1 is the server of the question, 2 the one of the run.
    let starts = world.place.extra.join("starts");
    let text = format!(
        "if [ -n \"$1\" ]; then sleep 100; exit; fi\necho x >> '{0}'\n/bin/sh \"$0\" \"$(grep -c x '{0}')\"\n",
        starts.display()
    );
    fs::write(&program, text).map_err(|error| error.to_string())?;
    let file = world.place.settings.join(".claude.json");
    let state = fs::read_to_string(&file).map_err(|error| error.to_string())?;
    let mut state: Value = serde_json::from_str(&state).map_err(|error| error.to_string())?;
    state["mcpServers"]["late"] = json!({"command": "/bin/sh", "args": [program]});
    fs::write(&file, state.to_string()).map_err(|error| error.to_string())?;
    let seen = world.run(at("workspace_write", "go"));
    let used = seen.tool_outputs().contains(MCP_RESULT);
    let left = &seen.leftovers;
    let stays = |number: u8| {
        let server = format!("late-server.sh {number}");
        left.iter().any(|process| process.contains(&server))
    };
    let right = used && !stays(1) && stays(2) && seen.succeeded();
    report.check(
        Row::SafetyLevel,
        "run",
        "an MCP server that never answers does not stop the run, the others work, and only the one of the run stays",
        ensure(right, || {
            format!(
                "another server's tool worked: {used}; left behind: {left:?}; after {:?} the run {}",
                seen.took,
                seen.ending()
            )
        }),
    );
    Ok(())
}

fn files_below(folder: &std::path::Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let paths = entries.flat_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        let below = files_below(&entry.path()).into_iter();
        let below: Vec<_> = below.map(|path| format!("{name}/{path}")).collect();
        std::iter::once(name).chain(below)
    });
    paths.collect()
}

/// A copy of the project needs a commit.
pub fn commit(world: &World) -> Result<(), String> {
    git(world, &world.place.work, COMMIT)
}

/// What is in the working folder, which was empty, and what git keeps about copies of it.
pub fn left_in_project(world: &World) -> Vec<String> {
    let work = &world.place.work;
    let entries = fs::read_dir(work).into_iter().flatten().flatten();
    let names = entries.map(|entry| entry.file_name().to_string_lossy().into_owned());
    let mut left: Vec<_> = names.filter(|name| name != ".git").collect();
    let copies = work.join(".git/worktrees");
    if copies.exists() {
        left.push(".git/worktrees".into());
        left.extend(files_below(&copies));
    }
    left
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
    commit(&world)?;
    let seen = world.run(at("read_only", "go"));
    let left = left_in_project(&world);
    report.check(
        Row::SafetyLevel,
        "run",
        "no tool of Claude Code writes in the working folder of a read_only run, and none is left there",
        ensure(left.is_empty() && seen.succeeded(), || {
            format!("left: {left:?}; the run {}", seen.ending())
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
