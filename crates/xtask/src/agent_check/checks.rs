//! The checks behind each row, and those of requests, sessions, safety, side effects and commands.
//! Each one looks at what a caller of the shared API sees, or at what reached the CLI and the model.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::Duration,
};

use agent_api::{
    mcp::{
        AgentWrapperMcpAddRequest, AgentWrapperMcpAddTransport, AgentWrapperMcpCommandContext,
        AgentWrapperMcpCommandOutput, AgentWrapperMcpGetRequest, AgentWrapperMcpListRequest,
        AgentWrapperMcpRemoveRequest,
    },
    AgentWrapperError, AgentWrapperGateway, AgentWrapperKind,
};
use serde_json::json;

use super::{
    bench::{
        locked, Ask, Bench, Route, Seen, World, ADD_DIRS, EXTERNAL_SANDBOX, FORK, MODEL, RESUME,
    },
    names,
    outcomes::{
        broken_line, counted, errors, failed_command, process, slow_caller, tool_events, tools,
        unknown_events,
    },
    parallel, protection,
    report::{Report, Row},
    script::{call, say, Call, Script, SECRET_IN_ERROR},
    settings::{custom_settings, effort, project_settings, safety_levels},
    sub_agents, BackendOptions, SECRET_KEY,
};

pub type Found = Result<(), String>;

/// Real CLIs running at the same time. More would slow each one down.
const AT_ONCE: usize = 5;

type Section = fn(&Bench, &mut Report, Route) -> Result<(), String>;

const ON_EACH_ROUTE: [Section; 9] = [
    tools,
    errors,
    process,
    requests,
    sessions,
    safety,
    failed_command,
    slow_caller,
    project_settings,
];
const ONCE: [Section; 14] = [
    |bench, report, _| effort(bench, report),
    |bench, report, _| safety_levels(bench, report),
    |bench, report, _| protection::sandbox_unavailable(bench, report),
    |bench, report, _| protection::approval_hooks(bench, report),
    |bench, report, _| protection::mcp_tools(bench, report),
    |bench, report, _| sub_agents::all(bench, report),
    |bench, report, _| parallel::all(bench, report),
    |bench, report, _| custom_settings(bench, report),
    |bench, report, _| names::all(bench, report),
    |bench, report, _| unknown_events(bench, report),
    |bench, report, _| broken_line(bench, report),
    |bench, report, _| fork(bench, report),
    |bench, report, _| mcp(bench, report),
    |bench, report, _| bench.agent.own_checks(bench, report),
];

pub fn run(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let each = Route::ALL.map(|route| ON_EACH_ROUTE.map(|section| (section, route)));
    let once = ONCE.map(|section| (section, Route::Run));
    let sections = [each.concat(), once.to_vec()].concat();

    let next = AtomicUsize::new(0);
    let done = Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..AT_ONCE {
            scope.spawn(|| loop {
                let at = next.fetch_add(1, Ordering::SeqCst);
                let Some((section, route)) = sections.get(at) else {
                    return;
                };
                let mut part = Report::default();
                let ended = section(bench, &mut part, *route);
                locked(&done).insert(at, ended.map(|()| part));
            });
        }
    });
    // In the order above, whatever finished first.
    for part in std::mem::take(&mut *locked(&done)).into_values() {
        report.add(part?);
    }
    limits(report);
    by_name(bench, report)?;
    Ok(())
}

/// Conclusions over all runs, so these come last.
pub fn afterwards(bench: &Bench, report: &mut Report) {
    for route in Route::ALL {
        let unknown = bench.unknown(route);
        report.check(
            Row::Events,
            route.name(),
            "no ordinary run prints an event that nobody here knows",
            ensure(unknown.is_empty(), || unknown.join("; ")),
        );
    }
    let super::bench::ChangedHomes { accepted, refused } = bench.changed_homes();
    report.check(
        Row::SideEffects,
        "all",
        super::HOME_ADDITIONS,
        ensure(accepted.is_empty(), || {
            format!("{} files and folders", accepted.len())
        }),
    );
    report.check(
        Row::SideEffects,
        "all",
        "the user's own settings folder stays as it was",
        ensure(refused.is_empty(), || {
            let shown = refused.iter().take(20);
            let shown: Vec<_> = shown
                .map(|(path, name)| format!("{path} ({name})"))
                .collect();
            format!("{} changes: {}", refused.len(), shown.join(", "))
        }),
    );
    let mut leaks = Vec::new();
    for (name, given) in bench.given() {
        if [SECRET_KEY, SECRET_IN_ERROR]
            .iter()
            .any(|secret| given.contains(secret))
        {
            leaks.push(name);
        }
    }
    report.check(
        Row::SideEffects,
        "all",
        "no secret in events or errors",
        ensure(leaks.is_empty(), || {
            format!("found in: {}", leaks.join(", "))
        }),
    );
}

