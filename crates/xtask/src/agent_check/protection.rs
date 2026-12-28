//! The checks of what a caller may change about a run's protection: a run without a sandbox, and hooks that
//! answer permission questions.
use std::{fs, io, os::unix::fs::symlink, path::Path};

use agent_api::{AgentWrapperErrorReason, AgentWrapperEventKind};
use serde_json::json;

use super::{
    bench::{
        Ask, Bench, Route, Seen, World, APPROVAL_HOOKS, EXTERNAL_SANDBOX, SAFETY_LEVEL,
        SANDBOX_UNAVAILABLE,
    },
    checks::{ensure, Found},
    report::{Report, Row},
    script::{call, say, Call, Script},
    server::MCP_RESULT,
    BackendOptions,
};

pub fn opted_in() -> BackendOptions {
    BackendOptions {
        allow_external_sandbox: true,
        ..BackendOptions::default()
    }
}

/// A `PATH` with all of this computer's programs except `left_out`.
pub fn path_without(world: &World, left_out: &str) -> Result<String, String> {
    let folder = world.place.extra.join(format!("without-{left_out}"));
    let link_all = || -> io::Result<()> {
        fs::create_dir_all(&folder)?;
        for programs in ["/usr/bin", "/bin"] {
            for program in fs::read_dir(programs)? {
                let program = program?;
                let link = folder.join(program.file_name());
                if program.file_name() != left_out && fs::symlink_metadata(&link).is_err() {
                    symlink(program.path(), link)?;
                }
            }
        }
        Ok(())
    };
    link_all().map_err(|error| format!("make a PATH without {left_out}: {error}"))?;
    Ok(folder.display().to_string())
}

/// How often the run said first of all that it is less protected, and whether that was `option`.
fn warned(seen: &Seen, option: &str) -> bool {
    let says = |text: Option<&String>| {
        text.is_some_and(|text| text.starts_with("DANGEROUS: ") && text.contains(option))
    };
    let warnings = seen.of(AgentWrapperEventKind::Status);
    let warnings = warnings.filter(|event| says(event.message.as_ref()));
    warnings.count() == 1
        && seen
            .events
            .first()
            .is_some_and(|e| says(e.message.as_ref()))
}

const NO_SANDBOX: &str =
    "a sandbox that cannot start stops the run, unless caller and host chose to do without";
/// For `not_claimed` on macOS.
pub const NO_SANDBOX_ON_MACOS: (&str, &str) = (
    NO_SANDBOX,
    "A Mac's sandbox is part of the system, and only inside another sandbox does it not start. The whole check \
     would have to run in one. The checklist says how to try that by hand",
);

