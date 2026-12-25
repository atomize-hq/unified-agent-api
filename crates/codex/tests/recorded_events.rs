//! Reads what the pinned Codex printed, and what no Codex printed yet.

use std::{fs, path::Path};

use codex::{
    FileUpdateKind, ItemDeltaPayload, ItemPayload, ItemSnapshot, ItemStatus,
    JsonlThreadEventParser, ThreadEvent, WebSearchStatus,
};
use serde_json::json;

const OPEN: &str = r#"{"type":"thread.started","thread_id":"thread-1"}"#;
const TURN: &str = r#"{"type":"turn.started"}"#;

fn recorded(name: &str) -> Vec<ThreadEvent> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../xtask/tests/recordings/codex");
    let file = folder.join(format!("0.156.1/{name}.jsonl"));
    let lines = fs::read_to_string(&file).unwrap_or_else(|error| panic!("{file:?}: {error}"));
    let mut parser = JsonlThreadEventParser::new();
    let read = lines.lines().map(|line| parser.parse_line(line).unwrap());
    read.flatten().collect()
}

/// The started and the completed items of a recording, without the messages.
fn items(name: &str) -> [Vec<ItemSnapshot>; 2] {
    let mut items = [Vec::new(), Vec::new()];
    for event in recorded(name) {
        let (at, envelope) = match event {
            ThreadEvent::ItemStarted(envelope) => (0, envelope),
            ThreadEvent::ItemCompleted(envelope) => (1, envelope),
            _ => continue,
        };
        if !matches!(envelope.item.payload, ItemPayload::AgentMessage(_)) {
            items[at].push(envelope.item);
        }
    }
    items
}

fn after_turn_start(line: &str) -> ThreadEvent {
    let mut parser = JsonlThreadEventParser::new();
    parser.parse_line(OPEN).unwrap();
    parser.parse_line(TURN).unwrap();
    parser.parse_line(line).unwrap().unwrap()
}

#[test]
fn every_recorded_run_is_read_without_unknowns() {
    for name in [
        "run-MCP-tool",
        "run-answer",
        "run-failed-command",
        "run-file-edit",
        "run-rejected-model",
        "run-server-error",
        "run-session",
        "run-session-2",
        "run-session-4",
        "run-shell",
        "run-sign-in",
        "run-sub-agent",
        "run-to-do-list",
        "run-two-messages",
        "run-usage-limit",
        "run-web-search",
    ] {
        let events = recorded(name);
        assert!(events.len() > 2, "{name}");
        for event in &events {
            let unknown = match event {
                ThreadEvent::Unknown { .. } => true,
                ThreadEvent::ItemStarted(envelope) | ThreadEvent::ItemCompleted(envelope) => {
                    matches!(envelope.item.payload, ItemPayload::Unknown { .. })
                }
                ThreadEvent::ItemDelta(delta) => {
                    matches!(delta.delta, ItemDeltaPayload::Unknown { .. })
                }
                _ => false,
            };
            assert!(!unknown, "{name}: {event:?}");
        }
    }
}

#[test]
fn recorded_tools_keep_their_details_and_pair_by_id() {
    for name in ["file-edit", "web-search", "to-do-list", "sub-agent"] {
        let [started, completed] = items(&format!("run-{name}"));
        let calls = if name == "sub-agent" { 2 } else { 1 };
        assert_eq!((started.len(), completed.len()), (calls, calls), "{name}");
        let (started, completed) = (&started[0], &completed[0]);
        assert_eq!(started.item_id, completed.item_id, "{name}");
        assert_eq!(started.status, ItemStatus::InProgress, "{name}");
        assert_eq!(completed.status, ItemStatus::Completed, "{name}");
        match &completed.payload {
            ItemPayload::FileChange(edit) => {
                assert_eq!(edit.changes.len(), 1);
                assert!(edit.changes[0].path.ends_with("edited.txt"));
                assert_eq!(edit.changes[0].kind, FileUpdateKind::Add);
            }
            ItemPayload::WebSearch(search) => {
                assert_eq!(completed.item_id, "ws_uaa_0_0");
                assert_eq!(search.query, "QUERY-MARK");
                assert_eq!(search.status, WebSearchStatus::Completed);
            }
            ItemPayload::TodoList(list) => assert_eq!(list.items[0].text, "STEP-MARK"),
            ItemPayload::CollabToolCall(call) => {
                assert_eq!(call.tool, "spawn_agent");
                assert_eq!(call.prompt.as_deref(), Some("CHILD-MARK"));
                let child = &call.receiver_thread_ids[0];
                assert_eq!(call.agents_states[child].status, "pending_init");
            }
            other => panic!("{name}: {other:?}"),
        }
    }
    let [started, completed] = items("run-sub-agent");
    assert_eq!(started[1].item_id, completed[1].item_id);
    assert_ne!(completed[0].item_id, completed[1].item_id);
    let ItemPayload::CollabToolCall(wait) = &completed[1].payload else {
        panic!("{:?}", completed[1]);
    };
    assert_eq!((wait.tool.as_str(), &wait.prompt), ("wait", &None));
    let child = &wait.receiver_thread_ids[0];
    assert_eq!(wait.agents_states[child].status, "completed");
}

