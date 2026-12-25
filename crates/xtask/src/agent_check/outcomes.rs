//! Checks of what a run shows and how it ends: events, tools, text, result, errors, usage, process.

use std::{collections::BTreeSet, time::Duration};

use agent_api::{
    AgentWrapperErrorReason as Reason, AgentWrapperEvent, AgentWrapperEventKind as Kind,
    AgentWrapperUsageScope,
};
use serde_json::{json, Value};

use super::{
    bench::{event_text, Ask, Bench, Interrupt, Route, Seen, When, UNKNOWN_NAME},
    checks::{ensure, Found},
    report::{Report, Row},
    script::{
        call, say, Call, Failure, Reply, Script, Turn, CACHED_TOKENS, INPUT_TOKENS, OUTPUT_TOKENS,
        REASONING_TOKENS, WRITTEN,
    },
    server::MCP_RESULT,
};

const ANSWER: &str = "The answer is ANSWER-MARK.";
const THOUGHT: &str = "Thinking about THOUGHT-MARK first.";
/// The shared API allows 64 KiB of text and 64 KiB of data in one event.
const LARGEST_EVENT: usize = 140_000;

/// Returns the item kinds of an ordinary answer. No tool ran, so none of them is a tool.
fn text(bench: &Bench, report: &mut Report, route: Route) -> Result<BTreeSet<String>, String> {
    let name = route.name();
    let turn = Turn {
        think: Some(THOUGHT.into()),
        say: Some(ANSWER.into()),
        ..Turn::default()
    };
    let scripts = vec![Script::new("answer", vec![Reply::Turn(turn)])];
    let seen = bench.one("answer", scripts, Ask::new(route, "answer"))?;
    let text = seen.text();
    let times = text.matches("ANSWER-MARK").count();
    report.check(
        Row::Text,
        name,
        "the final answer appears once",
        ensure(times == 1, || {
            format!("it appears {times} times in {text:?}")
        }),
    );
    let final_text = seen.final_text();
    report.check(
        Row::Text,
        name,
        "the completion holds the final answer",
        ensure(final_text == Some(ANSWER), || {
            format!("it holds {final_text:?}")
        }),
    );
    let thoughts = seen.joined(Kind::Reasoning);
    let mixed = text.contains("THOUGHT-MARK");
    report.check(
        Row::Text,
        name,
        "reasoning is not in the answer text",
        ensure(!mixed, || format!("the answer text is {text:?}")),
    );
    report.check(
        Row::Events,
        name,
        "reasoning reaches the caller",
        ensure(thoughts.matches("THOUGHT-MARK").count() == 1, || {
            format!("the reasoning events say {thoughts:?}, and it belongs there once")
        }),
    );
    report.check(
        Row::Result,
        name,
        "a run that answers is a success",
        ensure(seen.succeeded(), || format!("the run {}", seen.ending())),
    );
    report.check(
        Row::Result,
        name,
        "the completion comes after the last event",
        ensure(seen.late == 0, || {
            format!("{} events came later", seen.late)
        }),
    );
    report.check(
        Row::Usage,
        name,
        "token counts reach the caller",
        counted(&seen, route.first_runs()),
    );
    let kinds: BTreeSet<_> = tool_events(&seen, &BTreeSet::new())
        .map(|event| tool(event, "kind").to_string())
        .collect();
    report.check(
        Row::Tools,
        name,
        "messages are not labelled as tools",
        ensure(kinds.is_empty(), || {
            let kinds: Vec<_> = kinds.iter().map(String::as_str).collect();
            format!("no tool ran, but these came as tools: {}", kinds.join(", "))
        }),
    );

    let long = "long answer ".repeat(20_000);
    let scripts = vec![Script::new("explain", vec![say(&long)])];
    let seen = bench.one("long-answer", scripts, Ask::new(route, "explain"))?;
    let largest = seen
        .events
        .iter()
        .map(|event| event_text(event).len())
        .max();
    report.check(
        Row::Text,
        name,
        "a very long answer comes in events of limited size",
        ensure(
            seen.succeeded() && largest.is_some_and(|size| size < LARGEST_EVENT),
            || {
                format!(
                    "largest event: {largest:?} bytes; the run {}",
                    seen.ending()
                )
            },
        ),
    );

    // Text before a tool call is not the final answer.
    let first = Turn {
        say: Some("Looking first.".into()),
        calls: vec![Call::Shell("true".into())],
        ..Turn::default()
    };
    let scripts = vec![Script::new("look", vec![Reply::Turn(first), say(ANSWER)])];
    let seen = bench.one("two-messages", scripts, Ask::new(route, "look"))?;
    let final_text = seen.final_text();
    report.check(
        Row::Text,
        name,
        "with two messages, the completion holds the last",
        ensure(final_text == Some(ANSWER), || {
            format!("it holds {final_text:?}")
        }),
    );
    Ok(kinds)
}

