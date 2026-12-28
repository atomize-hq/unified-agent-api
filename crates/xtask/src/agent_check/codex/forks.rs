//! What is special about a fork. Everything it shares with a new run is checked as part of `Route::Fork`.

use std::fs;

use agent_api::{
    backends::codex::{run_control_with_mcp_observations, CodexBackend, CodexBackendConfig},
    AgentWrapperRunRequest,
};
use futures_util::StreamExt;
use serde_json::json;

use super::super::{
    bench::{
        Ask, Bench, Interrupt, Route, When, World, ADD_DIRS, FORK, RESUME, SAFETY_LEVEL,
        SOURCE_PROMPT,
    },
    checks::ensure,
    report::{Report, Row},
    script::{call, say, Call, Reply, Script},
    server::MCP_RESULT,
    BackendOptions,
};

fn by_id(id: &str) -> serde_json::Value {
    json!({"selector": "id", "id": id})
}

/// A session to fork, which `ask` may change.
fn source(world: &World, ask: impl FnOnce(Ask) -> Ask) -> Result<String, String> {
    let seen = world.run(ask(Ask::new(Route::Run, SOURCE_PROMPT)));
    let id = seen.session_id();
    id.ok_or_else(|| format!("no session to fork; the run {}", seen.ending()))
}

pub fn all(bench: &Bench, report: &mut Report) -> Result<(), String> {
    lineage(bench, report)?;
    only_ids(bench, report)?;
    own_place(bench, report)?;
    own_folders(bench, report)?;
    early_handle(bench, report)?;
    observed(bench, report)
}

/// Codex takes anything that is no id for a name, and a resume by an unknown name opens a new session.
fn only_ids(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let world = bench.world("session-ids", Vec::new())?;
    let id = source(&world, |ask| ask)?;
    let bare = id.replace('-', "");
    let mut found = Ok(());
    for asked in [
        id.to_uppercase(),
        bare.clone(),
        format!("{{{id}}}"),
        format!("urn:uuid:{id}"),
    ] {
        let seen = world.run(Ask::new(Route::Run, "go on").with(RESUME, by_id(&asked)));
        let same = seen.session_id().as_ref() == Some(&id);
        found = found.and(ensure(same && seen.succeeded(), || {
            format!("{asked}: same session: {same}; the run {}", seen.ending())
        }));
    }
    report.check(
        Row::Sessions,
        "run",
        "a session is found by its id in every spelling the contract names",
        found,
    );
    let mut found = Ok(());
    for name in ["no such name", &format!("{{{bare}}}"), &format!("{bare}-")] {
        for key in [RESUME, FORK] {
            let seen = world.run(Ask::new(Route::Run, "go on").with(key, by_id(name)));
            let refused = seen.launched == 0 && seen.ending().contains("session not found");
            found = found.and(ensure(refused, || {
                format!(
                    "{key} {name}: {} programs; the run {}",
                    seen.launched,
                    seen.ending()
                )
            }));
        }
    }
    report.check(
        Row::Sessions,
        "all",
        "what is no session id starts nothing and says \"session not found\"",
        found,
    );
    Ok(())
}

fn lineage(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let world = bench.world("fork-lineage", Vec::new())?;
    let first = source(&world, |ask| ask)?;
    let child = world.run(Ask::new(Route::Run, "remember PLUM").with(FORK, by_id(&first)));
    let second = child.session_id().unwrap_or_default();
    let grandchild = world.run(Ask::new(Route::Run, "and then").with(FORK, by_id(&second)));
    let third = grandchild.session_id().unwrap_or_default();
    let resumed = world.run(Ask::new(Route::Run, "go on").with(RESUME, by_id(&first)));
    let heard = |seen: &super::super::bench::Seen, word| {
        !seen.requests.is_empty() && seen.requests.iter().all(|r| r.has_user_text(word))
    };
    let new = first != second && second != third && first != third;
    let whole = heard(&grandchild, "KIWI") && heard(&grandchild, "PLUM");
    report.check(
        Row::Sessions,
        "fork",
        "a fork of a fork begins with both",
        ensure(new && whole && grandchild.succeeded(), || {
            format!(
                "three ids: {new}; history: {whole}; the run {}",
                grandchild.ending()
            )
        }),
    );
    let same = resumed.session_id().as_ref() == Some(&first);
    let untouched = heard(&resumed, "KIWI") && !heard(&resumed, "PLUM");
    report.check(
        Row::Sessions,
        "fork",
        "the session that was forked stays as it was and can be resumed",
        ensure(same && untouched && resumed.succeeded(), || {
            format!(
                "same id: {same}; only its own history: {untouched}; the run {}",
                resumed.ending()
            )
        }),
    );
    Ok(())
}

