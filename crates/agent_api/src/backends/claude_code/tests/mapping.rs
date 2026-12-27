use claude_code::ClaudeStreamJsonParser;
use serde_json::{json, Value};

use super::super::mapping::Mapper;
use super::support::*;

/// Maps lines one after the other, as one run would.
fn map(contents: Option<usize>, lines: &[Value]) -> Vec<AgentWrapperEvent> {
    let mut parser = ClaudeStreamJsonParser::new();
    let mut mapper = Mapper::default();
    mapper.contents = contents;
    let mut mapped = Vec::new();
    for line in lines {
        let mut line = line.clone();
        line["session_id"] = json!("s");
        mapped.extend(mapper.map(&parser.parse_json(&line).unwrap().unwrap()));
    }
    mapped
}

fn one(line: Value) -> AgentWrapperEvent {
    let mut mapped = map(None, &[line]);
    assert_eq!(mapped.len(), 1, "{mapped:?}");
    mapped.remove(0)
}

fn message(outer: &str, block: Value) -> Value {
    json!({"type": outer, "parent_tool_use_id": null, "message": {"content": [block]}})
}

fn piece(delta: Value) -> Value {
    json!({"type": "stream_event", "event": {"type": "content_block_delta", "delta": delta}})
}

fn frame(event_type: &str) -> Value {
    json!({"type": "stream_event", "event": {"type": event_type, "content_block": {"type": "text"}}})
}

fn said(events: &[AgentWrapperEvent], kind: AgentWrapperEventKind) -> Vec<&str> {
    let events = events.iter().filter(|event| event.kind == kind);
    events.filter_map(|event| event.text.as_deref()).collect()
}

use AgentWrapperEventKind as Kind;

#[test]
fn system_lines_are_status() {
    for (line, wanted) in [
        (json!({"type": "system", "subtype": "init"}), "system init"),
        (
            json!({"type": "system", "subtype": "task_started"}),
            "system task_started",
        ),
        (json!({"type": "rate_limit_event"}), "rate_limit_event"),
    ] {
        let event = one(line);
        assert_eq!(event.agent_kind.as_str(), "claude_code");
        assert_eq!(event.kind, Kind::Status);
        assert_eq!(event.message.as_deref(), Some(wanted));
        assert_eq!(event.text, None);
    }
}

#[test]
fn text_and_thinking_come_once() {
    let text = json!({"type": "text", "text": "hello you"});
    let thinking = json!({"type": "thinking", "thinking": "so then", "signature": "x"});
    let events = map(
        None,
        &[
            frame("message_start"),
            frame("content_block_start"),
            piece(json!({"type": "thinking_delta", "thinking": "so "})),
            piece(json!({"type": "thinking_delta", "thinking": "then"})),
            piece(json!({"type": "signature_delta", "signature": "x"})),
            message("assistant", thinking),
            frame("content_block_stop"),
            frame("content_block_start"),
            piece(json!({"type": "text_delta", "text": "hello "})),
            piece(json!({"type": "text_delta", "text": "you"})),
            message("assistant", text.clone()),
            frame("content_block_stop"),
            frame("message_stop"),
        ],
    );
    assert_eq!(said(&events, Kind::TextOutput), ["hello ", "you"]);
    assert_eq!(said(&events, Kind::Reasoning), ["so ", "then"]);
    assert_eq!(events.len(), 4, "{events:?}");

    // Without pieces, and with only the first of them, the rest comes from the whole.
    let events = map(None, &[message("assistant", text.clone())]);
    assert_eq!(said(&events, Kind::TextOutput), ["hello you"]);
    let first = piece(json!({"type": "text_delta", "text": "hello "}));
    let events = map(None, &[first, message("assistant", text.clone())]);
    assert_eq!(said(&events, Kind::TextOutput), ["hello ", "you"]);
    // Two messages with the same words are two messages.
    let events = map(
        None,
        &[
            message("assistant", text.clone()),
            message("assistant", text.clone()),
        ],
    );
    assert_eq!(said(&events, Kind::TextOutput).len(), 2);
    // The first piece was lost. Better twice than never.
    let second = piece(json!({"type": "text_delta", "text": "you"}));
    let events = map(None, &[second, message("assistant", text)]);
    assert_eq!(said(&events, Kind::TextOutput), ["you", "hello you"]);
}

