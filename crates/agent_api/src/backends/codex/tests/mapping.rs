use super::support::*;
use serde_json::{json, Value};

#[test]
fn thread_started_maps_to_status() {
    let mapped = map(r#"{"type":"thread.started","thread_id":"thread-1"}"#);
    assert_eq!(mapped.agent_kind.as_str(), "codex");
    assert_eq!(mapped.kind, AgentWrapperEventKind::Status);
    assert_eq!(mapped.text, None);
}

#[test]
fn turn_started_maps_to_status() {
    let mapped = map(r#"{"type":"turn.started","thread_id":"thread-1","turn_id":"turn-1"}"#);
    assert_eq!(mapped.kind, AgentWrapperEventKind::Status);
    assert_eq!(mapped.text, None);
}

#[test]
fn turn_completed_maps_to_status() {
    let mapped = map(r#"{"type":"turn.completed","thread_id":"thread-1","turn_id":"turn-1"}"#);
    assert_eq!(mapped.kind, AgentWrapperEventKind::Status);
    assert_eq!(mapped.text, None);
}

#[test]
fn turn_failed_maps_to_status() {
    let mapped = map(
        r#"{"type":"turn.failed","thread_id":"thread-1","turn_id":"turn-1","error":{"message":"boom"}}"#,
    );
    assert_eq!(mapped.kind, AgentWrapperEventKind::Status);
    assert_eq!(mapped.text, None);
}

/// Every way Codex reports a failure in its own words keeps the shape of an error event and loses them.
#[test]
fn codex_failures_map_to_one_fixed_error_message() {
    let item = r#""thread_id":"thread-1","turn_id":"turn-1","item_id":"item-1""#;
    let failed = r#""error":{"message":"SECRET","code":"SECRET"}"#;
    for event in [
        r#"{"type":"error","message":"SECRET","code":"SECRET"}"#.to_string(),
        format!(
            r#"{{"type":"item.started",{item},"item_type":"error","content":{{"message":"SECRET"}}}}"#
        ),
        format!(
            r#"{{"type":"item.completed",{item},"item_type":"error","content":{{"message":"SECRET"}}}}"#
        ),
        format!(
            r#"{{"type":"item.delta",{item},"item_type":"error","delta":{{"message":"SECRET"}}}}"#
        ),
        format!(r#"{{"type":"item.failed",{item},{failed}}}"#),
        format!(r#"{{"type":"item.failed",{item},"item_type":"agent_message",{failed}}}"#),
    ] {
        let mapped = map(&event);
        assert_eq!(mapped.kind, AgentWrapperEventKind::Error, "{event}");
        assert_eq!(mapped.channel.as_deref(), Some("error"), "{event}");
        assert_eq!(
            mapped.message.as_deref(),
            Some("codex stream error (details redacted)"),
            "{event}"
        );
        assert_eq!((mapped.text, mapped.data), (None, None), "{event}");
    }
}

#[test]
fn item_failed_with_tool_item_type_maps_to_tool_result_failed() {
    let mapped = map(
        r#"{"type":"item.failed","thread_id":"thread-1","turn_id":"turn-1","item_id":"item-1","item_type":"command_execution","error":{"message":"tool failed"}}"#,
    );
    assert_eq!(mapped.kind, AgentWrapperEventKind::ToolResult);
    assert_eq!(
        tool_schema(&mapped),
        Some(super::super::super::tool_events::TOOLS_FACET_SCHEMA)
    );
    assert_eq!(
        tool_field(&mapped, "phase").and_then(Value::as_str),
        Some("fail")
    );
    assert_eq!(
        tool_field(&mapped, "status").and_then(Value::as_str),
        Some("failed")
    );
    assert_eq!(
        tool_field(&mapped, "kind").and_then(Value::as_str),
        Some("command_execution")
    );
    assert_eq!(tool_field(&mapped, "exit_code"), Some(&Value::Null));
    let bytes = tool_field(&mapped, "bytes")
        .and_then(Value::as_object)
        .unwrap();
    assert_eq!(bytes.get("stdout"), Some(&Value::from(0)));
    assert_eq!(bytes.get("stderr"), Some(&Value::from(0)));
    assert_eq!(bytes.get("diff"), Some(&Value::from(0)));
    assert_eq!(bytes.get("result"), Some(&Value::from(0)));
}

#[test]
fn agent_message_item_maps_to_text_output_and_uses_text_field() {
    let mapped = map(
        r#"{"type":"item.started","thread_id":"thread-1","turn_id":"turn-1","item_id":"item-1","item_type":"agent_message","content":{"text":"hello"}}"#,
    );
    assert_eq!(mapped.kind, AgentWrapperEventKind::TextOutput);
    assert_eq!(mapped.text.as_deref(), Some("hello"));
    assert_eq!(mapped.message, None);
}

#[test]
fn agent_message_delta_maps_to_text_output_and_uses_text_field() {
    let mapped = map(
        r#"{"type":"item.delta","thread_id":"thread-1","turn_id":"turn-1","item_id":"item-1","item_type":"agent_message","delta":{"text_delta":"hi"}}"#,
    );
    assert_eq!(mapped.kind, AgentWrapperEventKind::TextOutput);
    assert_eq!(mapped.text.as_deref(), Some("hi"));
    assert_eq!(mapped.message, None);
}

#[test]
fn reasoning_item_maps_to_reasoning_and_uses_text_field() {
    let mapped = map(
        r#"{"type":"item.completed","thread_id":"thread-1","turn_id":"turn-1","item_id":"item-2","item_type":"reasoning","content":{"text":"thinking"}}"#,
    );
    assert_eq!(mapped.kind, AgentWrapperEventKind::Reasoning);
    assert_eq!(mapped.text.as_deref(), Some("thinking"));
    assert_eq!(mapped.message, None);
}

#[test]
fn command_execution_item_maps_to_tool_call() {
    let mapped = map(
        r#"{"type":"item.started","thread_id":"thread-1","turn_id":"turn-1","item_id":"item-3","item_type":"command_execution","content":{"command":"echo hi"}}"#,
    );
    assert_eq!(mapped.kind, AgentWrapperEventKind::ToolCall);
    assert_eq!(
        tool_schema(&mapped),
        Some(super::super::super::tool_events::TOOLS_FACET_SCHEMA)
    );
    assert_eq!(
        tool_field(&mapped, "phase").and_then(Value::as_str),
        Some("start")
    );
}

#[test]
fn command_execution_item_completed_maps_to_tool_result() {
    let mapped = map(
        r#"{"type":"item.completed","thread_id":"thread-1","turn_id":"turn-1","item_id":"item-3","item_type":"command_execution","content":{"command":"echo hi","stdout":"ok","stderr":"warn","exit_code":0}}"#,
    );
    assert_eq!(mapped.kind, AgentWrapperEventKind::ToolResult);
    assert_eq!(
        tool_schema(&mapped),
        Some(super::super::super::tool_events::TOOLS_FACET_SCHEMA)
    );
    assert_eq!(
        tool_field(&mapped, "phase").and_then(Value::as_str),
        Some("complete")
    );
    assert_eq!(
        tool_field(&mapped, "status").and_then(Value::as_str),
        Some("completed")
    );
}

#[test]
fn todo_list_item_maps_to_tool_call() {
    let mapped = map(
        r#"{"type":"item.started","thread_id":"thread-1","turn_id":"turn-1","item_id":"item-4","item_type":"todo_list","content":{"items":[{"title":"one","completed":false}]}}"#,
    );
    assert_eq!(mapped.kind, AgentWrapperEventKind::ToolCall);
    assert_eq!(
        tool_field(&mapped, "kind").and_then(Value::as_str),
        Some("todo_list")
    );
}

/// The caller learns the type's name, in a form that cannot carry anything else.
#[test]
fn unknown_events_map_to_unknown_with_only_their_type_name() {
    let mut parser = codex::JsonlThreadEventParser::new();
    for line in [
        r#"{"type":"thread.started","thread_id":"thread-1"}"#,
        r#"{"type":"turn.started"}"#,
    ] {
        parser.parse_line(line).unwrap();
    }
    for (line, message) in [
        (
            r#"{"type":"some.new_event","text":"SECRET"}"#,
            "unknown codex event: some.new_event",
        ),
        (
            r#"{"type":"error","text":"SECRET"}"#,
            "codex event with an unexpected shape: error",
        ),
        (
            r#"{"type":"item.completed","item":{"id":"item_0","type":"hologram","text":"SECRET"}}"#,
            "unknown codex event: hologram",
        ),
        (
            r#"{"type":"item.started","item":{"id":"item_0","type":"file_change","text":"SECRET"}}"#,
            "codex event with an unexpected shape: file_change",
        ),
    ] {
        let mapped = map_thread_event(&parser.parse_line(line).unwrap().unwrap());
        assert_eq!(mapped.kind, AgentWrapperEventKind::Unknown, "{line}");
        assert_eq!(mapped.message.as_deref(), Some(message));
        assert_eq!((mapped.text, mapped.data), (None, None), "{line}");
    }
    let long = "very_long_name_".repeat(5);
    for name in [
        "a SECRET in words",
        "SECRET",
        "SYNTHETIC_DEPTH_CREDENTIAL",
        "leak.SECRET",
        "sk-proj-abcdef",
        "token_a1b2c3",
        &long,
    ] {
        for line in [
            json!({"type": name}),
            json!({"type": "item.completed", "item": {"id": "item_0", "type": name}}),
        ] {
            let event = parser.parse_line(&line.to_string()).unwrap().unwrap();
            let mapped = map_thread_event(&event);
            assert_eq!(mapped.kind, AgentWrapperEventKind::Unknown, "{line}");
            assert_eq!(
                mapped.message.as_deref(),
                Some("unknown codex event: (unusual name)"),
                "{line}"
            );
        }
    }
}
