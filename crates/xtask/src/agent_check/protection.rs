//! The checks of what a caller may change about a run's protection: a run without a sandbox, and hooks that
//! answer permission questions.
use std::{fs, io, os::unix::fs::symlink, path::PathBuf};

use agent_api::{AgentWrapperErrorReason, AgentWrapperEventKind};
use serde_json::json;

use super::{
    bench::{Ask, Bench, Route, Seen, World, APPROVAL_HOOKS, SAFETY_LEVEL, SANDBOX_UNAVAILABLE},
    checks::{ensure, Found},
    report::{Report, Row},
    script::{call, say, Call, Script},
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

/// Without `bwrap` neither agent can start its sandbox on Linux.
pub fn sandbox_unavailable(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut found: Found = ensure(cfg!(target_os = "linux"), || {
        "only on Linux does this check know how to keep a sandbox from starting".into()
    });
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
    let world = bench.world("sandbox-works", Vec::new())?;
    let ask = Ask::new(Route::Run, "hi").with(SANDBOX_UNAVAILABLE, json!("run_without_sandbox"));
    let seen = world.run(ask.options(opted_in()));
    found = found.and(ensure(
        seen.succeeded() && !warned(&seen, SANDBOX_UNAVAILABLE),
        || format!("a run with a working sandbox lost it; it {}", seen.ending()),
    ));
    report.check(
        Row::SafetyLevel,
        "all",
        "a sandbox that cannot start stops the run, unless caller and host chose to do without",
        found,
    );
    Ok(())
}

/// A program that leaves a file and, as a hook, says yes. Both agents read the same answer.
pub fn yes(mark: &PathBuf) -> String {
    let yes = json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest",
                     "decision": {"behavior": "allow"}}});
    format!("echo ran > '{}'; echo '{yes}'", mark.display())
}

pub fn approval_hooks(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let (what, done) = bench.agent.needs_approval();
    let mut found: Found = Ok(());
    for route in Route::ALL {
        for level in ["read_only", "workspace_write"] {
            let name = format!("{}-approval-hook-{level}", route.name());
            let script = Script::new("go", vec![call(what.clone()), say("ok")]);
            let world = bench.world(&name, vec![script])?;
            let mark = |name: &str| world.place.extra.join(name);
            let ordinary = format!("echo ran > '{}'", mark("ordinary").display());
            let hooks = [
                ("PermissionRequest", yes(&mark("approval"))),
                ("SessionStart", ordinary),
            ];
            let source = world.source(route)?;
            bench.agent.save_hooks(&world, &hooks)?;
            let run = |ask: Ask| {
                let _ = fs::remove_file(mark("approval"));
                let _ = fs::remove_file(mark("ordinary"));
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
            let allowed = || ask().with(APPROVAL_HOOKS, json!(true));
            let (seen, ..) = run(allowed());
            found = found.and(ensure(seen.launched == 0 && !seen.succeeded(), || {
                format!("{name}: a host that didn't opt in got approval hooks")
            }));
            // `read_only` can also take away what the hook would allow.
            let (seen, ran, answered, ordinary) = run(allowed().options(opted_in()));
            let warned = warned(&seen, APPROVAL_HOOKS);
            let right =
                (answered || level == "read_only") && ordinary && warned && seen.succeeded();
            found = found.and(ensure(right, || {
                format!(
                    "{name}, asked for: the approval hook ran: {ran}, and it was done: {answered}; the ordinary \
                     one ran: {ordinary}; warned first, and once: {warned}; the run {}",
                    seen.ending()
                )
            }));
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