#[test]
fn a_call_and_its_result_are_paired_and_named() {
    let call =
        json!({"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "SECRET"}});
    let mut result = message(
        "user",
        json!({"type": "tool_result", "tool_use_id": "t1", "content": "Exit code 3\nSECRET",
               "is_error": true}),
    );
    result["tool_use_result"] = json!("Error: Exit code 3\nSECRET");
    let lines = [message("assistant", call), result];
    let events = map(None, &lines);
    let [start, end] = &events[..] else {
        panic!("{events:?}")
    };
    assert_eq!(
        (&start.kind, &end.kind),
        (&Kind::ToolCall, &Kind::ToolResult)
    );
    let tool = |event: &AgentWrapperEvent| {
        let data = event.data.clone().unwrap();
        assert_eq!(data["schema"], CAP_TOOLS_STRUCTURED_V1);
        assert_eq!(data["tool"]["kind"], "command_execution");
        assert_eq!(data["tool"]["tool_name"], "Bash");
        assert_eq!(data["tool"]["tool_use_id"], "t1");
        assert_eq!(data["tool"]["backend_item_id"], "t1");
        data["tool"].clone()
    };
    let (start, end) = (tool(start), tool(end));
    assert_eq!(
        (&start["phase"], &start["status"]),
        (&json!("start"), &json!("running"))
    );
    assert_eq!(
        (&end["phase"], &end["status"]),
        (&json!("complete"), &json!("failed"))
    );
    assert_eq!(end["exit_code"], 3);
    assert_eq!(end["bytes"]["stdout"], 6);
    assert!(!format!("{events:?}").contains("SECRET"));

    let told = map(Some(100), &lines);
    let text = |event: &AgentWrapperEvent, field: &str| {
        event.data.as_ref().unwrap()["tool"][field]["text"].clone()
    };
    assert_eq!(text(&told[0], "input"), "SECRET");
    assert_eq!(text(&told[1], "output"), "SECRET");
}

/// The line with the call was lost, or names nothing.
#[test]
fn a_tool_nobody_named_has_no_name() {
    for (outer, block) in [
        ("assistant", json!({"type": "tool_use"})),
        ("user", json!({"type": "tool_result", "tool_use_id": 123})),
    ] {
        let tool = one(message(outer, block)).data.unwrap()["tool"].clone();
        assert!(tool["tool_name"].is_null() && tool["tool_use_id"].is_null());
        assert_eq!(tool["kind"], "tool_use");
    }
}

/// What it says goes to the agent that started it, and is in the result of that call. Its tools are run
/// on this computer like any other.
#[test]
fn a_sub_agent_shows_its_tools_and_not_its_words() {
    let mut words = message("assistant", json!({"type": "text", "text": "SECRET"}));
    let mut call = message(
        "assistant",
        json!({"type": "tool_use", "id": "t2", "name": "Bash", "input": {}}),
    );
    for line in [&mut words, &mut call] {
        line["parent_tool_use_id"] = json!("t1");
    }
    let events = map(None, &[words, call]);
    assert_eq!(events[0].kind, Kind::Status);
    assert_eq!(events[1].kind, Kind::ToolCall);
    assert!(!format!("{events:?}").contains("SECRET"));
}

/// The provider's own text can hold a credential.
#[test]
fn a_refused_request_is_told_without_its_text() {
    let mut line = message("assistant", json!({"type": "text", "text": "SECRET"}));
    line["error"] = json!("authentication_failed");
    let event = one(line);
    assert_eq!(event.kind, Kind::Status);
    assert_eq!(event.message.as_deref(), Some("model request failed"));
    assert_eq!(event.text, None);
}

#[test]
fn what_nobody_here_knows_is_unknown_and_named() {
    for (line, name) in [
        (json!({"type": "brand_new", "text": "SECRET"}), "brand_new"),
        (
            json!({"type": "system", "subtype": "brand_new"}),
            "system/brand_new",
        ),
        (frame("brand_new"), "stream_event/brand_new"),
        (
            piece(json!({"type": "brand_new"})),
            "stream_event/brand_new",
        ),
        (
            message("assistant", json!({"type": "brand_new", "text": "SECRET"})),
            "assistant/brand_new",
        ),
        (json!({"type": "sk-SECRET-1"}), "(unusual name)"),
    ] {
        let event = one(line);
        assert_eq!(event.kind, Kind::Unknown);
        assert_eq!(
            event.message,
            Some(format!("unknown claude_code event: {name}"))
        );
        assert_eq!((event.text, event.data), (None, None));
    }
    let bent = one(json!({"type": "assistant", "message": {"content": 1}}));
    let message = bent.message.unwrap();
    assert_eq!(
        message,
        "claude_code event with an unexpected shape: assistant"
    );
}
