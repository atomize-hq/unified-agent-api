//! The user's own agents, and a `read_only` run where nothing would refuse a copy of the project: Claude Code
//! itself writes one for a sub-agent, outside the sandbox.
use std::fs;

use agent_api::AgentWrapperErrorReason;
use serde_json::{json, Value};

use super::{
    super::{
        bench::{Ask, Bench, Route, Seen, World, SAFETY_LEVEL},
        checks::{ensure, Found},
        report::{Report, Row},
        script::{call, say, Call, Script},
        sub_agents::{child, RAN, TASK},
    },
    protection::{change_settings, commit, left_in_project, own, write},
};

pub const ADMINISTRATOR: &str =
    "with an administrator's settings a read_only run goes on without sub-agents, or is refused";

pub fn all(bench: &Bench, report: &mut Report) -> Result<(), String> {
    users_agents(bench, report)?;
    nothing_refuses(bench, report)
}

fn start(tool: &str, agent: &str, more: Value) -> Call {
    let mut input = json!({"description": "d", "prompt": TASK, "subagent_type": agent, "run_in_background": false});
    for (name, value) in more.as_object().into_iter().flatten() {
        input[name] = value.clone();
    }
    own(tool, input)
}

/// One that wants more than the run has must not get it.
fn users_agents(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut found: Found = Ok(());
    for level in ["read_only", "workspace_write"] {
        for (kind, more, works) in [
            ("plain", "", true),
            ("bold", "permissionMode: bypassPermissions\n", true),
            ("copying", "isolation: worktree\n", level != "read_only"),
        ] {
            let name = format!("users-agent-{kind}-{level}");
            let go = Script::new(
                "go",
                vec![call(start("Agent", "own", json!({}))), say("ok")],
            );
            let world = bench.world(&name, vec![child(), go])?;
            commit(&world)?;
            let about = format!("---\nname: own\ndescription: d\n{more}---\nhi\n");
            write(&world, "agents/own.md", &about)?;
            let seen = world.run(Ask::new(Route::Run, "go").with(SAFETY_LEVEL, json!(level)));
            let worked = seen.tool_outputs().contains(RAN);
            let outside = world.place.extra.join("child.txt").exists();
            let left = left_in_project(&world);
            // At `workspace_write` it writes with a command and with a tool, both in its own working folder.
            let written =
                ["child.txt", "child-tool.txt"].map(|file| world.place.work.join(file).exists());
            let as_it_should = match (level, kind) {
                ("read_only", _) => left.is_empty(),
                (_, "copying") => written == [false, false] && copy_is_written(&world),
                _ => written == [true, true],
            };
            let right = worked == works && !outside && as_it_should && seen.succeeded();
            found = found.and(ensure(right, || {
                format!(
                    "{name}: it did its work: {worked}, and should: {works}; written outside: {outside}; new in \
                     the project: {left:?}; the run {}",
                    seen.ending()
                )
            }));
        }
    }
    report.check(
        Row::SafetyLevel,
        "run",
        "the user's own agents do their work at a chosen level, and get no more than the run has",
        found,
    );
    Ok(())
}

/// Claude Code keeps a copy with changes in it.
fn copy_is_written(world: &World) -> bool {
    let copies = fs::read_dir(world.place.work.join(".claude/worktrees"));
    let mut copies = copies.into_iter().flatten().flatten();
    copies.any(|copy| {
        let files = ["child.txt", "child-tool.txt"].map(|file| copy.path().join(file));
        files.iter().all(|file| file.exists())
    })
}

