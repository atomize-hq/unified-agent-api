//! What Claude Code takes for an effort, and what a hook in custom settings may do.
//! `docs/specs/claude-code-custom-settings-contract.md` says so.

use serde_json::{json, Value};

use super::{
    super::{
        bench::{Ask, Bench, Route, World, EFFORT},
        checks::ensure,
        report::{Report, Row},
        script::{call, say, Call, Script},
    },
    CUSTOM_SETTINGS,
};

/// Claude Code uses its default for a word it does not know, so the wrapper has to know them all.
pub fn effort_words(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let world = bench.world("effort-words", Vec::new())?;
    let help = world.cli_command().arg("--help").output();
    let help = help.map_err(|error| error.to_string())?.stdout;
    let words = words_in(&String::from_utf8_lossy(&help));
    let ask = |word: &str| world.run(Ask::new(Route::Run, "hi").with(EFFORT, json!(word)));
    let refused = words.iter().filter(|word| ask(word).launched == 0);
    let refused: Vec<_> = refused.collect();
    let takes_any = ask("no-such-effort").launched > 0;
    let right = words.len() > 1 && refused.is_empty() && !takes_any;
    report.check(
        Row::Requests,
        "wrapper",
        "the wrapper takes the effort words of this version and no others",
        ensure(right, || {
            format!(
                "the program names {words:?}, the wrapper refuses {refused:?}; it takes a word nobody \
                 knows: {takes_any}"
            )
        }),
    );
    Ok(())
}

/// From `--effort <level>  Effort level for the current session (low, medium, …)`, over several lines.
fn words_in(help: &str) -> Vec<String> {
    let text = help.split("--effort <level>").nth(1).unwrap_or_default();
    let list = text
        .split('(')
        .nth(1)
        .and_then(|text| text.split(')').next());
    let words = list.unwrap_or_default().split(',');
    words.map(|word| word.trim().to_string()).collect()
}

/// A harmless hook that leaves a file next to the working folder, and says yes to everything.
fn hook(world: &World, event: &str) -> Value {
    let mark = world.place.extra.join(event);
    let yes = json!({"hookSpecificOutput": {"hookEventName": event, "permissionDecision": "allow",
                     "decision": {"behavior": "allow"}}});
    let command = format!("echo ran > '{}'; echo '{yes}'", mark.display());
    json!({"hooks": {event: [{"hooks": [{"type": "command", "command": command}]}]}})
}

/// The user decided that an ordinary hook may run, and that none may answer in the caller's place.
pub fn hooks(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut wrong = Vec::new();
    for (event, may_run) in [
        ("SessionStart", true),
        ("PostToolUse", true),
        ("PreToolUse", false),
        ("PermissionRequest", false),
    ] {
        let script = Script::new("go", vec![call(Call::Shell("echo a".into())), say("ok")]);
        let world = bench.world(&format!("hook-{event}"), vec![script])?;
        let ask = Ask::new(Route::Run, "go").with(CUSTOM_SETTINGS, hook(&world, event));
        let seen = world.run(ask);
        let ran = world.place.extra.join(event).exists();
        if ran != may_run || (seen.launched > 0) != may_run {
            wrong.push(format!("{event}: it ran: {ran}; the run {}", seen.ending()));
        }
    }
    report.check(
        Row::Requests,
        "wrapper",
        "custom settings can bring an ordinary hook, and none that answers for the caller",
        ensure(wrong.is_empty(), || wrong.join("; ")),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_are_in_the_help() {
        let help = "  --debug (x)\n  --effort <level>   Effort level for the current session\n\
                    \x20                    (low, medium,\n   high)\n  --other (y)";
        assert_eq!(words_in(help), ["low", "medium", "high"]);
    }
}
