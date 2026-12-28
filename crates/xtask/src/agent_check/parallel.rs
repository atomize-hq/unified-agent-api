//! Two runs at the same time with the same home. What one of them cleans up at its end must not be in use by the
//! other.
//!
//! Each has a working folder of its own. In the same one, Codex and Claude Code themselves take away the empty
//! files that keep commands from making new settings there, also from another run.
use std::time::Duration;

use serde_json::json;

use super::{
    bench::{Ask, Bench, Gate, Route, SAFETY_LEVEL},
    checks::{ensure, Found},
    report::{Report, Row},
    script::{call, say, Call, Script},
};

/// On Linux a sandbox is made of mounts, and one is gone when its folder is removed from outside. The words are
/// not in the command itself.
const COMPARE: &str = "mounts() { cut -d' ' -f5 /proc/self/mountinfo 2>/dev/null | sort; }; before=$(mounts); \
     cat ../extra/first; after=$(mounts); \
     if [ \"$before\" = \"$after\" ]; then echo mounts-$((40+2))-same; else echo mounts-$((40+2))-gone: \
     $(comm -23 <(echo \"$before\") <(echo \"$after\")); fi";

pub fn all(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut found: Found = Ok(());
    for level in [None, Some("read_only"), Some("workspace_write")] {
        let name = format!("parallel-{}", level.unwrap_or("default"));
        let scripts = vec![
            Script::new(
                "stay",
                vec![
                    call(Call::Shell(COMPARE.into())),
                    call(Call::Shell("echo later-$((40+2))".into())),
                    say("ok"),
                ],
            ),
            Script::new(
                "leave",
                vec![call(Call::Shell("cat ../extra/second".into())), say("ok")],
            ),
        ];
        let world = bench.world(&name, scripts)?;
        let broken = |error: std::io::Error| format!("prepare `{name}`: {error}");
        let other = world.beside(&format!("{name}-beside")).map_err(broken)?;
        let first = Gate::new(world.place.extra.join("first")).map_err(broken)?;
        let second = Gate::new(other.place.extra.join("second")).map_err(broken)?;
        let ask = |prompt: &str| {
            let ask = Ask::new(Route::Run, prompt);
            match level {
                Some(level) => ask.with(SAFETY_LEVEL, json!(level)),
                None => ask,
            }
        };
        // The one that leaves came first, so it saw the folders before any sandbox was there.
        let (left, stayed) = std::thread::scope(|scope| {
            let leaving = scope.spawn(|| other.run(ask("leave")));
            let in_second = second.reached();
            let staying = scope.spawn(|| world.run(ask("stay")));
            let in_first = first.reached();
            drop(in_second);
            let left = leaving.join();
            // For what is cleaned up right after the end.
            std::thread::sleep(Duration::from_millis(500));
            drop(in_first);
            (left, staying.join())
        });
        let (Ok(left), Ok(stayed)) = (left, stayed) else {
            return Err(format!("`{name}` broke"));
        };
        let outputs = stayed.tool_outputs();
        let mounts = outputs.lines().find(|line| line.contains("mounts-42-"));
        let same = mounts.is_some_and(|line| line.contains("mounts-42-same"));
        let later = outputs.contains("later-42");
        let right = same && later && left.succeeded() && stayed.succeeded();
        found = found.and(ensure(right, || {
            format!(
                "{name}: the sandbox of the run that stayed: {}; its next command ran: {later}; it {}; the \
                 other run {}",
                mounts.unwrap_or("its command did not end"),
                stayed.ending(),
                left.ending()
            )
        }));
    }
    report.check(
        Row::Process,
        "all",
        "a run that ends takes nothing from another one with the same home",
        found,
    );
    Ok(())
}