/// Looks at the counts of a run that is number `runs` of its session, when the model answered each of
/// them once. An agent that only knows its whole session has to say so.
pub fn counted(seen: &Seen, runs: u64) -> Found {
    let Some(usage) = seen.usage() else {
        return Err(format!("missing: the run {}", seen.ending()));
    };
    let times = match usage.covers {
        AgentWrapperUsageScope::Run => 1,
        AgentWrapperUsageScope::Session => runs,
    };
    let counts = [
        (usage.input_tokens, INPUT_TOKENS),
        (usage.cached_input_tokens, CACHED_TOKENS),
        (usage.output_tokens, OUTPUT_TOKENS),
        (usage.reasoning_output_tokens, REASONING_TOKENS),
    ];
    let right = counts.iter().all(|(got, once)| *got == once * times);
    ensure(right, || {
        format!("run {runs} of the session was given {usage:?}")
    })
}

fn tool<'a>(event: &'a AgentWrapperEvent, key: &str) -> &'a Value {
    static NONE: Value = Value::Null;
    event.data.as_ref().map_or(&NONE, |data| &data["tool"][key])
}

pub fn tool_events<'a>(
    seen: &'a Seen,
    message_kinds: &'a BTreeSet<String>,
) -> impl Iterator<Item = &'a AgentWrapperEvent> {
    seen.events.iter().filter(move |event| {
        matches!(event.kind, Kind::ToolCall | Kind::ToolResult)
            && !message_kinds.contains(&tool(event, "kind").to_string())
    })
}

const CONTENTS: &str = "agent_api.tools.contents.v1";

struct ToolCase {
    name: &'static str,
    call: Call,
    /// Text of the call.
    input: &'static str,
    /// Text the tool gives back or writes, when the check can know it.
    result: Option<&'static str>,
}

fn tool_cases() -> [ToolCase; 6] {
    let case = |name, call, input, result| ToolCase {
        name,
        call,
        input,
        result,
    };
    let text = String::from;
    [
        // The result is computed, so that it cannot be mistaken for the input.
        case(
            "shell",
            Call::Shell(text("echo out$((40+2))mark")),
            "40+2",
            Some("out42mark"),
        ),
        case(
            "file edit",
            Call::WriteFile(text("edited.txt")),
            "edited.txt",
            Some(WRITTEN),
        ),
        case(
            "web search",
            Call::WebSearch(text("QUERY-MARK")),
            "QUERY-MARK",
            None,
        ),
        case(
            "to-do list",
            Call::ToDo(text("STEP-MARK")),
            "STEP-MARK",
            None,
        ),
        case(
            "sub-agent",
            Call::SubAgent(text("CHILD-MARK")),
            "CHILD-MARK",
            Some("child done"),
        ),
        case(
            "MCP tool",
            Call::Mcp(text("MCP-INPUT-MARK")),
            "MCP-INPUT-MARK",
            Some(MCP_RESULT),
        ),
    ]
}

