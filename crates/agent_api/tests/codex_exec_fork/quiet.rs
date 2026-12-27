//! What a caller can rely on while a fork says nothing, and that nothing is lost, doubled or made up.
//! `codex exec` tells of an item when it starts and when it is done, and of nothing in between.
use agent_api::AgentWrapperEventKind as Kind;

use super::*;

const LARGEST_TEXT: usize = 65_536;
const LARGEST_REPLY_DATA: usize = 16_384;
const CONTENTS: &str = "agent_api.tools.contents.v1";

fn message(at: usize, text: &str) -> Value {
    json!({"type": "item.completed", "item": {"id": format!("item_{at}"), "type": "agent_message", "text": text}})
}

fn thought(at: usize, text: &str) -> Value {
    json!({"type": "item.completed", "item": {"id": format!("item_{at}"), "type": "reasoning", "text": text}})
}

fn command_starts(at: usize) -> Value {
    json!({"type": "item.started", "item": {"id": format!("item_{at}"), "type": "command_execution",
        "command": "quiet", "aggregated_output": "", "exit_code": null, "status": "in_progress"}})
}

fn command_ends(at: usize, output: &str) -> Value {
    json!({"type": "item.completed", "item": {"id": format!("item_{at}"), "type": "command_execution",
        "command": "quiet", "aggregated_output": output, "exit_code": 0, "status": "completed"}})
}

fn wait(ms: u64) -> Value {
    json!({"wait_ms": ms})
}

/// The turn around `steps`.
fn turn(steps: Vec<Value>) -> Vec<Value> {
    let mut all = vec![json!({"type": "turn.started"})];
    all.extend(steps);
    let usage = json!({"input_tokens": 10, "cached_input_tokens": 4, "output_tokens": 3});
    all.push(json!({"type": "turn.completed", "usage": usage}));
    all
}

fn scripted<'a>(script: Vec<Value>) -> Fork<'a> {
    Fork {
        scenario: "fork_script",
        id: Some(SOURCE),
        script,
        ..Fork::default()
    }
}

fn position(ended: &Ended, kind: Kind) -> usize {
    let found = ended.events.iter().position(|event| event.kind == kind);
    found.unwrap_or_else(|| panic!("no {kind:?}"))
}

fn texts(ended: &Ended, kind: Kind) -> Vec<&str> {
    let events = ended.events.iter().filter(|event| event.kind == kind);
    events.filter_map(|event| event.text.as_deref()).collect()
}

#[tokio::test]
async fn a_command_that_is_silent_for_a_while_is_told_of_at_its_start_and_at_its_end() {
    let folder = tempfile::tempdir().unwrap();
    let script = turn(vec![
        command_starts(0),
        wait(1500),
        command_ends(0, "done"),
        message(1, "after"),
    ]);
    let ended = run(folder.path(), scripted(script)).await;
    let (call, result) = (
        position(&ended, Kind::ToolCall),
        position(&ended, Kind::ToolResult),
    );
    let gap = ended.arrived[result] - ended.arrived[call];
    assert!(
        gap > Duration::from_millis(1000),
        "the call came only {gap:?} earlier"
    );
    let tool = |at: usize| &ended.events[at].data.as_ref().unwrap()["tool"];
    assert_eq!(tool(call)["phase"], "start");
    assert_eq!(tool(result)["phase"], "complete");
    assert_eq!(tool(result)["exit_code"], 0);
    assert_eq!(tool(call)["tool_use_id"], tool(result)["tool_use_id"]);
    assert_eq!(texts(&ended, Kind::TextOutput), ["after"]);
    let completion = ended.completion.as_ref().unwrap();
    assert!(completion.status.success());
    assert_eq!(completion.final_text.as_deref(), Some("after"));
    assert_eq!(ended.processes, [Some(0), Some(0)], "the sandbox, the run");
}