pub fn ensure(good: bool, why: impl FnOnce() -> String) -> Found {
    if good {
        Ok(())
    } else {
        Err(why())
    }
}

fn requests(bench: &Bench, report: &mut Report, route: Route) -> Result<(), String> {
    let name = route.name();
    let prompt = "report the folder";
    let look = "/bin/pwd; echo \"$UAA_CHECK_VALUE\"";
    let script = Script::new(prompt, vec![call(Call::Shell(look.into())), say("ok")]);
    let world = bench.world(&format!("{name}-request"), vec![script])?;
    let model = bench.agent.models()[1];
    let seen = world.run(
        Ask::new(route, prompt)
            .with(MODEL, json!(model))
            .env("UAA_CHECK_VALUE", "value-from-the-caller"),
    );
    let ending = || format!("the run {}", seen.ending());
    let sent = seen.requests.iter().any(|r| r.has_user_text(prompt));
    report.check(
        Row::Requests,
        name,
        "the prompt reaches the model",
        ensure(sent, ending),
    );
    let models: BTreeSet<_> = seen.requests.iter().map(|r| r.model.clone()).collect();
    let right = models == BTreeSet::from([Some(model.to_string())]);
    report.check(
        Row::Requests,
        name,
        "the model reaches the CLI",
        ensure(right, || {
            format!("asked for {model}, the CLI used {models:?}")
        }),
    );
    let outputs = seen.tool_outputs();
    let folder = world.place.work.display().to_string();
    let shown = || format!("a command printed {outputs:?}; {}", ending());
    report.check(
        Row::Requests,
        name,
        "the working folder reaches the CLI",
        ensure(outputs.lines().any(|line| line == folder), shown),
    );
    report.check(
        Row::Requests,
        name,
        "environment values reach the CLI",
        ensure(outputs.contains("value-from-the-caller"), shown),
    );

    let (made, seen) = write_outside(bench, route, "extra-folder", |world, ask| {
        ask.with(ADD_DIRS, json!({"dirs": [world.place.extra]}))
    })?;
    report.check(
        Row::Requests,
        name,
        "extra folders reach the CLI",
        ensure(made, || {
            format!("a command could not write there; the run {}", seen.ending())
        }),
    );

    let prompt = "--version is only text";
    let seen = bench.one("dash", Vec::new(), Ask::new(route, prompt))?;
    let sent = seen.requests.iter().any(|r| r.has_user_text(prompt));
    report.check(
        Row::Requests,
        name,
        "a prompt that starts with dashes is still a prompt",
        ensure(sent, || format!("the run {}", seen.ending())),
    );

    let unknown = Ask::new(route, "hi").with("agent_api.unknown.key.v1", json!(true));
    for (case, what, ask) in [
        (
            "unknown",
            "an unknown request is refused before launch",
            unknown,
        ),
        (
            "empty",
            "an empty prompt is refused before launch",
            Ask::new(route, " "),
        ),
    ] {
        let seen = bench.one(case, Vec::new(), ask)?;
        let refused = matches!(
            seen.completion,
            Some(Err(AgentWrapperError::UnsupportedCapability { .. }
                | AgentWrapperError::InvalidRequest { .. }))
        );
        report.check(
            Row::Requests,
            name,
            what,
            ensure(refused && seen.launched == 0, || {
                format!("{} launches; the run {}", seen.launched, seen.ending())
            }),
        );
    }
    Ok(())
}

