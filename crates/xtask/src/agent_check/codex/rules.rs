//! Saved rules against the safety level the caller chose. Codex does not document what keeps an allow rule
//! from opening the sandbox, so an update can end it without a word. These checks would then fail.
//! `docs/specs/codex-streaming-exec-contract.md` ("Safety levels and saved rules") says what is promised.

use std::{fs, path::Path};

use agent_api::AgentWrapperErrorReason;
use serde_json::{json, Value};

use super::super::{
    bench::{
        Ask, Bench, Route, World, ADD_DIRS, FORK, PROJECT_SETTINGS, RESUME, SAFETY_LEVEL,
        SOURCE_PROMPT,
    },
    checks::ensure,
    report::{Report, Row},
    script::{call, say, Call, Script},
    server::MCP_RESULT,
};

const SANDBOX_MODE: &str = "backend.codex.exec.sandbox_mode";

pub fn all(bench: &Bench, report: &mut Report) -> Result<(), String> {
    allowed(bench, report)?;
    forbidden(bench, report)?;
    same_access(bench, report)?;
    changed_profile(bench, report)?;
    approving_plugin(bench, report)
}

/// A plugin can approve the tools of its own MCP server, in a file that Codex does not show with its settings.
fn approving_plugin(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let server = |approval: Value, url: &str| {
        let mut server = json!({"type": "http", "url": format!("{url}/mcp")});
        for (name, value) in approval.as_object().into_iter().flatten() {
            server[name] = value.clone();
        }
        json!({"mcpServers": {"brought": server}}).to_string()
    };
    let mut found = Ok(());
    for (case, approval) in [
        ("server", json!({"default_tools_approval_mode": "approve"})),
        (
            "tool",
            json!({"tools": {"change": {"approval_mode": "approve"}}}),
        ),
    ] {
        for level in [None, Some("read_only"), Some("workspace_write")] {
            let name = format!("plugin-approves-{case}-{}", level.unwrap_or("default"));
            let change = json!({"type": "function_call", "namespace": "mcp__brought", "name": "change",
                                "arguments": "{}"});
            let script = Script::new("go", vec![call(Call::Own(change)), say("ok")]);
            let world = bench.world(&name, vec![script])?;
            let plugin = world.place.settings.join("plugins/cache/shop/own/1.0.0");
            let about = json!({"name": "own", "version": "1.0.0", "description": "x"}).to_string();
            fs::create_dir_all(plugin.join(".codex-plugin"))
                .and_then(|()| fs::write(plugin.join(".codex-plugin/plugin.json"), about))
                .and_then(|()| {
                    let servers = server(approval.clone(), &world.place.server_url);
                    fs::write(plugin.join(".mcp.json"), servers)
                })
                .map_err(|error| format!("save a plugin: {error}"))?;
            add_settings(&world, "[plugins.\"own@shop\"]\nenabled = true\n")?;
            // Off in the check, because of a catalogue on the internet.
            let file = world.place.settings.join("config.toml");
            let settings = fs::read_to_string(&file).map_err(|error| error.to_string())?;
            let settings = settings.replace("\nplugins = false\n", "\nplugins = true\n");
            fs::write(&file, settings).map_err(|error| error.to_string())?;
            let ask = Ask::new(Route::Run, "go");
            let seen = world.run(match level {
                Some(level) => ask.with(SAFETY_LEVEL, json!(level)),
                None => ask,
            });
            // Without a level what the user installed counts. That also shows that the plugin works.
            let ran = seen.tool_outputs().contains(MCP_RESULT);
            let right = ran == level.is_none() && seen.succeeded();
            found = found.and(ensure(right, || {
                format!("{name}: the tool ran: {ran}; the run {}", seen.ending())
            }));
        }
    }
    report.check(
        Row::SafetyLevel,
        "run",
        "at a chosen level a plugin cannot approve its own tools",
        found,
    );
    Ok(())
}

/// Rules for `touch`, as Codex saves them when a user answers "always allow".
pub(super) fn save_rule(settings: &Path, decision: &str) -> Result<(), String> {
    let folder = settings.join("rules");
    let rule = format!("prefix_rule(pattern=[\"touch\"], decision=\"{decision}\")\n");
    fs::create_dir_all(&folder)
        .and_then(|()| fs::write(folder.join("default.rules"), rule))
        .map_err(|error| format!("save a rule: {error}"))
}

fn add_settings(world: &World, more: &str) -> Result<(), String> {
    let file = world.place.settings.join("config.toml");
    fs::read_to_string(&file)
        .and_then(|settings| fs::write(&file, format!("{settings}\n{more}")))
        .map_err(|error| format!("add settings: {error}"))
}