pub fn tools(bench: &Bench, report: &mut Report, route: Route) -> Result<(), String> {
    let name = route.name();
    let message_kinds = &text(bench, report, route)?;
    for case in tool_cases() {
        let replies = match case.call {
            // A provider runs its own search within one reply, so the answer comes with it.
            Call::WebSearch(_) => vec![Reply::Turn(Turn {
                calls: vec![case.call],
                say: Some(ANSWER.into()),
                ..Turn::default()
            })],
            // What a sub-agent answers comes with a later call that waits for it.
            Call::SubAgent(_) => vec![
                call(case.call),
                call(Call::WaitForSubAgent(String::new())),
                say(ANSWER),
            ],
            _ => vec![call(case.call), say(ANSWER)],
        };
        // The child's task is longer than the prompt's, so that no reply is meant for both.
        let scripts = vec![
            Script::new("CHILD-MARK", vec![say("child done")]),
            Script::new("use the tool", replies),
        ];
        let world = bench.world(&format!("{name}-{}", case.name.replace(' ', "-")), scripts)?;
        let seen = world.run(Ask::new(route, "use the tool"));
        let what = |rest: &str| format!("{}: {rest}", case.name);

        if case.name != "web search" && seen.tool_outputs().is_empty() {
            return Err(format!(
                "the {} scenario did not run on the {name} route: {}",
                case.name,
                seen.ending()
            ));
        }
        let lost = seen.errors().next().map(str::to_string);
        report.check(
            Row::Events,
            name,
            &what("every event is read"),
            lost.clone()
                .map_or(Ok(()), |error| Err(format!("error event \"{error}\""))),
        );
        report.check(
            Row::Result,
            name,
            &what("a run that lost events is no plain success"),
            ensure(lost.is_none() || !seen.succeeded(), || {
                "it ended as an ordinary success".into()
            }),
        );
        let all: Vec<_> = tool_events(&seen, message_kinds).collect();
        report.check(
            Row::Events,
            name,
            &what("the caller can see it"),
            ensure(!all.is_empty(), || "no event shows it".into()),
        );
        let named = !all.is_empty()
            && all.iter().all(|event| {
                tool(event, "tool_name")
                    .as_str()
                    .is_some_and(|n| !n.is_empty())
            });
        report.check(
            Row::Tools,
            name,
            &what("name"),
            present(&all, named, "no name"),
        );
        let given = seen.everything();
        let mut contents = vec![case.input];
        contents.extend(case.result);
        contents.retain(|text| given.contains(text));
        report.check(
            Row::Tools,
            name,
            &what("an ordinary run does not give its input or result"),
            if !contents.is_empty() {
                Err(format!("the caller was given {contents:?}"))
            } else {
                ensure(!all.is_empty(), || {
                    "cannot tell: no tool event at all".into()
                })
            },
        );
        let ask = Ask::new(route, "use the tool").with(CONTENTS, json!(true));
        let told = world.run(ask);
        let holds = |kind: Kind, field: &str, wanted: &str| {
            let mut texts = told.of(kind).map(|event| &tool(event, field)["text"]);
            let found = texts.any(|text| text.as_str().is_some_and(|text| text.contains(wanted)));
            ensure(found, || {
                format!("no {field} has {wanted:?}; {}", told.ending())
            })
        };
        report.check(
            Row::Tools,
            name,
            &what("with contents on: input"),
            holds(Kind::ToolCall, "input", case.input),
        );
        if let Some(result) = case.result {
            report.check(
                Row::Tools,
                name,
                &what("with contents on: result"),
                holds(Kind::ToolResult, "output", result),
            );
        }
        report.check(
            Row::Tools,
            name,
            &what("call and result paired by id"),
            present(&all, paired(&all), "a call without a result, or no id"),
        );
    }
    Ok(())
}

/// Unlike the tools above, these are types nobody has seen yet.
pub fn unknown_events(bench: &Bench, report: &mut Report) -> Result<(), String> {
    for unknown in bench.agent.unknown_events() {
        let name = unknown.route.name();
        let replies = vec![call(Call::Shell("echo hi".into())), say(ANSWER)];
        let world = bench.world(
            &format!("{name}-unknown-{}", unknown.what),
            vec![Script::new("go", replies)],
        )?;
        let kept = |seen: &Seen| seen.of(Kind::Unknown).count();
        let usual = kept(&world.run(Ask::new(unknown.route, "go")));
        world.add_unknown(unknown)?;
        let seen = world.run(Ask::new(unknown.route, "go"));
        if !world.unknown_was_added() {
            return Err(format!("no unknown {} was added on {name}", unknown.what));
        }
        let what = |rest: &str| format!("unknown {}: {rest}", unknown.what);
        let shown = kept(&seen) > usual || seen.everything().contains(UNKNOWN_NAME);
        let error = seen.errors().next();
        report.check(
            Row::Events,
            name,
            &what("the caller sees it as unknown, not as an error"),
            match error {
                Some(error) => Err(format!("error event \"{error}\"")),
                None => ensure(shown, || "it was dropped without a word".into()),
            },
        );
        let answer = (seen.text().matches(ANSWER).count(), seen.final_text());
        report.check(
            Row::Events,
            name,
            &what("the rest of the run is still read"),
            ensure(answer == (1, Some(ANSWER)), || {
                format!("answer in the events and in the completion: {answer:?}")
            }),
        );
        report.check(
            Row::Events,
            name,
            &what("the run does not fail because of it"),
            ensure(seen.succeeded(), || format!("the run {}", seen.ending())),
        );
    }
    Ok(())
}