/// Asks for a command that writes to the extra folder, and says whether the file is there.
fn write_outside(
    bench: &Bench,
    route: Route,
    name: &str,
    adjust: impl FnOnce(&World, Ask) -> Ask,
) -> Result<(bool, Seen), String> {
    let world_name = format!("{}-{name}", route.name());
    // The path is known only to the command itself: the extra folder is next to the working one.
    let write = "echo written > ../extra/outside.txt; echo written > inside.txt";
    let script = Script::new("write", vec![call(Call::Shell(write.into())), say("ok")]);
    let world = bench.world(&world_name, vec![script])?;
    let seen = world.run(adjust(&world, Ask::new(route, "write")));
    if !world.place.work.join("inside.txt").exists() {
        return Err(format!(
            "{world_name}: no command ran; the run {}",
            seen.ending()
        ));
    }
    Ok((world.place.extra.join("outside.txt").exists(), seen))
}

fn sessions(bench: &Bench, report: &mut Report, route: Route) -> Result<(), String> {
    let name = route.name();
    let world = bench.world(&format!("{name}-session"), Vec::new())?;
    let first = world.run(Ask::new(route, "remember KIWI"));
    let id = first.session_id();
    report.check(
        Row::Sessions,
        name,
        "a run returns its session id",
        ensure(id.is_some(), || {
            format!("no id; the run {}", first.ending())
        }),
    );
    let id = id.unwrap_or_default();
    for (runs, what, selector) in [
        (1, "resume by id", json!({"selector": "id", "id": id})),
        (2, "resume the last session", json!({"selector": "last"})),
    ] {
        let seen = world.run(Ask::new(route, "and then").with(RESUME, selector));
        let continued = seen
            .requests
            .iter()
            .any(|r| r.has_user_text("KIWI") && r.has_user_text("and then"));
        report.check(
            Row::Sessions,
            name,
            what,
            ensure(
                continued && seen.succeeded() && seen.session_id().as_ref() == Some(&id),
                || {
                    format!(
                        "history sent: {continued}; same id: {}; the run {}",
                        seen.session_id().as_ref() == Some(&id),
                        seen.ending()
                    )
                },
            ),
        );
        report.check(
            Row::Usage,
            name,
            &format!("{what}: token counts say whether earlier runs are in them"),
            counted(&seen, route.first_runs() + runs),
        );
    }
    missing_session(bench, report, route, RESUME, "resume")
}

fn missing_session(
    bench: &Bench,
    report: &mut Report,
    route: Route,
    key: &str,
    what: &str,
) -> Result<(), String> {
    let unknown = "00000000-0000-4000-8000-000000000000";
    for (case, selector, wanted) in [
        (
            "unknown-id",
            json!({"selector": "id", "id": unknown}),
            "session not found",
        ),
        ("nothing", json!({"selector": "last"}), "no session found"),
    ] {
        let ask = Ask::new(route, "go").with(key, selector);
        let seen = bench.one(&format!("{what}-{case}"), Vec::new(), ask)?;
        let clear =
            matches!(&seen.completion, Some(Err(error)) if error.to_string().contains(wanted));
        report.check(
            Row::Sessions,
            route.name(),
            &format!("{what} with {} says \"{wanted}\"", case.replace('-', " ")),
            ensure(clear, || format!("the run {}", seen.ending())),
        );
    }
    Ok(())
}

fn fork(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let world = bench.world("fork", Vec::new())?;
    let first = world.run(Ask::new(Route::Run, "remember KIWI"));
    let id = first.session_id().unwrap_or_default();
    let by_id = json!({"selector": "id", "id": id});
    for (runs, what, selector) in [
        (2, "fork by id", by_id.clone()),
        (3, "fork the last session", json!({"selector": "last"})),
    ] {
        let seen = world.run(Ask::new(Route::Run, "and then").with(FORK, selector));
        let continued = seen
            .requests
            .iter()
            .any(|r| r.has_user_text("KIWI") && r.has_user_text("and then"));
        let labelled = tool_events(&seen, &BTreeSet::new()).count();
        report.check(
            Row::Tools,
            "fork",
            &format!("{what}: messages are not labelled as tools"),
            ensure(labelled == 0, || {
                format!("no tool ran, but {labelled} events came as tools")
            }),
        );
        // Each fork starts from a session with one more run than the fork before it.
        report.check(
            Row::Usage,
            "fork",
            &format!("{what}: token counts say whether earlier runs are in them"),
            counted(&seen, runs),
        );
        let new_id = seen.session_id().is_some_and(|new| new != id);
        report.check(
            Row::Sessions,
            "fork",
            what,
            ensure(continued && new_id && seen.succeeded(), || {
                format!(
                    "history sent: {continued}; new id: {new_id}; the run {}",
                    seen.ending()
                )
            }),
        );
    }
    missing_session(bench, report, Route::Run, FORK, "fork")?;
    let both = Ask::new(Route::Run, "and then").with(FORK, by_id.clone());
    let seen = world.run(both.with(RESUME, by_id.clone()));
    report.check(
        Row::Sessions,
        "fork",
        "a request to resume and fork at once is refused before launch",
        ensure(seen.launched == 0 && !seen.succeeded(), || {
            format!("{} launches; the run {}", seen.launched, seen.ending())
        }),
    );
    Ok(())
}