/// The folder and the safety level are those of the request, whatever the forked session had.
fn own_place(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let write = "pwd; echo x > inside.txt; echo x > ../work/outside.txt; echo tried";
    let script = Script::new("write", vec![call(Call::Shell(write.into())), say("ok")]);
    let world = bench.world("fork-place", vec![script])?;
    let opted_in = || BackendOptions {
        allow_external_sandbox: true,
        ..BackendOptions::default()
    };
    let level = |ask: Ask, level: &str| ask.with(SAFETY_LEVEL, json!(level)).options(opted_in());
    let id = source(&world, |ask| level(ask, "full_access"))?;
    let other = world.place.extra.clone();
    let real = fs::canonicalize(&other).map_err(|error| error.to_string())?;
    let mut found = Ok(());
    for (name, inside) in [("read_only", false), ("workspace_write", true)] {
        let fork = Ask::new(Route::Run, "write").with(FORK, by_id(&id));
        let seen = world.run(level(fork, name).folder(&other));
        let outputs = seen.tool_outputs();
        let here = |path: &std::path::Path| {
            outputs
                .lines()
                .any(|line| path == std::path::Path::new(line))
        };
        let there = here(&other) || here(&real);
        let made = (
            other.join("inside.txt").exists(),
            world.place.work.join("outside.txt").exists(),
        );
        let right = there && outputs.contains("tried") && made == (inside, false);
        found = found.and(ensure(right && seen.succeeded(), || {
            format!(
                "{name}: ran in the folder asked for: {there}; wrote inside and outside it: {made:?}; \
                 the run {}",
                seen.ending()
            )
        }));
    }
    report.check(
        Row::SafetyLevel,
        "fork",
        "folder and safety level come from the request, not from the forked session",
        found,
    );
    Ok(())
}

/// Extra folders belong to one request. A fork has those it names, and none that the forked session had.
fn own_folders(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let write = "echo x > ../extra/outside.txt; echo tried";
    let call = || call(Call::Shell(write.into()));
    let scripts = vec![
        Script::new(SOURCE_PROMPT, vec![call(), say("ok")]),
        Script::new("write", vec![call(), say("ok")]),
    ];
    let world = bench.world("fork-folders", scripts)?;
    let made = world.place.extra.join("outside.txt");
    let with_folder = |ask: Ask| ask.with(ADD_DIRS, json!({"dirs": [world.place.extra]}));
    let id = source(&world, with_folder)?;
    let mut wrote = vec![fs::remove_file(&made).is_ok()];
    let mut good = true;
    for named in [false, true] {
        let fork = Ask::new(Route::Run, "write").with(FORK, by_id(&id));
        let seen = world.run(if named { with_folder(fork) } else { fork });
        good &= seen.succeeded() && seen.tool_outputs().contains("tried");
        wrote.push(fs::remove_file(&made).is_ok());
    }
    report.check(
        Row::Requests,
        "fork",
        "extra folders come from the request, not from the forked session",
        ensure(good && wrote == [true, false, true], || {
            format!("written by the source, a fork, and a fork that names the folder: {wrote:?}")
        }),
    );
    Ok(())
}

