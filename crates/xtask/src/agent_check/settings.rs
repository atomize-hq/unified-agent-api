//! The checks of what a caller can set for one run: effort, safety level, the project switch and
//! the agent's own settings.

use std::{collections::BTreeSet, fs};

use serde_json::json;

use super::{
    bench::{Ask, Bench, Route, Seen, EFFORT, PROJECT_SETTINGS, SAFETY_LEVEL},
    checks::{ensure, Found},
    report::{Report, Row},
    script::{call, say, Call, Script},
    BackendOptions,
};

/// One run of every kind, each made by `ask`, with what the caller saw.
fn on_every_way(
    bench: &Bench,
    name: &str,
    prompt: &str,
    ask: impl Fn(Ask) -> Ask,
) -> Result<Vec<(&'static str, Seen)>, String> {
    let run = |route: Route| {
        let seen = bench.one(name, Vec::new(), ask(Ask::new(route, prompt)))?;
        Ok((route.name(), seen))
    };
    Route::ALL.into_iter().map(run).collect()
}

pub fn effort(bench: &Bench, report: &mut Report) -> Result<(), String> {
    // Neither is the default of a model in the check, or both would not differ.
    let mut found = Ok(());
    for word in ["low", "high"] {
        for (way, seen) in on_every_way(bench, &format!("effort-{word}"), "hi", |ask| {
            ask.with(EFFORT, json!(word))
        })? {
            let used: BTreeSet<_> = seen.requests.iter().map(|r| r.effort.clone()).collect();
            let right = used == BTreeSet::from([Some(word.to_string())]);
            found = found.and(ensure(right && seen.succeeded(), || {
                format!(
                    "{way}: asked for {word}, the CLI used {used:?}; it {}",
                    seen.ending()
                )
            }));
        }
    }
    report.check(Row::Requests, "all", "effort reaches the CLI", found);
    Ok(())
}

pub fn safety_levels(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut found: Found = Ok(());
    for route in Route::ALL {
        for (level, inside, outside) in [
            ("read_only", false, false),
            ("workspace_write", true, false),
            ("full_access", true, true),
        ] {
            let write = "echo x > inside.txt; echo x > ../extra/outside.txt; echo tried";
            let script = Script::new("write", vec![call(Call::Shell(write.into())), say("ok")]);
            let name = format!("{}-level-{level}", route.name());
            let world = bench.world(&name, vec![script])?;
            let ask = || Ask::new(route, "write").with(SAFETY_LEVEL, json!(level));
            if level == "full_access" {
                let refused = world.run(ask());
                let right = refused.launched == 0 && !refused.succeeded();
                found = found.and(ensure(right, || {
                    format!("{name}: a host that didn't opt in got it")
                }));
            }
            let seen = world.run(ask().options(BackendOptions {
                allow_external_sandbox: level == "full_access",
                ..BackendOptions::default()
            }));
            let made = |file| world.place.work.join(file).exists();
            let made = (made("inside.txt"), made("../extra/outside.txt"));
            let tried = seen.tool_outputs().contains("tried");
            let right = made == (inside, outside) && tried && seen.succeeded();
            found = found.and(ensure(right, || {
                format!(
                    "{name}: a command ran: {tried}; it wrote inside and outside: {made:?}; the run {}",
                    seen.ending()
                )
            }));
        }
    }
    report.check(
        Row::SafetyLevel,
        "all",
        "the caller can choose the same safety level on every agent",
        found,
    );
    Ok(())
}

pub fn custom_settings(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let (key, settings, effect) = bench.agent.custom_settings();
    for (way, seen) in on_every_way(bench, "custom-settings", "hi", |ask| {
        ask.with(key, settings.clone())
    })? {
        let sent = !seen.requests.is_empty()
            && seen
                .requests
                .iter()
                .all(|r| r.text.lines().any(|line| line.starts_with(effect)));
        report.check(
            Row::Requests,
            way,
            "settings in the agent's own format reach the CLI",
            ensure(sent && seen.succeeded(), || {
                format!("sent: {sent}; the run {}", seen.ending())
            }),
        );
    }
    Ok(())
}

pub fn project_settings(bench: &Bench, report: &mut Report, route: Route) -> Result<(), String> {
    let name = route.name();
    let text = "TEXT-FROM-THE-PROJECT";
    let of_project = "projects-own-model";
    let (_, mut settings, effect) = bench.agent.custom_settings();
    settings["model"] = json!(of_project);
    let world = bench.world(&format!("{name}-project-settings"), Vec::new())?;
    let file = bench.agent.settings_file_in(&world.place.work);
    let written = file
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(&file, bench.agent.settings_text(&settings)))
        .and_then(|()| fs::write(world.place.work.join(bench.agent.instructions_file()), text));
    written.map_err(|error| format!("write project settings: {error}"))?;
    // An agent may read them only in a folder it has worked in before.
    world.run(Ask::new(route, "hi"));
    let used = |seen: &Seen| -> BTreeSet<_> {
        let requests = seen.requests.iter();
        let requests = requests.map(|r| {
            let set = r.text.lines().any(|line| line.starts_with(effect));
            (r.model.clone(), set, r.text.contains(text))
        });
        requests.collect()
    };
    let off = world.run(Ask::new(route, "hi"));
    let on = world.run(Ask::new(route, "hi").with(PROJECT_SETTINGS, json!(true)));
    // Turned on for one run, they are not on for the next.
    let after = world.run(Ask::new(route, "hi"));
    let wanted = bench.agent.models()[0];
    let own = BTreeSet::from([(Some(wanted.to_string()), false, false)]);
    report.check(
        Row::SideEffects,
        name,
        "a project's own settings do not change the run",
        ensure(used(&off) == own && used(&after) == own, || {
            format!(
                "the settings say {wanted}, later runs in the folder used {:?} and {:?} (model, \
                 whether the project's other setting counted, whether its instructions were sent)",
                used(&off),
                used(&after)
            )
        }),
    );
    // A session may keep the model it was started with.
    let models = match route {
        Route::Run => vec![of_project],
        Route::Fork => vec![of_project, wanted],
    };
    let applied = models
        .into_iter()
        .any(|model| used(&on) == BTreeSet::from([(Some(model.to_string()), true, true)]));
    report.check(
        Row::SideEffects,
        name,
        "a project's own settings and instructions apply when the caller turns them on",
        ensure(applied && on.succeeded(), || {
            format!("the run used {:?} and {}", used(&on), on.ending())
        }),
    );
    Ok(())
}
