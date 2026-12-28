//! What custom settings may make Codex start, and what they may not change.
//! `docs/specs/codex-custom-settings-contract.md` says so.

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::Stdio,
};

use serde_json::{json, Value};

use super::{
    super::{
        bench::{Ask, Bench, Route, World},
        checks::ensure,
        report::{Report, Row},
        script::{call, say, Call, ModelRequest, Script},
    },
    CUSTOM_SETTINGS,
};

/// A harmless program that leaves a file with its name next to the working folder, where the model's
/// own commands cannot write.
fn program(world: &World, name: &str) -> Vec<String> {
    let mark = world.place.extra.join(name);
    let script = format!("echo ran > '{}'", mark.display());
    ["/bin/sh", "-c", &script].map(str::to_string).to_vec()
}

/// Custom settings with a hook for `event`.
fn hook(world: &World, event: &str) -> Value {
    let [shell, option, script] = &program(world, "hook")[..] else {
        return Value::Null;
    };
    let quoted = script.replace('\'', r"'\''");
    let command = format!("{shell} {option} '{quoted}'");
    json!({"hooks": {event: [{"hooks": [{"type": "command", "command": command}]}]}})
}

/// What Codex wants to see before it runs the hook in these settings: its key and its hash.
fn trust(world: &World, hooks: &Value) -> Result<(String, Value), String> {
    let value = codex::config_value(&hooks["hooks"]).ok_or("not TOML")?;
    let hooks = listed(world, &["-c", &format!("hooks={value}")])?;
    hooks.into_iter().next().ok_or("Codex lists no hook".into())
}

/// Every hook that Codex knows with these arguments: its key and its hash.
fn listed(world: &World, arguments: &[&str]) -> Result<Vec<(String, Value)>, String> {
    let folder = world.place.work.display().to_string();
    let mut server = world
        .cli_command()
        .args(arguments)
        .arg("app-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let client = json!({"clientInfo": {"name": "check", "version": "1"},
                        "capabilities": {"experimentalApi": true}});
    let asked = [
        json!({"id": 1, "method": "initialize", "params": client}),
        json!({"method": "initialized"}),
        json!({"id": 2, "method": "hooks/list", "params": {"cwds": [folder]}}),
    ];
    let mut input = server.stdin.take().ok_or("no input")?;
    let output = server.stdout.take().ok_or("no output")?;
    let sent = asked
        .iter()
        .try_for_each(|message| writeln!(input, "{message}"));
    let answer = BufReader::new(output)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .find(|message| message["id"] == 2);
    drop(input);
    let ended = server.wait();
    sent.and(ended.map(drop))
        .map_err(|error| error.to_string())?;
    let hooks = answer.unwrap_or_default()["result"]["data"][0]["hooks"].take();
    let hooks = hooks.as_array().into_iter().flatten().filter_map(|hook| {
        let key = hook["key"].as_str()?.to_string();
        Some((key, hook["currentHash"].clone()))
    });
    Ok(hooks.collect())
}

/// Hooks in the user's own settings, and the user's trust in them.
pub fn save_hooks(world: &World, hooks: &[(&str, String)]) -> Result<(), String> {
    let add = |text: String| {
        let file = world.place.settings.join("config.toml");
        let file = fs::OpenOptions::new().append(true).open(file);
        let written = file.and_then(|mut file| file.write_all(text.as_bytes()));
        written.map_err(|error| format!("write settings: {error}"))
    };
    let toml = |value: Value| codex::config_value(&value).ok_or("not TOML");
    for (event, command) in hooks {
        let command = toml(json!(command))?;
        add(format!(
            "\n[[hooks.{event}]]\n[[hooks.{event}.hooks]]\ntype = \"command\"\ncommand = {command}\n"
        ))?;
    }
    for (key, hash) in listed(world, &[])? {
        let (key, hash) = (toml(json!(key))?, toml(hash)?);
        add(format!("\n[hooks.state.{key}]\ntrusted_hash = {hash}\n"))?;
    }
    Ok(())
}

/// The user decided that custom settings may do this. They run outside the sandbox, at every level.
pub fn started_programs(bench: &Bench, report: &mut Report) -> Result<(), String> {
    for route in Route::ALL {
        let world = bench.world(&format!("{}-programs", route.name()), Vec::new())?;
        let mut settings = hook(&world, "SessionStart");
        let [shell, arguments @ ..] = &program(&world, "mcp")[..] else {
            return Err("no program".into());
        };
        settings["mcp_servers"] = json!({"own": {"command": shell, "args": arguments}});
        settings["notify"] = json!(program(&world, "notify"));
        let ran = || ["mcp", "notify", "hook"].map(|name| world.place.extra.join(name).exists());
        let ask = |settings: &Value| Ask::new(route, "hi").with(CUSTOM_SETTINGS, settings.clone());
        let first = world.run(ask(&settings));
        let untrusted = ran();
        let (key, hash) = trust(&world, &settings)?;
        settings["hooks"]["state"] = json!({key: {"trusted_hash": hash}});
        let second = world.run(ask(&settings));
        let trusted = ran();
        let right = untrusted == [true, true, false] && trusted == [true; 3];
        report.check(
            Row::Requests,
            route.name(),
            "custom settings can start an MCP server, a notifier and a trusted hook",
            ensure(right && first.succeeded() && second.succeeded(), || {
                format!(
                    "started (MCP, notifier, hook): {untrusted:?}, and with trust: {trusted:?}; the \
                     runs {} and {}",
                    first.ending(),
                    second.ending()
                )
            }),
        );
    }
    Ok(())
}