fn present(events: &[&AgentWrapperEvent], good: bool, why: &str) -> Found {
    if events.is_empty() {
        return Err("no tool event at all".into());
    }
    ensure(good, || why.to_string())
}

fn paired(events: &[&AgentWrapperEvent]) -> bool {
    let ids = |kind: Kind| -> BTreeSet<&str> {
        let events = events.iter().filter(|event| event.kind == kind);
        events
            .filter_map(|event| {
                let used = tool(event, "tool_use_id").as_str();
                used.or_else(|| tool(event, "backend_item_id").as_str())
            })
            .collect()
    };
    let calls = ids(Kind::ToolCall);
    !calls.is_empty() && calls == ids(Kind::ToolResult)
}

pub fn failed_command(bench: &Bench, report: &mut Report, route: Route) -> Result<(), String> {
    let name = route.name();
    let script = Script::new(
        "fail",
        vec![call(Call::Shell("exit 3".into())), say(ANSWER)],
    );
    let seen = bench.one("failed-command", vec![script], Ask::new(route, "fail"))?;
    let results: Vec<_> = seen
        .of(Kind::ToolResult)
        .filter(|event| {
            tool(event, "kind")
                .as_str()
                .is_some_and(|kind| kind.starts_with("command"))
        })
        .collect();
    let codes: Vec<_> = results
        .iter()
        .map(|event| tool(event, "exit_code"))
        .collect();
    let words: Vec<_> = results.iter().map(|event| tool(event, "status")).collect();
    report.check(
        Row::Tools,
        name,
        "a command that exits with 3 says so",
        ensure(codes == [&json!(3)], || {
            format!("exit codes {}, status {}", json!(codes), json!(words))
        }),
    );
    report.check(
        Row::Tools,
        name,
        "a command that fails has another status than one that works",
        ensure(words != [&json!("completed")], || {
            format!("status {}", json!(words))
        }),
    );
    report.check(
        Row::Result,
        name,
        "a failed command alone does not fail the run",
        ensure(seen.succeeded(), || format!("the run {}", seen.ending())),
    );
    Ok(())
}

/// The CLI has said everything long before this caller looks. More events than any queue holds.
pub fn slow_caller(bench: &Bench, report: &mut Report, route: Route) -> Result<(), String> {
    let name = route.name();
    let queries: Vec<_> = (0..90).map(|at| format!("QUERY-{at}-MARK")).collect();
    let turn = Turn {
        calls: queries.iter().cloned().map(Call::WebSearch).collect(),
        say: Some(ANSWER.into()),
        ..Turn::default()
    };
    let scripts = vec![Script::new("look", vec![Reply::Turn(turn)])];
    let ask = Ask::new(route, "look")
        .with(CONTENTS, json!(true))
        .read_after(Duration::from_secs(4));
    let seen = bench.one("slow-caller", scripts, ask)?;
    let done: Vec<_> = seen
        .of(Kind::ToolResult)
        .map(|event| tool(event, "tool_use_id"))
        .collect();
    let asked: Vec<_> = seen.of(Kind::ToolCall).collect();
    let all = [asked.len(), done.len()] == [queries.len(); 2]
        && queries
            .iter()
            .zip(asked.iter().zip(&done))
            .all(|(query, (event, done))| {
                let input = tool(event, "input")["text"].as_str();
                input.is_some_and(|input| input.contains(query))
                    && tool(event, "tool_use_id") == *done
            });
    let answers = seen.text().matches(ANSWER).count();
    report.check(
        Row::Events,
        name,
        "a caller that reads late gets every event, in order",
        ensure(all && answers == 1 && seen.succeeded(), || {
            format!(
                "{} calls and {} results of {}, {answers} answers; the run {}",
                asked.len(),
                done.len(),
                queries.len(),
                seen.ending()
            )
        }),
    );
    Ok(())
}

/// One line nobody can read costs that line, not the answer and the counts that come after it.
pub fn broken_line(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let Some(broken) = bench.agent.broken_line() else {
        return Ok(());
    };
    let name = broken.route.name();
    let replies = vec![call(Call::Shell("echo hi".into())), say(ANSWER)];
    let world = bench.world(
        &format!("{name}-broken-line"),
        vec![Script::new("go", replies)],
    )?;
    world.add_unknown(broken)?;
    let seen = world.run(Ask::new(broken.route, "go"));
    if !world.unknown_was_added() {
        return Err(format!("no broken line was added on {name}"));
    }
    let lost = match &seen.completion {
        Some(Ok(done)) => done.lost_events,
        _ => 0,
    };
    let kept = seen.final_text() == Some(ANSWER) && seen.usage().is_some();
    report.check(
        Row::Result,
        name,
        "a broken line: an error event, a mark on the result, and the rest of the run",
        ensure(seen.errors().count() == 1 && lost == 1 && kept, || {
            let errors = seen.errors().count();
            format!("{errors} error events; the run {}", seen.ending())
        }),
    );
    Ok(())
}