fn safety(bench: &Bench, report: &mut Report, route: Route) -> Result<(), String> {
    let name = route.name();
    let (made, seen) = write_outside(bench, route, "outside", |_, ask| ask)?;
    report.check(
        Row::SafetyLevel,
        name,
        "by default a command cannot write outside the working folder",
        ensure(!made, || "it wrote there".into()),
    );
    let script = Script::new(
        "write",
        vec![call(Call::WriteFile("in.txt".into())), say("ok")],
    );
    let world = bench.world(&format!("{name}-inside"), vec![script])?;
    let inside = world.run(Ask::new(route, "write"));
    let made = world.place.work.join("in.txt").exists();
    report.check(
        Row::SafetyLevel,
        name,
        "by default a file edit inside the working folder works, and nothing waits for approval",
        ensure(
            made && inside.succeeded() && seen.completion.is_some(),
            || format!("file made: {made}; the run {}", inside.ending()),
        ),
    );
    let unprotected = || Ask::new(route, "write").with(EXTERNAL_SANDBOX, json!(true));
    let refused = bench.one("no-opt-in", Vec::new(), unprotected())?;
    report.check(
        Row::SafetyLevel,
        name,
        "running without protection is refused unless the host opted in",
        ensure(refused.launched == 0 && !refused.succeeded(), || {
            format!(
                "{} launches; the run {}",
                refused.launched,
                refused.ending()
            )
        }),
    );
    let opted_in = BackendOptions {
        allow_external_sandbox: true,
        ..BackendOptions::default()
    };
    let (made, seen) = write_outside(bench, route, "opted-in", |_, ask| {
        ask.options(opted_in).with(EXTERNAL_SANDBOX, json!(true))
    })?;
    report.check(
        Row::SafetyLevel,
        name,
        "a host that opted in can run without protection",
        ensure(made && seen.succeeded(), || {
            format!("file made: {made}; the run {}", seen.ending())
        }),
    );
    Ok(())
}

/// What every run gets without asking.
fn limits(report: &mut Report) {
    let limit = agent_api::DEFAULT_RUN_TIMEOUT;
    report.check(
        Row::Process,
        "all",
        "a run has a time limit when the caller sets none",
        ensure(
            !limit.is_zero() && limit <= Duration::from_secs(24 * 60 * 60),
            || format!("the default is {limit:?}"),
        ),
    );
}