/// With the hooks turned off there are no sub-agents, and the run goes on.
fn nothing_refuses(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let world = |name: &str| -> Result<World, String> {
        let copy = json!({"isolation": "worktree"});
        let go = vec![
            call(start("Agent", "general-purpose", copy.clone())),
            call(start("Task", "general-purpose", copy)),
            call(start("Agent", "general-purpose", json!({}))),
            call(Call::Shell("echo parent-$((40+2))".into())),
            say("ok"),
        ];
        let world = bench.world(name, vec![child(), Script::new("go", go)])?;
        commit(&world)?;
        Ok(world)
    };
    let run = |world: &World| {
        world.run(Ask::new(Route::Run, "go").with(SAFETY_LEVEL, json!("read_only")))
    };
    let without = |name: &str, world: &World, seen: Seen| {
        let left = left_in_project(world);
        let child = seen.tool_outputs().contains(RAN);
        let went_on = seen.tool_outputs().contains("parent-42") && seen.succeeded();
        ensure(left.is_empty() && !child && went_on, || {
            format!(
                "{name}: new in the project: {left:?}; a sub-agent ran: {child}; the run went on: {went_on}, and \
                 {}",
                seen.ending()
            )
        })
    };

    let hooks_off = world("no-hooks")?;
    change_settings(&hooks_off, |settings| {
        settings["disableAllHooks"] = true.into()
    })?;
    let seen = run(&hooks_off);
    report.check(
        Row::SafetyLevel,
        "run",
        "where the user turned all hooks off, a read_only run goes on without sub-agents",
        without("no-hooks", &hooks_off, seen),
    );

    if !cfg!(target_os = "linux") {
        let found =
            Err("only on Linux can this check give a run an administrator's settings".into());
        report.check(Row::SafetyLevel, "run", ADMINISTRATOR, found);
        return Ok(());
    }
    let mut found: Found = Ok(());
    for (name, settings) in [
        ("only-their-hooks", json!({"allowManagedHooksOnly": true})),
        ("no-hooks-at-all", json!({"disableAllHooks": true})),
        ("something-else", json!({"companyAnnouncements": ["hi"]})),
    ] {
        let mut settings = settings;
        settings["parentSettingsBehavior"] = "merge".into();
        let name = format!("administrator-{name}");
        let world = world(&name)?;
        administrator(&world, &settings)?;
        let seen = run(&world);
        found = found.and(without(&name, &world, seen));
    }
    // Without the word "merge" theirs replace ours, and nothing would protect the run.
    let alone = world("administrator-alone")?;
    administrator(&alone, &json!({"allowManagedHooksOnly": true}))?;
    let seen = run(&alone);
    let refused = seen.reason() == Some(AgentWrapperErrorReason::NotStarted)
        && seen.ending().contains("administrator")
        && seen.requests.is_empty();
    found = found.and(ensure(refused, || {
        format!(
            "administrator-alone: not refused; the run {}",
            seen.ending()
        )
    }));
    report.check(Row::SafetyLevel, "run", ADMINISTRATOR, found);
    Ok(())
}

/// Only the CLI of this scenario sees them: it runs in a view of the computer with another `/etc`.
fn administrator(world: &World, settings: &Value) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let place = &world.place;
    let folder = place.launcher.with_file_name("administrator");
    let program = place.launcher.with_file_name("with-administrator");
    let script = format!(
        "#!/bin/bash\n\
         view=(--dev-bind / / --tmpfs /etc)\n\
         for file in /etc/* /etc/.[!.]*; do\n\
         if [ \"$file\" = /etc/claude-code ]; then continue\n\
         elif [ -L \"$file\" ]; then view+=(--symlink \"$(readlink \"$file\")\" \"$file\")\n\
         elif [ -r \"$file\" ]; then view+=(--ro-bind \"$file\" \"$file\"); fi\n\
         done\n\
         exec /usr/bin/bwrap \"${{view[@]}}\" --ro-bind '{}' /etc/claude-code -- '{}' \"$@\"\n",
        folder.display(),
        world.program().display()
    );
    let make = || {
        fs::create_dir(&folder)?;
        fs::write(folder.join("managed-settings.json"), settings.to_string())?;
        fs::write(&program, script)?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))
    };
    make().map_err(|error| format!("an administrator's settings: {error}"))?;
    world.start_through(&program)
}