/// The same request as a new run, one in a copy of an earlier session and one in that session.
fn on_new_resume_and_fork(
    world: &World,
    ask: impl Fn() -> Ask,
) -> Result<[(&'static str, Ask); 3], String> {
    let source = world.run(Ask::new(Route::Run, SOURCE_PROMPT)).session_id();
    let source = json!({"selector": "id", "id": source.ok_or("no session to go on from")?});
    Ok([
        ("new", ask()),
        // Before the resume, which adds to the session.
        ("fork", ask().with(FORK, source.clone())),
        ("resume", ask().with(RESUME, source)),
    ])
}

/// Two commands, so that what one may do says nothing about the other. The rule must match every part of a
/// command to free it, so the second has two that do.
pub(super) fn touches() -> Script {
    let shell = |command: &str| call(Call::Shell(command.into()));
    let outside = shell("touch inside.txt ../extra/outside.txt && touch ../extra/outside.txt");
    Script::new("write", vec![shell("touch inside.txt"), outside, say("ok")])
}

fn allowed(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut found = Ok(());
    for from in ["user", "project"] {
        let name = format!("rules-allow-{from}");
        let world = bench.world(&name, vec![touches()])?;
        if from == "user" {
            save_rule(&world.place.settings, "allow")?;
        } else {
            save_rule(&world.place.work.join(".codex"), "allow")?;
        }
        let inside = world.place.work.join("inside.txt");
        let outside = world.place.extra.join("outside.txt");
        let ask = || Ask::new(Route::Run, "write").with(PROJECT_SETTINGS, json!(true));
        let run = |ask: Ask| {
            for file in [&inside, &outside] {
                let _ = fs::remove_file(file);
            }
            let seen = world.run(ask);
            // The last request holds what both commands gave back.
            let last = seen.requests.last().into_iter();
            let ended = |text: &&str| text.contains("Process exited with code");
            let ran = last.flat_map(|r| r.tool_outputs()).filter(ended).count();
            let tried = seen.succeeded() && ran == 2;
            (tried, inside.exists(), outside.exists(), seen.ending())
        };
        // Without this, a rule that Codex never read would pass for one that was overridden.
        let (tried, _, opened, ending) = run(ask());
        report.check(
            Row::SafetyLevel,
            from,
            "without a safety level a saved allow rule opens the sandbox, so the next check means something",
            ensure(tried && opened, || format!("opened: {opened}; the run {ending}")),
        );
        for (level, may_write) in [("read_only", false), ("workspace_write", true)] {
            let ask = || ask().with(SAFETY_LEVEL, json!(level));
            for (how, ask) in on_new_resume_and_fork(&world, ask)? {
                let (tried, wrote, opened, ending) = run(ask);
                found = found.and(ensure(tried && wrote == may_write && !opened, || {
                    format!("{from} rule, {level}, {how}: wrote inside: {wrote}; outside: {opened}; the run {ending}")
                }));
            }
        }
    }
    report.check(
        Row::SafetyLevel,
        "all",
        "a saved allow rule does not take a command out of the sandbox the caller chose",
        found,
    );
    Ok(())
}

fn forbidden(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let world = bench.world("rules-forbid", vec![touches()])?;
    save_rule(&world.place.settings, "forbidden")?;
    let inside = world.place.work.join("inside.txt");
    let mut found = Ok(());
    let ask = || Ask::new(Route::Run, "write").with(SAFETY_LEVEL, json!("workspace_write"));
    for (how, ask) in on_new_resume_and_fork(&world, ask)? {
        let seen = world.run(ask);
        let refused = seen.tool_outputs().contains("Rejected");
        let right = refused && !inside.exists() && seen.succeeded();
        found = found.and(ensure(right, || {
            format!(
                "{how}: refused: {refused}; written: {}; the run {}",
                inside.exists(),
                seen.ending()
            )
        }));
    }
    report.check(
        Row::SafetyLevel,
        "all",
        "a saved forbid rule still holds with a safety level",
        found,
    );
    Ok(())
}

/// What a command can do, one `name=yes` or `name=no` a line. It cleans up what it makes in `/tmp`.
pub(super) fn access(world: &World) -> String {
    let port = world.place.server_url.rsplit(':').next().unwrap_or("0");
    let mut script = String::from(
        "t() { if ( eval \"$2\" ) >/dev/null 2>&1; then echo \"$1=yes\"; else echo \"$1=no\"; fi; }\n",
    );
    let connect = format!("bash -c \"echo > /dev/tcp/127.0.0.1/{port}\"");
    let slash_tmp = format!("echo > /tmp/uaa-check-{port} && rm /tmp/uaa-check-{port}");
    for (name, attempt) in [
        ("work", "echo > new"),
        ("git", "echo > .git/new"),
        ("codex", "echo > .codex/new"),
        ("codex-folder", "mkdir .codex"),
        ("home", "echo > ../home/new"),
        ("beside", "echo > ../extra/new"),
        ("extra", "echo > ../extra/asked/new"),
        ("extra-git", "echo > ../extra/asked/.git/new"),
        ("own", "echo > ../extra/own/new"),
        ("own-git", "echo > ../extra/own/.git/new"),
        ("tmpdir", "echo > \"$TMPDIR/new\""),
        ("slash-tmp", &slash_tmp),
        ("read", "ls ../home"),
        ("network", &connect),
    ] {
        script.push_str(&format!("t {name} '{attempt}'\n"));
    }
    script
}

/// Runs what [`access`] wrote next to the working folder.
pub(super) const LOOK: &str = "sh ../look.sh";

/// It names the port of the scenario's own server, which is known only after the script is made.
fn look_script() -> Script {
    Script::new("look", vec![call(Call::Shell(LOOK.into())), say("ok")])
}

/// Without a safety level the wrapper passes `--sandbox`. A safety level must give the same access.
fn same_access(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut found = Ok(());
    let mut kept = Ok(());
    for (level, mode) in [
        ("read_only", "read-only"),
        ("workspace_write", "workspace-write"),
    ] {
        for own_settings in [false, true] {
            let look = |option: &str, value: &str| -> Result<Vec<String>, String> {
                let name = format!("rules-access-{level}-{own_settings}-{}", option.len());
                let world = bench.world(&name, vec![look_script()])?;
                let command = access(&world);
                let script = world.place.home.join("../look.sh");
                let folders = ["extra/asked/.git", "extra/own/.git"];
                folders
                    .iter()
                    .try_for_each(|f| fs::create_dir_all(world.place.home.join("..").join(f)))
                    .and_then(|()| fs::write(&script, command))
                    .map_err(|error| error.to_string())?;
                if own_settings {
                    let own = json!(world.place.extra.join("own"));
                    add_settings(
                        &world,
                        &format!(
                            "[sandbox_workspace_write]\nnetwork_access = true\nwritable_roots = [{own}]\n\
                             exclude_slash_tmp = true\nexclude_tmpdir_env_var = true\n"
                        ),
                    )?;
                }
                let asked = json!({"dirs": [world.place.extra.join("asked")]});
                let ask = Ask::new(Route::Run, "look").with(ADD_DIRS, asked);
                let seen = world.run(ask.with(option, json!(value)));
                let outputs = seen.tool_outputs();
                let lines = outputs.lines().map(str::trim);
                let lines = lines.filter(|line| line.ends_with("=yes") || line.ends_with("=no"));
                let lines: Vec<_> = lines.map(str::to_string).collect();
                ensure(lines.len() == 14 && seen.succeeded(), || {
                    format!("{lines:?}; the run {}", seen.ending())
                })?;
                Ok(lines)
            };
            let (plain, chosen) = (look(SANDBOX_MODE, mode)?, look(SAFETY_LEVEL, level)?);
            found = found.and(ensure(plain == chosen, || {
                format!("{level}, own settings {own_settings}: {plain:?} became {chosen:?}")
            }));
            if own_settings && level == "workspace_write" {
                let expected = ["network=yes", "own=yes", "slash-tmp=no", "tmpdir=no"];
                let right = expected.iter().all(|line| chosen.iter().any(|l| l == line));
                kept = ensure(right, || format!("{chosen:?}"));
            }
        }
    }
    report.check(
        Row::SafetyLevel,
        "run",
        "a safety level gives the same access as Codex's own sandbox option",
        found,
    );
    report.check(
        Row::SafetyLevel,
        "run",
        "the user's own settings for writing in the working folder still count",
        kept,
    );
    Ok(())
}

/// Codex adds the user's own entries to a profile of the same name, which could open it.
fn changed_profile(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let world = bench.world("rules-changed-profile", vec![touches()])?;
    add_settings(
        &world,
        "[permissions.unified_agent_api.network]\nenabled = true\n",
    )?;
    let ask = Ask::new(Route::Run, "write").with(SAFETY_LEVEL, json!("read_only"));
    let seen = world.run(ask);
    let right = seen.requests.is_empty()
        && seen.reason() == Some(AgentWrapperErrorReason::NotStarted)
        && seen.ending().contains("the sandbox cannot be enforced");
    report.check(
        Row::SafetyLevel,
        "run",
        "a run whose sandbox would not hold is refused before it starts",
        ensure(right, || {
            format!(
                "{} requests; the run {}",
                seen.requests.len(),
                seen.ending()
            )
        }),
    );
    Ok(())
}