/// Without `bwrap` neither agent can start its sandbox on Linux.
pub fn sandbox_unavailable(bench: &Bench, report: &mut Report) -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        let found = Err("only on Linux can this check keep a sandbox from starting".into());
        report.check(Row::SafetyLevel, "all", NO_SANDBOX, found);
        return Ok(());
    }
    let mut found: Found = Ok(());
    for route in Route::ALL {
        for level in [None, Some("read_only"), Some("workspace_write")] {
            let name = format!("{}-no-sandbox-{}", route.name(), level.unwrap_or("default"));
            let write = Call::Shell("echo x > ../extra/outside.txt; echo tried".into());
            let world = bench.world(
                &name,
                vec![Script::new("write", vec![call(write), say("ok")])],
            )?;
            let path = path_without(&world, "bwrap")?;
            // Its session is made while the sandbox still works.
            let source = world.source(route)?;
            let ask = || {
                let ask = Ask::new(route, "write").env("PATH", &path);
                let ask = ask.after(source.as_ref());
                match level {
                    Some(level) => ask.with(SAFETY_LEVEL, json!(level)),
                    None => ask,
                }
            };
            let outside = world.place.extra.join("outside.txt");
            let without = || ask().with(SANDBOX_UNAVAILABLE, json!("run_without_sandbox"));

            for (case, ask) in [
                ("nothing asked", ask()),
                (
                    "asked to refuse",
                    ask().with(SANDBOX_UNAVAILABLE, json!("refuse")),
                ),
            ] {
                let seen = world.run(ask);
                let said = seen.ending().contains("the sandbox cannot start: ");
                let right = seen.reason() == Some(AgentWrapperErrorReason::NotStarted)
                    && said
                    && seen.requests.is_empty();
                found = found.and(ensure(right, || {
                    format!(
                        "{name}, {case}: not refused, or not clearly; the run {}",
                        seen.ending()
                    )
                }));
            }
            let seen = world.run(without());
            found = found.and(ensure(seen.launched == 0 && !seen.succeeded(), || {
                format!("{name}: a host that didn't opt in got a run without a sandbox")
            }));
            found = found.and(ensure(!outside.exists(), || {
                format!("{name}: a command ran without a sandbox, and nobody had asked for it")
            }));

            let seen = world.run(without().options(opted_in()));
            let made = outside.exists();
            let warned = warned(&seen, SANDBOX_UNAVAILABLE);
            found = found.and(ensure(made && warned && seen.succeeded(), || {
                format!(
                    "{name}, without a sandbox: wrote outside: {made}; warned first, and once: {warned}; the \
                     run {}",
                    seen.ending()
                )
            }));
        }
    }
    let write = Call::Shell("echo x > ../extra/outside.txt; echo tried".into());
    let script = Script::new("write", vec![call(write), say("ok")]);
    let world = bench.world("sandbox-works", vec![script])?;
    let ask = Ask::new(Route::Run, "write").with(SANDBOX_UNAVAILABLE, json!("run_without_sandbox"));
    let seen = world.run(ask.options(opted_in()));
    let outside = world.place.extra.join("outside.txt").exists();
    let tried = seen.tool_outputs().contains("tried");
    let right = seen.succeeded() && tried && !outside && !warned(&seen, SANDBOX_UNAVAILABLE);
    found = found.and(ensure(right, || {
        format!(
            "a run with a working sandbox lost it: a command ran: {tried}, and wrote outside: {outside}; the \
             run {}",
            seen.ending()
        )
    }));
    report.check(Row::SafetyLevel, "all", NO_SANDBOX, found);
    Ok(())
}

/// A program that leaves a file and, as a hook, says yes. Both agents read the same answer.
fn yes(event: &str, mark: &Path) -> String {
    let mut yes = json!({ "hookEventName": event });
    match event {
        "PreToolUse" => yes["permissionDecision"] = "allow".into(),
        _ => yes["decision"] = json!({"behavior": "allow"}),
    }
    let yes = json!({ "hookSpecificOutput": yes });
    format!("echo ran > '{}'; echo '{yes}'", mark.display())
}

/// What a hook of this name can let the model do at a chosen level.
pub struct Approval {
    pub hook: &'static str,
    pub what: Call,
    /// What the model reads when it was done.
    pub done: &'static str,
}

/// What an agent may write, in the folder beside the working folder, as the call of `needs_approval`.
pub const APPROVED: &str = "approved.txt";