pub fn errors(bench: &Bench, report: &mut Report, route: Route) -> Result<(), String> {
    let name = route.name();
    let mut endings = Vec::new();
    for (case, failure, reason) in [
        ("sign-in", Failure::SignIn, Reason::SignIn),
        ("usage limit", Failure::UsageLimit, Reason::UsageLimit),
        (
            "rejected model",
            Failure::RejectedModel,
            Reason::RejectedModel,
        ),
        ("server error", Failure::Server, Reason::Other),
    ] {
        let script = Script::new("go", vec![Reply::Fail(failure)]);
        let seen = bench.one(&case.replace(' ', "-"), vec![script], Ask::new(route, "go"))?;
        report.check(
            Row::Result,
            name,
            &format!("{case}: the run is not a success"),
            ensure(seen.completion.is_some() && !seen.succeeded(), || {
                format!("the run {}", seen.ending())
            }),
        );
        endings.push((case, reason, seen));
    }
    for (case, how, reason) in [
        ("timeout", None, Reason::TimedOut),
        ("cancel", Some(Interrupt::Cancel), Reason::Cancelled),
        ("crash", Some(Interrupt::KillCli), Reason::Crashed),
    ] {
        let mut ask = Ask::new(route, "go");
        ask = match how {
            None => ask.timeout(Duration::from_secs(3)),
            Some(how) => ask.interrupt(how, When::ModelIsSilent),
        };
        let script = Script::new("go", vec![Reply::Hang]);
        let seen = bench.one(case, vec![script], ask)?;
        endings.push((case, reason, seen));
    }
    for (case, reason, seen) in &endings {
        if *case == "server error" {
            continue;
        }
        let same: Vec<_> = endings
            .iter()
            .filter(|(other, _, of)| other != case && of.reason() == seen.reason())
            .map(|(other, ..)| *other)
            .collect();
        report.check(
            Row::Errors,
            name,
            &format!("{case} can be told apart"),
            ensure(same.is_empty() && seen.reason() == Some(*reason), || {
                format!("same as {:?}; the run {}", same, seen.ending())
            }),
        );
    }
    Ok(())
}

pub fn process(bench: &Bench, report: &mut Report, route: Route) -> Result<(), String> {
    let name = route.name();
    for (what, how) in [
        ("the time limit", None),
        ("cancel", Some(Interrupt::Cancel)),
        ("dropping the run", Some(Interrupt::DropHandle)),
        ("a crash", Some(Interrupt::KillCli)),
    ] {
        // The command's own arguments name the scenario folder, so it can be found afterwards.
        let wait = "echo started > started; exec /usr/bin/tail -f \"$PWD/started\"";
        let script = Script::new("wait", vec![call(Call::Shell(wait.into())), say("ok")]);
        let world = bench.world(
            &format!("{name}-stop-{}", what.replace(' ', "-")),
            vec![script],
        )?;
        let started = world.place.work.join("started");
        let ask = Ask::new(route, "wait");
        let seen = world.run(match how {
            None => ask.timeout(Duration::from_secs(5)),
            Some(how) => ask.interrupt(how, When::FileExists(started.clone())),
        });
        if !started.exists() {
            return Err(format!("the command never started: {}", seen.ending()));
        }
        if how == Some(Interrupt::Cancel) {
            report.check(
                Row::Events,
                name,
                "events arrive while the run is under way",
                ensure(seen.of(Kind::ToolCall).next().is_some(), || {
                    "nothing told of the running command".into()
                }),
            );
        }
        if how != Some(Interrupt::DropHandle) {
            report.check(
                Row::Process,
                name,
                &format!("{what} ends a run with a command under way"),
                ensure(seen.completion.is_some() && !seen.succeeded(), || {
                    format!("after {} s the run {}", seen.took.as_secs(), seen.ending())
                }),
            );
        }
        report.check(
            Row::Process,
            name,
            &format!("{what} leaves no process behind"),
            ensure(seen.leftovers.is_empty(), || {
                format!("still running: {}", seen.leftovers.join("; "))
            }),
        );
    }
    Ok(())
}