/// Cancelled, out of time or killed: a command that had started has no end, and there is no answer.
#[tokio::test]
async fn an_item_that_was_not_done_is_never_reported_as_done() {
    let folder = tempfile::tempdir().unwrap();
    let started = vec![json!({"type": "turn.started"}), command_starts(0)];
    let endless = [started.clone(), vec![wait(60_000)]].concat();
    let killed = [started, vec![json!({"die": true})]].concat();
    let cancelled = Fork {
        timeout: Some(Duration::ZERO),
        cancel_at: Some(|event| event.kind == Kind::ToolCall),
        ..scripted(endless.clone())
    };
    let late = Fork {
        timeout: Some(Duration::from_millis(1500)),
        ..scripted(endless)
    };
    for (how, fork, error) in [
        ("cancelled", cancelled, "cancelled"),
        ("out of time", late, "timeout"),
        ("killed", scripted(killed), "codex exited non-zero"),
    ] {
        let ended = run(folder.path(), fork).await;
        position(&ended, Kind::ToolCall);
        for never in [Kind::ToolResult, Kind::TextOutput] {
            assert!(
                ended.events.iter().all(|event| event.kind != never),
                "{how}: {never:?}"
            );
        }
        assert!(
            ended.failure().contains(error),
            "{how}: {}",
            ended.failure()
        );
        assert_eq!(ended.named(), ["child-session"], "{how}");
        assert_eq!(ended.processes, [Some(0), None], "{how}: a signal ended it");
    }
}

/// Text of exactly `bytes` bytes with a three-byte letter across each multiple of the largest event.
fn text_of(bytes: usize) -> String {
    let mut text = "x".repeat(LARGEST_TEXT.min(bytes) - 2);
    while text.len() + 3 <= bytes {
        text.push('語');
    }
    text.push_str(&"y".repeat(bytes - text.len()));
    assert_eq!(text.len(), bytes);
    text
}

/// The new session comes first, however large the first message is.
#[tokio::test]
async fn long_text_is_split_without_a_loss_and_after_the_new_session() {
    let folder = tempfile::tempdir().unwrap();
    for (bytes, events) in [
        (LARGEST_TEXT - 1, 1),
        (LARGEST_TEXT, 1),
        (LARGEST_TEXT + 1, 2),
        (3 * LARGEST_TEXT, 4),
    ] {
        let text = text_of(bytes);
        let script = turn(vec![message(0, &text), thought(1, &text)]);
        let ended = run(folder.path(), scripted(script)).await;
        let named = ended.events.iter().position(|event| {
            let data = event.data.as_ref();
            data.is_some_and(|data| data["session"]["id"] == "child-session")
        });
        assert!(named.unwrap() < position(&ended, Kind::TextOutput));
        for kind in [Kind::TextOutput, Kind::Reasoning] {
            let parts = texts(&ended, kind.clone());
            assert_eq!(parts.len(), events, "{kind:?} of {bytes}");
            assert!(parts.iter().all(|part| part.len() <= LARGEST_TEXT));
            assert!(parts.concat() == text, "{kind:?} of {bytes} changed");
        }
        let completion = ended.completion.unwrap();
        let last = completion.final_text.unwrap();
        if bytes <= LARGEST_TEXT {
            assert!(last == text);
        } else {
            assert!(last.len() <= LARGEST_TEXT && last.ends_with("(truncated)"));
        }
    }
}

/// The copy of a message in its event data has a smaller limit than the text, and says when it is left out.
#[tokio::test]
async fn the_copy_of_a_message_in_its_data_is_whole_or_marked_unavailable() {
    let folder = tempfile::tempdir().unwrap();
    let size = |data: &Value| serde_json::to_vec(data).unwrap().len();
    let short = run(folder.path(), scripted(turn(vec![message(0, "語")]))).await;
    let data = short.events[position(&short, Kind::TextOutput)]
        .data
        .clone();
    let room = LARGEST_REPLY_DATA - (size(&data.unwrap()) - "語".len());
    for (bytes, whole) in [
        (room - 1, true),
        (room, true),
        (room + 1, false),
        (LARGEST_REPLY_DATA, false),
        (LARGEST_REPLY_DATA + 1, false),
    ] {
        let text = format!("{}語", "x".repeat(bytes - "語".len()));
        let ended = run(folder.path(), scripted(turn(vec![message(0, &text)]))).await;
        assert!(texts(&ended, Kind::TextOutput) == [text.as_str()]);
        let event = &ended.events[position(&ended, Kind::TextOutput)];
        let data = event.data.as_ref().unwrap();
        let copy = &data["completed_agent_message"];
        assert_eq!(data["event_class"], "reply");
        if whole {
            assert_eq!(copy["kind"], "completed_agent_message");
            assert!(copy["text"] == text && size(data) <= LARGEST_REPLY_DATA);
        } else {
            let gone = json!({"schema_version": 1, "kind": "completed_agent_message_unavailable",
                "reason": "representation_limit"});
            assert_eq!(copy, &gone, "{bytes}");
        }
    }
}