#[test]
fn a_missing_status_follows_the_event_and_a_sent_one_is_kept() {
    for (event, said, wanted) in [
        ("started", json!(null), ItemStatus::InProgress),
        ("completed", json!(null), ItemStatus::Completed),
        ("completed", json!("failed"), ItemStatus::Failed),
        ("completed", json!("in_progress"), ItemStatus::InProgress),
        ("completed", json!("declined"), ItemStatus::Declined),
        ("completed", json!("a new word"), ItemStatus::Unknown),
        ("started", json!("completed"), ItemStatus::Completed),
    ] {
        for kind in ["command_execution", "a_new_kind"] {
            let mut item = json!({"id": "item_0", "type": kind, "command": "true"});
            if !said.is_null() {
                item["status"] = said.clone();
            }
            let line = json!({"type": format!("item.{event}"), "item": item}).to_string();
            let (ThreadEvent::ItemStarted(read) | ThreadEvent::ItemCompleted(read)) =
                after_turn_start(&line)
            else {
                panic!("{line}");
            };
            assert_eq!(read.item.status, wanted, "{line}");
        }
    }
}

#[test]
fn json_with_a_type_is_kept_whatever_it_holds() {
    for (line, name) in [
        (r#"{"type":"some.new.event","value":[1]}"#, "some.new.event"),
        // Known types in shapes nobody expects.
        (r#"{"type":"error","text":"no message"}"#, "error"),
        (
            r#"{"type":"turn.failed","error":"not an object"}"#,
            "turn.failed",
        ),
        (r#"{"type":"item.completed","item":[1]}"#, "item.completed"),
        (
            r#"{"type":"item.completed","item":{"type":"no_id"}}"#,
            "item.completed",
        ),
    ] {
        match after_turn_start(line) {
            ThreadEvent::Unknown { event_type, raw } => {
                assert_eq!(event_type, name);
                assert_eq!(
                    raw,
                    serde_json::from_str::<serde_json::Value>(line).unwrap()
                );
            }
            other => panic!("{line}: {other:?}"),
        }
    }
}

#[test]
fn an_unknown_item_keeps_its_id_and_content() {
    for (line, name) in [
        (
            r#"{"type":"item.completed","item":{"id":"item_9","type":"hologram","size":3}}"#,
            "hologram",
        ),
        (
            r#"{"type":"item.completed","item":{"id":"item_9","type":"todo_list","items":7}}"#,
            "todo_list",
        ),
    ] {
        let ThreadEvent::ItemCompleted(envelope) = after_turn_start(line) else {
            panic!("{line}");
        };
        assert_eq!(envelope.thread_id, "thread-1");
        assert_eq!(envelope.item.item_id, "item_9");
        let ItemPayload::Unknown { item_type, raw } = &envelope.item.payload else {
            panic!("{line}");
        };
        assert_eq!(item_type, name);
        let sent: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(raw, &sent["item"]);
    }
    let update = r#"{"type":"item.updated","item":{"id":"item_9","type":"hologram"}}"#;
    let ThreadEvent::ItemDelta(delta) = after_turn_start(update) else {
        panic!("{update}");
    };
    assert!(matches!(delta.delta, ItemDeltaPayload::Unknown { .. }));
}

#[test]
fn only_a_line_without_json_or_type_is_an_error() {
    let mut parser = JsonlThreadEventParser::new();
    for line in ["{\"type\":", "words", "[]", "{}", r#"{"type":7}"#] {
        assert!(parser.parse_line(line).is_err(), "{line}");
    }
}