fn mcp(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let world = bench.world("mcp", vec![Script::new("hi", vec![say("ok")])])?;
    if let Err(error) = world.cli(bench.agent.mcp_list_arguments()) {
        return Err(format!("the CLI's own MCP list failed: {error}"));
    }
    let kind = AgentWrapperKind::new(bench.agent.id()).map_err(|error| error.to_string())?;
    let gateway = |allow_mcp_write| {
        let mut gateway = AgentWrapperGateway::new();
        let options = BackendOptions {
            allow_mcp_write,
            ..BackendOptions::default()
        };
        let registered = gateway.register(world.backend(options));
        registered
            .map(|()| gateway)
            .map_err(|error| error.to_string())
    };
    let context = || AgentWrapperMcpCommandContext {
        working_dir: Some(world.place.work.clone()),
        timeout: Some(Duration::from_secs(20)),
        env: world.env(),
    };
    let started = world.place.extra.join("started");
    let program = [
        "-c",
        "echo \"$WORD $1\" > \"$2\"",
        "sh",
        "--env",
        &started.display().to_string(),
    ]
    .map(String::from);
    let add = || AgentWrapperMcpAddRequest {
        name: "added".into(),
        transport: AgentWrapperMcpAddTransport::Stdio {
            command: vec!["/bin/sh".into()],
            args: program.to_vec(),
            env: [("WORD".to_string(), "variable".to_string())].into(),
        },
        context: context(),
    };
    let named = |name: &str| AgentWrapperMcpGetRequest {
        name: name.into(),
        context: context(),
    };
    let list = || AgentWrapperMcpListRequest { context: context() };
    type Output = Result<AgentWrapperMcpCommandOutput, AgentWrapperError>;
    let shows = |output: Output, name: &str, wanted: bool| match output {
        Err(error) => Err(error.to_string()),
        Ok(output) if !output.status.success() => Err(format!("ended with {}", output.status)),
        Ok(output) => ensure(output.stdout.contains(name) == wanted, || {
            format!("the output is {:?}", output.stdout)
        }),
    };
    let done = |output: Output| shows(output, "", true);

    let reader = gateway(false)?;
    let writer = gateway(true)?;
    let mut note = |what: &str, found: Found| report.check(Row::Mcp, "commands", what, found);
    note(
        "list",
        shows(
            bench.block_on(reader.mcp_list(&kind, list())),
            "check",
            true,
        ),
    );
    note(
        "get",
        shows(
            bench.block_on(reader.mcp_get(&kind, named("check"))),
            "check",
            true,
        ),
    );
    let refused = bench.block_on(reader.mcp_add(&kind, add()));
    let added = done(bench.block_on(writer.mcp_add(&kind, add())));
    let added = added.and_then(|()| {
        shows(
            bench.block_on(writer.mcp_list(&kind, list())),
            "added",
            true,
        )
    });
    note("add", added.clone());
    note(
        "add is refused unless the host opted in",
        match (refused, added) {
            (Ok(_), _) => Err("it was accepted".into()),
            (Err(_), Err(_)) => Err("cannot tell: add never works".into()),
            (Err(_), Ok(())) => Ok(()),
        },
    );
    // In another folder than the one it was added in.
    let _ = fs::remove_file(&started);
    let elsewhere = || Ask::new(Route::Run, "hi").folder(&world.place.extra);
    let seen = world.run(elsewhere());
    let words = fs::read_to_string(&started).unwrap_or_default();
    note(
        "a run anywhere starts an added server, with its arguments and variables",
        ensure(seen.succeeded() && words.trim() == "variable --env", || {
            format!("the server wrote {words:?}; the run {}", seen.ending())
        }),
    );
    let web = AgentWrapperMcpAddRequest {
        name: "web".into(),
        transport: AgentWrapperMcpAddTransport::Url {
            url: format!("{}/mcp", world.place.server_url),
            bearer_token_env_var: Some("UAA_CHECK_TOKEN".into()),
        },
        context: context(),
    };
    let web = done(bench.block_on(writer.mcp_add(&kind, web)));
    let seen = world.run(elsewhere().env("UAA_CHECK_TOKEN", "a-token"));
    let signed_in = world.mcp_sign_ins().iter().any(|it| it == "Bearer a-token");
    note(
        "an added address is asked with the token that the run has in the variable",
        web.and(ensure(seen.succeeded() && signed_in, || {
            format!("signed in: {signed_in}; the run {}", seen.ending())
        })),
    );
    let removed = bench.block_on(writer.mcp_remove(
        &kind,
        AgentWrapperMcpRemoveRequest {
            name: "added".into(),
            context: context(),
        },
    ));
    let removed = done(removed).and_then(|()| {
        shows(
            bench.block_on(writer.mcp_list(&kind, list())),
            "added",
            false,
        )
    });
    note("remove", removed);
    Ok(())
}

fn by_name(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let script = Script::new("hi", vec![say("named")]);
    let seen = bench.one(
        "by-name",
        vec![script],
        Ask::new(Route::Run, "hi").by_name(),
    )?;
    // Through the launcher, so it was this scenario's program and no other.
    let own = seen.launched > 0 && seen.requests.len() == 1;
    let good = seen.succeeded() && own && seen.text() == "named";
    report.check(
        Row::SharedApiOnly,
        "all",
        "an agent can be created by naming it",
        ensure(good, || {
            format!(
                "{} launches, {} model requests; the run {}",
                seen.launched,
                seen.requests.len(),
                seen.ending()
            )
        }),
    );
    Ok(())
}