#[tokio::test]
async fn messages_thoughts_and_tools_come_once_and_in_order() {
    let folder = tempfile::tempdir().unwrap();
    let script = turn(vec![
        thought(0, "think 1"),
        message(1, "say 1"),
        command_starts(2),
        command_starts(3),
        command_ends(3, "b"),
        command_ends(2, "a"),
        thought(4, "think 2"),
        message(5, "say 2"),
        // The same words again are another message, not a repetition.
        message(6, "say 2"),
    ]);
    let ended = run(folder.path(), scripted(script)).await;
    let told = ended.events.iter().filter_map(|event| {
        let word = match event.kind {
            Kind::ToolCall => "start",
            Kind::ToolResult => "end",
            _ => return event.text.clone(),
        };
        let data = event.data.as_ref().unwrap();
        let id = data["tool"]["tool_use_id"].as_str().unwrap();
        Some(format!("{word} {id}"))
    });
    let order = [
        "think 1",
        "say 1",
        "start item_2",
        "start item_3",
        "end item_3",
        "end item_2",
        "think 2",
        "say 2",
        "say 2",
    ];
    assert_eq!(told.collect::<Vec<_>>(), order);
    let completion = ended.completion.unwrap();
    assert_eq!(completion.final_text.as_deref(), Some("say 2"));
}

#[tokio::test]
async fn a_large_command_result_is_cut_and_says_so() {
    let folder = tempfile::tempdir().unwrap();
    let output = "語".repeat(100_000);
    let script = turn(vec![command_starts(0), command_ends(0, &output)]);
    for (asked, limit) in [
        (json!(false), None),
        (json!(true), Some(16 * 1024)),
        (json!({"max_bytes": 24 * 1024}), Some(24 * 1024)),
    ] {
        let fork = Fork {
            options: vec![(CONTENTS, asked)],
            ..scripted(script.clone())
        };
        let ended = run(folder.path(), fork).await;
        let event = &ended.events[position(&ended, Kind::ToolResult)];
        let data = event.data.as_ref().unwrap();
        assert!(serde_json::to_vec(data).unwrap().len() <= 65_536);
        assert_eq!(data["tool"]["exit_code"], 0, "the rest is still there");
        let given = &data["tool"]["output"];
        let Some(limit) = limit else {
            assert!(given.is_null() && !data.to_string().contains('語'));
            continue;
        };
        let text = given["text"].as_str().unwrap();
        assert!(output.starts_with(text) && text.len() <= limit && text.len() > limit - 3);
        assert_eq!(given["truncated"], true);
    }
}

/// Codex prints only the names of the files. What an edit wrote is in its log of the session.
#[tokio::test]
async fn a_file_edit_has_what_it_wrote_only_when_asked() {
    let folder = tempfile::tempdir().unwrap();
    let day = folder.path().join("home/sessions/2026/01/02");
    std::fs::create_dir_all(&day).unwrap();
    let files =
        json!({"/work/a.txt": {"type": "update", "unified_diff": "+WRITTEN", "move_path": null}});
    let logged = json!({"type": "event_msg", "payload": {"type": "item_completed",
        "started_at_ms": 9_000_000_000_000_u64, "item": {"type": "FileChange", "changes": files}}});
    let log = day.join("rollout-2026-01-02T00-00-00-child-session.jsonl");
    std::fs::write(log, format!("{logged}\n")).unwrap();
    let edit = |step: &str, status: &str| {
        json!({"type": step, "item": {"id": "item_0", "type": "file_change", "status": status,
            "changes": [{"path": "/work/a.txt", "kind": "update"}]}})
    };
    let script = turn(vec![
        edit("item.started", "in_progress"),
        edit("item.completed", "completed"),
    ]);
    for asked in [false, true] {
        let fork = Fork {
            options: vec![(CONTENTS, json!(asked))],
            ..scripted(script.clone())
        };
        let ended = run(folder.path(), fork).await;
        let tool = |kind| &ended.events[position(&ended, kind)].data.as_ref().unwrap()["tool"];
        let output = &tool(Kind::ToolResult)["output"]["text"];
        if !asked {
            assert!(output.is_null() && tool(Kind::ToolCall)["input"].is_null());
            let all = ended.events.iter().filter_map(|event| event.data.as_ref());
            assert!(all
                .into_iter()
                .all(|data| !data.to_string().contains("WRITTEN")));
            continue;
        }
        let output: Value = serde_json::from_str(output.as_str().unwrap()).unwrap();
        let wanted = json!([{"path": "/work/a.txt", "kind": "update", "unified_diff": "+WRITTEN"}]);
        assert_eq!(output, wanted);
    }
}