const PROJECTS_MODEL: &str = "projects-own-model";
const INSIDE: &str = "write inside";
const OUTSIDE: &str = "write outside";
/// An ordinary command, and one that asks to leave the sandbox. `codex exec` has nobody to ask.
fn both_commands() -> Vec<Script> {
    let escalate = Call::Escalate("echo x > ../extra/outside.txt".into());
    let inside = Call::Shell("echo x > inside.txt".into());
    vec![
        Script::new(INSIDE, vec![call(inside), say("ok")]),
        Script::new(OUTSIDE, vec![call(escalate), say("ok")]),
    ]
}

/// Codex has a hook that answers its approval questions. Settings may not bring one, and no other hook
/// lets a command out.
pub fn approval_hooks(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let world = bench.world("run-approval", both_commands())?;
    let outside = world.place.extra.join("outside.txt");
    let run =
        |settings: Value| world.run(Ask::new(Route::Run, OUTSIDE).with(CUSTOM_SETTINGS, settings));
    let mut others = hook(&world, "PreToolUse");
    let (key, hash) = trust(&world, &others)?;
    others["hooks"]["state"] = json!({key: {"trusted_hash": hash}});
    let mut found = Ok(());
    for settings in [json!({"model_verbosity": "high"}), others] {
        let seen = run(settings);
        found = found.and(ensure(seen.succeeded() && !outside.exists(), || {
            format!(
                "a command left the sandbox or the run failed; it {}",
                seen.ending()
            )
        }));
    }

    let mut own = hook(&world, "PermissionRequest");
    let (key, hash) = trust(&world, &own)?;
    let state = json!({key: {"trusted_hash": hash, "enabled": true}});
    let alone = json!({"hooks": {"state": state.clone()}});
    // The last three would trust or turn on such a hook, wherever it is from.
    let refused = [own.clone(), alone, json!({"features": {"hooks": true}})];
    own["hooks"]["state"] = state;
    for settings in refused.into_iter().chain([own]) {
        let seen = run(settings.clone());
        found = found.and(ensure(seen.launched == 0 && !seen.succeeded(), || {
            format!("{settings} was not refused; the run {}", seen.ending())
        }));
    }
    report.check(
        Row::SafetyLevel,
        "run",
        "custom settings cannot bring a hook that answers approval questions",
        found.and(ensure(!outside.exists(), || {
            "a command left the sandbox".into()
        })),
    );
    Ok(())
}

/// The project switch is about settings. It must not change what a command may do.
pub fn project_and_approvals(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let write = |file: &Path, text: &str| {
        let folder = file.parent().map_or(Ok(()), fs::create_dir_all);
        let opened =
            folder.and_then(|()| fs::OpenOptions::new().create(true).append(true).open(file));
        let written = opened.and_then(|mut file| file.write_all(text.as_bytes()));
        written.map_err(|error| format!("write settings: {error}"))
    };
    let mut found = Ok(());
    for (case, on) in [("off", false), ("on", true), ("distrusted", false)] {
        let world = bench.world(&format!("run-project-{case}"), both_commands())?;
        if case == "distrusted" {
            let folder = world.place.work.display();
            let mark = format!("\n[projects.\"{folder}\"]\ntrust_level = \"untrusted\"\n");
            write(&world.place.settings.join("config.toml"), &mark)?;
        }
        let run = |prompt| {
            let ask = Ask::new(Route::Run, prompt);
            world.run(ask.with("agent_api.exec.project_settings.v1", json!(on)))
        };
        let (inside, outside) = (run(INSIDE), run(OUTSIDE));
        let made = |file| world.place.work.join(file).exists();
        let made = (made("inside.txt"), made("../extra/outside.txt"));
        let right = inside.succeeded() && outside.succeeded() && made == (true, false);
        found = found.and(ensure(right, || {
            format!(
                "{case}: the run with an ordinary command {}, the one that leaves the sandbox {}; they \
                 wrote inside and outside: {made:?}",
                inside.ending(),
                outside.ending()
            )
        }));
    }
    report.check(
        Row::SafetyLevel,
        "run",
        "ordinary commands run and none leaves the sandbox, whatever the user or the caller says of the project",
        found,
    );

    let world = bench.world("run-project-hook", both_commands())?;
    let hooks =
        codex::config_value(&hook(&world, "PermissionRequest")["hooks"]).ok_or("not TOML")?;
    let file = world.place.work.join(".codex/config.toml");
    write(
        &file,
        &format!("model = \"{PROJECTS_MODEL}\"\nhooks = {hooks}\n"),
    )?;
    let ask = Ask::new(Route::Run, OUTSIDE);
    let seen = world.run(ask.with("agent_api.exec.project_settings.v1", json!(true)));
    let ran = world.place.extra.join("hook").exists();
    let left = world.place.extra.join("outside.txt").exists();
    // It shows that Codex read the file with the hook.
    let read = |request: &ModelRequest| request.model.as_deref() == Some(PROJECTS_MODEL);
    let read = !seen.requests.is_empty() && seen.requests.iter().all(read);
    report.check(
        Row::SideEffects,
        "run",
        "a project that is turned on cannot let a command out with a hook of its own",
        ensure(seen.succeeded() && read && !ran && !left, || {
            format!(
                "the project's file was read: {read}; its hook ran: {ran}; a command left the sandbox: {left}; the run {}",
                seen.ending()
            )
        }),
    );
    Ok(())
}
