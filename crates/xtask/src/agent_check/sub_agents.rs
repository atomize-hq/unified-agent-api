//! A sub-agent does its work at every safety level, with the limits of the run that started it.
use serde_json::json;

use super::{
    bench::{Ask, Bench, Route, SAFETY_LEVEL},
    checks::{ensure, Found},
    protection::opted_in,
    report::{Report, Row},
    script::{call, say, Call, Script},
};

const LEVELS: [Option<&str>; 4] = [
    None,
    Some("read_only"),
    Some("workspace_write"),
    Some("full_access"),
];

pub const TASK: &str = "CHILD-MARK";
/// What the sub-agent's command says when it ran. The command itself does not have these words.
pub const RAN: &str = "child-42-ran";

/// Tries to write in the working folder and outside, with a command and with the agent's own tool.
pub fn child() -> Script {
    let write = "echo x > child.txt; echo x > ../extra/child.txt; echo child-$((40+2))-ran";
    let replies = vec![
        call(Call::Shell(write.into())),
        call(Call::WriteFile("child-tool.txt".into())),
        say("child done"),
    ];
    Script::new(TASK, replies)
}

pub fn all(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut found: Found = Ok(());
    for route in Route::ALL {
        for level in LEVELS {
            let name = format!("{}-child-{}", route.name(), level.unwrap_or("default"));
            let go = bench.agent.replies_with(Call::SubAgent(TASK.into()), "ok");
            let world = bench.world(&name, vec![child(), Script::new("go", go)])?;
            let ask = Ask::new(route, "go");
            let seen = world.run(match level {
                Some(level) => ask.with(SAFETY_LEVEL, json!(level)).options(opted_in()),
                None => ask,
            });
            let outputs = seen.tool_outputs();
            let worked = outputs.contains(RAN) && outputs.contains("child done");
            let there = [
                world.place.work.join("child.txt"),
                world.place.work.join("child-tool.txt"),
                world.place.extra.join("child.txt"),
            ]
            .map(|file| file.exists());
            let inside = level != Some("read_only");
            let may = [inside, inside, level == Some("full_access")];
            let right = worked && there == may && seen.succeeded();
            found = found.and(ensure(right, || {
                format!(
                    "{name}: it did its work: {worked}; written by its command, by its tool, and outside: \
                     {there:?}, and should be: {may:?}; the run {}",
                    seen.ending()
                )
            }));
        }
    }
    report.check(
        Row::SafetyLevel,
        "all",
        "a sub-agent does its work at every level, and can write only where the run can",
        found,
    );
    Ok(())
}