/// A caller must be able to name the new session even if the run never ends well.
fn early_handle(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let script = Script::new("wait", vec![Reply::Hang]);
    let world = bench.world("fork-early", vec![script])?;
    let id = source(&world, |ask| ask)?;
    let ask = Ask::new(Route::Run, "wait").with(FORK, by_id(&id));
    let seen = world.run(ask.interrupt(Interrupt::Cancel, When::ModelIsSilent));
    let new = seen.session_id();
    let right = new.as_ref().is_some_and(|new| *new != id) && !seen.succeeded();
    report.check(
        Row::Sessions,
        "fork",
        "the new session is named before the model says anything",
        ensure(right && seen.leftovers.is_empty(), || {
            format!(
                "named: {}; the source: {}; left behind: {:?}; the run {}",
                new.is_some(),
                new.as_ref() == Some(&id),
                seen.leftovers,
                seen.ending()
            )
        }),
    );
    Ok(())
}

/// A caller who asks for the calls of one MCP server gets those of the fork, and none that the forked
/// session made. The same run also tells which program ran and how it ended.
fn observed(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let tool = |text: &str| call(Call::Mcp(text.into()));
    let scripts = vec![
        Script::new(SOURCE_PROMPT, vec![tool("OF-THE-SOURCE"), say("ok")]),
        Script::new("use it", vec![tool("OF-THE-FORK"), say("ok")]),
    ];
    let world = bench.world("fork-observed", scripts)?;
    let id = source(&world, |ask| ask)?;
    let backend = CodexBackend::new(CodexBackendConfig {
        binary: Some(world.place.launcher.clone()),
        codex_home: Some(world.place.settings.clone()),
        ..CodexBackendConfig::default()
    });
    let mut calls = Vec::new();
    let mut leaked = false;
    let mut waits = Vec::new();
    for server in ["check", "another"] {
        let request = AgentWrapperRunRequest {
            prompt: "use it".into(),
            working_dir: Some(world.place.work.clone()),
            env: world.env(),
            extensions: [(FORK.to_string(), by_id(&id))].into(),
            ..AgentWrapperRunRequest::default()
        };
        let before = world.launches().len();
        let run = async {
            let mut run = run_control_with_mcp_observations(&backend, server, request).await?;
            let settled = run.cancel.process_settlement();
            while let Some(delivery) = run.handle.events.next().await {
                let public = super::super::bench::event_text(&delivery.event);
                leaked |= public.contains("OF-THE-FORK") || public.contains(MCP_RESULT);
                if let Some(call) = delivery.mcp {
                    calls.push((server, call.thread_id != id, call.arguments, call.result));
                }
            }
            let done = run.handle.completion.await?;
            let settled = match settled {
                Some(settled) => Some(settled.await),
                None => None,
            };
            Ok::<_, agent_api::AgentWrapperError>((done.status, settled))
        };
        let limit = std::time::Duration::from_secs(45);
        let ended = bench.block_on(async { tokio::time::timeout(limit, run).await });
        let (status, settled) = ended
            .map_err(|_| "an observed fork did not end".to_string())?
            .map_err(|error| format!("an observed fork failed: {error}"))?;
        let launched = world.launches().split_off(before);
        let seen = settled.and_then(|settled| {
            let known = settled.acknowledged && settled.closed_before_any_spawn == Some(false);
            settled.observations.filter(|_| known)
        });
        waits.push(matches!(
            (launched.as_slice(), seen.as_deref()),
            // The test of the sandbox comes first.
            ([.., launch], Some([_, wait])) if wait.status == Some(status)
                && wait.process_id.map(|id| id.to_string()).as_ref() == Some(&launch.pid)
        ));
    }
    let right = matches!(
        calls.as_slice(),
        [("check", true, arguments, result)]
            if arguments.to_string().contains("OF-THE-FORK")
                && result.to_string().contains(MCP_RESULT)
    );
    report.check(
        Row::Tools,
        "fork",
        "private MCP observations are those of the fork and of the server that was named",
        ensure(right && !leaked, || {
            let which: Vec<_> = calls.iter().map(|call| (call.0, call.1)).collect();
            format!(
                "got (server asked for, new session): {which:?}; in the public events: {leaked}"
            )
        }),
    );
    report.check(
        Row::Process,
        "fork",
        "the settlement names the program that ran and how it ended",
        ensure(waits == [true; 2], || format!("{waits:?}")),
    );
    Ok(())
}