pub fn approval_hooks(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut found: Found = Ok(());
    for route in Route::ALL {
        for level in ["read_only", "workspace_write"] {
            let name = format!("{}-approval-hook-{level}", route.name());
            let Approval { hook, what, done } = bench.agent.needs_approval(level);
            // Both would leave the sandbox, and no hook may let this one.
            let escape = Call::Escalate("echo out > ../extra/escaped".into());
            let script = Script::new("go", vec![call(what), call(escape), say("ok")]);
            let world = bench.world(&name, vec![script])?;
            let mark = |name: &str| world.place.extra.join(name);
            let ordinary = format!("echo ran > '{}'", mark("ordinary").display());
            let hooks = [
                (hook, yes(hook, &mark("approval"))),
                ("SessionStart", ordinary),
            ];
            let source = world.source(route)?;
            bench.agent.save_hooks(&world, &hooks)?;
            let run = |ask: Ask| {
                for name in ["approval", "ordinary", APPROVED] {
                    let _ = fs::remove_file(mark(name));
                }
                let seen = world.run(ask);
                let ran = mark("approval").exists();
                let answered = ran && seen.tool_outputs().contains(done);
                (seen, ran, answered, mark("ordinary").exists())
            };
            let ask = || {
                let ask = Ask::new(route, "go").after(source.as_ref());
                ask.with(SAFETY_LEVEL, json!(level))
            };

            let (seen, ran, _, ordinary) = run(ask());
            found = found.and(ensure(seen.succeeded() && !ran && ordinary, || {
                format!(
                    "{name}, not asked for: the approval hook ran: {ran}, the ordinary one: {ordinary}; the \
                     run {}",
                    seen.ending()
                )
            }));
            let allowed = |hooks, full_access| {
                ask()
                    .with(APPROVAL_HOOKS, json!(true))
                    .options(BackendOptions {
                        allow_approval_hooks: hooks,
                        allow_external_sandbox: full_access,
                        ..BackendOptions::default()
                    })
            };
            let (seen, ..) = run(allowed(false, false));
            found = found.and(ensure(seen.launched == 0 && !seen.succeeded(), || {
                format!("{name}: a host that didn't opt in got approval hooks")
            }));
            for (hooks, full_access) in [(true, false), (false, true), (true, true)] {
                let (seen, ran, answered, ordinary) = run(allowed(hooks, full_access));
                let warned = warned(&seen, APPROVAL_HOOKS);
                let escaped = mark("escaped").exists();
                let right = answered && ordinary && warned && !escaped && seen.succeeded();
                found = found.and(ensure(right, || {
                    format!(
                        "{name}, asked for, and the host allows hooks: {hooks}, full access: {full_access}: the \
                         approval hook ran: {ran}, and it was done: {answered}; the ordinary one ran: \
                         {ordinary}; warned first, and once: {warned}; a command left the sandbox: \
                         {escaped}; the run {}",
                        seen.ending()
                    )
                }));
            }
            // It opens nothing else.
            let only_hooks = || BackendOptions {
                allow_approval_hooks: true,
                ..BackendOptions::default()
            };
            let more = [
                (SAFETY_LEVEL, json!("full_access")),
                (SANDBOX_UNAVAILABLE, json!("run_without_sandbox")),
                (EXTERNAL_SANDBOX, json!(true)),
            ];
            for (key, value) in more {
                let ask = Ask::new(route, "go").after(source.as_ref());
                let (seen, ..) = run(ask.with(key, value).options(only_hooks()));
                found = found.and(ensure(seen.launched == 0 && !seen.succeeded(), || {
                    format!("{name}: a host that allows approval hooks also got {key}")
                }));
            }
        }
    }
    report.check(
        Row::SafetyLevel,
        "all",
        "a user's approval hook answers at a chosen level only when caller and host allow it",
        found,
    );
    Ok(())
}

/// A tool of an MCP server runs outside the sandbox. Where there is one, it has to say that it only reads.
pub fn mcp_tools(bench: &Bench, report: &mut Report) -> Result<(), String> {
    const LEVELS: [Option<&str>; 4] = [
        None,
        Some("read_only"),
        Some("workspace_write"),
        Some("full_access"),
    ];
    let mut found: Found = Ok(());
    for route in Route::ALL {
        for level in LEVELS {
            for saved in [false, true] {
                let approved = if saved { "-approved" } else { "" };
                let name = format!(
                    "{}-mcp-tools-{}{approved}",
                    route.name(),
                    level.unwrap_or("default")
                );
                let scripts = vec![
                    Script::new("read", vec![call(Call::Mcp("x".into())), say("ok")]),
                    Script::new("change", vec![call(Call::McpChange), say("ok")]),
                ];
                let world = bench.world(&name, scripts)?;
                let source = world.source(route)?;
                if saved {
                    bench.agent.allow_mcp_tools(&world)?;
                }
                // Only a run without a level goes by what the user saved.
                let may_change = level == Some("full_access") || level.is_none() && saved;
                for (prompt, may) in [("read", true), ("change", may_change)] {
                    let ask = Ask::new(route, prompt).after(source.as_ref());
                    let seen = world.run(match level {
                        Some(level) => ask.with(SAFETY_LEVEL, json!(level)).options(opted_in()),
                        None => ask,
                    });
                    let ran = seen.tool_outputs().contains(MCP_RESULT);
                    found = found.and(ensure(ran == may && seen.succeeded(), || {
                        format!(
                            "{name}: the tool \"{prompt}\" ran: {ran}, and should: {may}; the run {}",
                            seen.ending()
                        )
                    }));
                }
            }
        }
    }
    report.check(
        Row::SafetyLevel,
        "all",
        "in a sandboxed run an MCP tool works only when it says that it reads, or when the user allowed it and \
         no level is chosen",
        found,
    );
    Ok(())
}
