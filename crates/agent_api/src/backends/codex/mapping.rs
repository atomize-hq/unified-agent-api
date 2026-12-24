use codex::ThreadEvent;
use serde_json::Value;

use crate::{AgentWrapperEvent, AgentWrapperEventKind, AgentWrapperKind};

use super::{PINNED_STREAM_ERROR, TOOLS_FACET_SCHEMA};

pub(super) fn map_thread_event(event: &ThreadEvent) -> AgentWrapperEvent {
    match event {
        ThreadEvent::ModelMetadataFallback => status_event(Some(
            ThreadEvent::MODEL_METADATA_FALLBACK_NOTICE.to_string(),
        )),
        ThreadEvent::ThreadStarted(_) => status_event(None),
        ThreadEvent::TurnStarted(_) => status_event(None),
        ThreadEvent::TurnCompleted(_) => status_event(None),
        ThreadEvent::TurnFailed(_) => status_event(Some("turn failed".to_string())),
        ThreadEvent::Error(_) => stream_error(),
        ThreadEvent::ItemStarted(envelope) => map_item_snapshot_event(envelope, ToolPhase::Start),
        ThreadEvent::ItemCompleted(envelope) => {
            map_item_snapshot_event(envelope, ToolPhase::Complete)
        }
        ThreadEvent::ItemDelta(delta) => map_item_delta_event(delta),
        ThreadEvent::ItemFailed(envelope) => map_item_failed_event(envelope),
        ThreadEvent::Unknown { event_type, .. } => {
            unknown_event(event_type, ThreadEvent::is_known_type(event_type))
        }
        // The Codex crate can grow a type before this file knows it.
        _ => unknown_event("event", false),
    }
}

pub(super) fn status_event(message: Option<String>) -> AgentWrapperEvent {
    AgentWrapperEvent {
        agent_kind: AgentWrapperKind("codex".to_string()),
        kind: AgentWrapperEventKind::Status,
        channel: Some("status".to_string()),
        text: None,
        message,
        data: None,
    }
}

pub(super) fn error_event(message: String) -> AgentWrapperEvent {
    AgentWrapperEvent {
        agent_kind: AgentWrapperKind("codex".to_string()),
        kind: AgentWrapperEventKind::Error,
        channel: Some("error".to_string()),
        text: None,
        message: Some(message),
        data: None,
    }
}

/// Codex's own words can hold anything, a credential too, so none of them are passed on. What the run
/// itself concludes from them is read before this.
fn stream_error() -> AgentWrapperEvent {
    error_event(PINNED_STREAM_ERROR.to_string())
}

#[derive(Copy, Clone, Debug)]
pub(super) enum ToolPhase {
    Start,
    Delta,
    Complete,
    Fail,
}

#[derive(Copy, Clone, Debug, Default)]
pub(super) struct ToolBytes {
    pub(super) stdout: usize,
    pub(super) stderr: usize,
    pub(super) diff: usize,
    pub(super) result: usize,
}

fn is_toolish_item_type(item_type: &str) -> bool {
    matches!(
        item_type,
        "command_execution"
            | "file_change"
            | "mcp_tool_call"
            | "collab_tool_call"
            | "web_search"
            | "todo_list"
    )
}

/// What one event says about one tool call.
pub(super) struct ToolEvent<'a> {
    pub(super) item_id: &'a str,
    pub(super) thread_id: &'a str,
    pub(super) turn_id: &'a str,
    pub(super) kind: &'a str,
    pub(super) phase: ToolPhase,
    pub(super) exit_code: Option<i32>,
    pub(super) bytes: ToolBytes,
}

impl ToolEvent<'_> {
    pub(super) fn into_event(self) -> AgentWrapperEvent {
        let kind = match self.phase {
            ToolPhase::Start | ToolPhase::Delta => AgentWrapperEventKind::ToolCall,
            ToolPhase::Complete | ToolPhase::Fail => AgentWrapperEventKind::ToolResult,
        };
        AgentWrapperEvent {
            agent_kind: AgentWrapperKind("codex".to_string()),
            kind,
            channel: Some("tool".to_string()),
            text: None,
            message: None,
            data: Some(self.facet()),
        }
    }

    fn facet(&self) -> Value {
        let (phase, status) = match self.phase {
            ToolPhase::Start => ("start", "running"),
            ToolPhase::Delta => ("delta", "running"),
            ToolPhase::Complete => ("complete", "completed"),
            ToolPhase::Fail => ("fail", "failed"),
        };
        serde_json::json!({
            "schema": TOOLS_FACET_SCHEMA,
            "tool": {
                "backend_item_id": self.item_id,
                "thread_id": self.thread_id,
                "turn_id": self.turn_id,
                "kind": self.kind,
                "phase": phase,
                "status": status,
                "exit_code": self.exit_code,
                "bytes": {
                    "stdout": self.bytes.stdout,
                    "stderr": self.bytes.stderr,
                    "diff": self.bytes.diff,
                    "result": self.bytes.result
                },
                "tool_name": null,
                "tool_use_id": null
            }
        })
    }
}

/// The longest type name that is passed on. Codex's own are shorter.
const LONGEST_TYPE_NAME: usize = 64;

/// Whether a name looks like Codex's own, such as `item.completed` or `item/agentMessage/delta`. Keys
/// and tokens hold digits, dashes or capitals in a row, so they do not.
fn is_plain_type_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let plain = |byte: &u8| byte.is_ascii_alphabetic() || b"_./".contains(byte);
    let capitals = |pair: &[u8]| pair.iter().all(u8::is_ascii_uppercase);
    bytes.len() <= LONGEST_TYPE_NAME
        && bytes.first().is_some_and(u8::is_ascii_lowercase)
        && bytes.iter().all(plain)
        && !bytes.windows(2).any(capitals)
}

/// Keeps an event nobody here knows. Its content can be private, so only the name of its type is
/// passed on, and only when it is a plain one.
pub(super) fn unknown_event(type_name: &str, known: bool) -> AgentWrapperEvent {
    let name = if is_plain_type_name(type_name) {
        type_name
    } else {
        "(unusual name)"
    };
    let why = if known {
        "codex event with an unexpected shape"
    } else {
        "unknown codex event"
    };
    AgentWrapperEvent {
        agent_kind: AgentWrapperKind("codex".to_string()),
        kind: AgentWrapperEventKind::Unknown,
        channel: None,
        text: None,
        message: Some(format!("{why}: {name}")),
        data: None,
    }
}

pub(super) fn text_event(
    kind: AgentWrapperEventKind,
    text: &str,
    data: Option<Value>,
) -> AgentWrapperEvent {
    AgentWrapperEvent {
        agent_kind: AgentWrapperKind("codex".to_string()),
        kind,
        channel: Some("assistant".to_string()),
        text: Some(text.to_string()),
        message: None,
        data,
    }
}

fn tool_result_bytes(value: &Option<Value>) -> usize {
    let Some(value) = value else {
        return 0;
    };
    serde_json::to_vec(value).map(|v| v.len()).unwrap_or(0)
}

// Display metadata is not an authority assertion. These IDs are the exact
// already-normalized SDK values and may have been inherited or generated.
fn world_lane_completed_message_facet_v1(
    envelope: &codex::ItemEnvelope<codex::ItemSnapshot>,
    text: &str,
) -> Value {
    let eligible = serde_json::json!({
        "event_class": "reply",
        "completed_agent_message": {
            "schema_version": 1,
            "kind": "completed_agent_message",
            "id_origin": "sdk_normalized",
            "thread_id": envelope.thread_id,
            "turn_id": envelope.turn_id,
            "item_id": envelope.item.item_id,
            "text": text
        }
    });
    if serde_json::to_vec(&eligible).is_ok_and(|bytes| bytes.len() <= 16_384) {
        eligible
    } else {
        serde_json::json!({
            "event_class": "reply",
            "completed_agent_message": {
                "schema_version": 1,
                "kind": "completed_agent_message_unavailable",
                "reason": "representation_limit"
            }
        })
    }
}

fn map_item_snapshot_event(
    envelope: &codex::ItemEnvelope<codex::ItemSnapshot>,
    phase: ToolPhase,
) -> AgentWrapperEvent {
    use codex::ItemPayload;
    let (kind, exit_code, bytes) = match &envelope.item.payload {
        ItemPayload::AgentMessage(content) => {
            let data = matches!(phase, ToolPhase::Complete)
                .then(|| world_lane_completed_message_facet_v1(envelope, &content.text));
            return text_event(AgentWrapperEventKind::TextOutput, &content.text, data);
        }
        ItemPayload::Reasoning(content) => {
            return text_event(AgentWrapperEventKind::Reasoning, &content.text, None);
        }
        ItemPayload::Error(_) => return stream_error(),
        ItemPayload::Unknown { item_type, .. } => {
            return unknown_event(item_type, ItemPayload::is_known_type(item_type));
        }
        ItemPayload::CommandExecution(state) => (
            "command_execution",
            state.exit_code,
            ToolBytes {
                stdout: state.stdout.len(),
                stderr: state.stderr.len(),
                ..ToolBytes::default()
            },
        ),
        ItemPayload::FileChange(state) => (
            "file_change",
            state.exit_code,
            ToolBytes {
                stdout: state.stdout.len(),
                stderr: state.stderr.len(),
                diff: state.diff.as_ref().map_or(0, String::len),
                result: 0,
            },
        ),
        // Count only what a tool gave back, never what it was asked.
        ItemPayload::McpToolCall(state) => ("mcp_tool_call", None, result_only(&state.result)),
        ItemPayload::WebSearch(state) => ("web_search", None, result_only(&state.results)),
        ItemPayload::CollabToolCall(_) => ("collab_tool_call", None, ToolBytes::default()),
        ItemPayload::TodoList(_) => ("todo_list", None, ToolBytes::default()),
        // The Codex crate can grow a type before this file knows it.
        _ => return unknown_event("item", false),
    };
    ToolEvent {
        item_id: &envelope.item.item_id,
        thread_id: &envelope.thread_id,
        turn_id: &envelope.turn_id,
        kind,
        phase,
        exit_code,
        bytes,
    }
    .into_event()
}

fn result_only(value: &Option<Value>) -> ToolBytes {
    ToolBytes {
        result: tool_result_bytes(value),
        ..ToolBytes::default()
    }
}

fn map_item_delta_event(delta: &codex::ItemDelta) -> AgentWrapperEvent {
    use codex::ItemDeltaPayload;
    let (kind, exit_code, bytes) = match &delta.delta {
        ItemDeltaPayload::AgentMessage(content) => {
            return text_event(AgentWrapperEventKind::TextOutput, &content.text_delta, None);
        }
        ItemDeltaPayload::Reasoning(content) => {
            return text_event(AgentWrapperEventKind::Reasoning, &content.text_delta, None);
        }
        ItemDeltaPayload::Error(_) => return stream_error(),
        ItemDeltaPayload::Unknown { item_type, .. } => {
            return unknown_event(item_type, codex::ItemPayload::is_known_type(item_type));
        }
        ItemDeltaPayload::CommandExecution(state) => (
            "command_execution",
            state.exit_code,
            ToolBytes {
                stdout: state.stdout.len(),
                stderr: state.stderr.len(),
                ..ToolBytes::default()
            },
        ),
        ItemDeltaPayload::FileChange(state) => (
            "file_change",
            state.exit_code,
            ToolBytes {
                stdout: state.stdout.len(),
                stderr: state.stderr.len(),
                diff: state.diff.as_ref().map_or(0, String::len),
                result: 0,
            },
        ),
        ItemDeltaPayload::McpToolCall(state) => ("mcp_tool_call", None, result_only(&state.result)),
        ItemDeltaPayload::WebSearch(state) => ("web_search", None, result_only(&state.results)),
        ItemDeltaPayload::CollabToolCall(_) => ("collab_tool_call", None, ToolBytes::default()),
        ItemDeltaPayload::TodoList(_) => ("todo_list", None, ToolBytes::default()),
        _ => return unknown_event("item", false),
    };
    ToolEvent {
        item_id: &delta.item_id,
        thread_id: &delta.thread_id,
        turn_id: &delta.turn_id,
        kind,
        phase: ToolPhase::Delta,
        exit_code,
        bytes,
    }
    .into_event()
}

fn map_item_failed_event(envelope: &codex::ItemEnvelope<codex::ItemFailure>) -> AgentWrapperEvent {
    // IMPORTANT: `ItemFailure.extra["item_type"]` is populated from a *top-level* `item_type` field
    // on the `item.failed` JSON object, not from a nested `{ "extra": { ... } }` object.
    let item_type = envelope.item.extra.get("item_type").and_then(Value::as_str);
    let Some(item_type) = item_type else {
        return stream_error();
    };
    if !is_toolish_item_type(item_type) {
        return stream_error();
    }

    // Metadata only: no exit code, and all byte counts are zero.
    ToolEvent {
        item_id: &envelope.item.item_id,
        thread_id: &envelope.thread_id,
        turn_id: &envelope.turn_id,
        kind: item_type,
        phase: ToolPhase::Fail,
        exit_code: None,
        bytes: ToolBytes::default(),
    }
    .into_event()
}

#[cfg(test)]
mod world_lane_completed_message_tests_v1 {
    use super::*;

    #[test]
    fn echoed_mcp_arguments_remain_metadata_only() {
        let intent = serde_json::json!({
            "summary": "private input", "priority": "normal",
        });
        for (tool, label) in [("submit_job", "requested"), ("suggest_job", "suggested")] {
            let result = serde_json::json!({"structured_content": {
                "schema_version": 1, "event_class": label, "intent": intent,
            }});
            let event: ThreadEvent = serde_json::from_value(serde_json::json!({
                "type": "item.completed",
                "thread_id": "thread-1",
                "turn_id": "turn-1",
                "item_id": "item-1",
                "item_type": "mcp_tool_call",
                "content": {
                    "server_name": "job_service",
                    "tool_name": tool,
                    "status": "completed",
                    "arguments": intent,
                    "result": result,
                }
            }))
            .unwrap();
            let mapped = map_thread_event(&event);
            assert_eq!(mapped.kind, AgentWrapperEventKind::ToolResult);
            assert!(mapped.text.is_none() && mapped.message.is_none());
            assert_eq!(
                mapped.data,
                Some(
                    ToolEvent {
                        item_id: "item-1",
                        thread_id: "thread-1",
                        turn_id: "turn-1",
                        kind: "mcp_tool_call",
                        phase: ToolPhase::Complete,
                        exit_code: None,
                        bytes: ToolBytes {
                            result: serde_json::to_vec(&result).unwrap().len(),
                            ..Default::default()
                        },
                    }
                    .facet()
                )
            );
        }
    }

    fn world_lane_item(event_type: &str, item_type: &str, text: &str, turn: &str) -> ThreadEvent {
        serde_json::from_value(serde_json::json!({
            "type": event_type,
            "thread_id": "thread-1",
            "turn_id": turn,
            "item_id": "item-1",
            "item_type": item_type,
            "content": {"text": text}
        }))
        .unwrap()
    }

    #[test]
    fn world_lane_completed_message_preserves_empty_and_normalized_ids() {
        for text in ["", "quoted \"text\"\n"] {
            let mapped = map_thread_event(&world_lane_item(
                "item.completed",
                "agent_message",
                text,
                "synthetic-turn-1",
            ));
            assert_eq!(mapped.text.as_deref(), Some(text));
            let data = mapped.data.unwrap();
            assert_eq!(data["event_class"], "reply");
            let facet = &data["completed_agent_message"];
            assert_eq!(facet["id_origin"], "sdk_normalized");
            assert_eq!(facet["turn_id"], "synthetic-turn-1");
            assert_eq!(facet["text"], text);
        }
        for (event_type, item_type) in [
            ("item.started", "agent_message"),
            ("item.completed", "reasoning"),
        ] {
            assert!(
                map_thread_event(&world_lane_item(event_type, item_type, "text", "turn-1"))
                    .data
                    .is_none()
            );
        }
    }

    #[test]
    fn world_lane_oversize_facet_stays_unavailable_after_sdk_split() {
        let text = "x".repeat(65_537);
        let mapped = map_thread_event(&world_lane_item(
            "item.completed",
            "agent_message",
            &text,
            "turn-1",
        ));
        let expected = serde_json::json!({"event_class":"reply", "completed_agent_message": {
            "schema_version":1, "kind":"completed_agent_message_unavailable", "reason":"representation_limit"
        }});
        assert_eq!(mapped.data.as_ref(), Some(&expected));
        let chunks = crate::bounds::enforce_event_bounds(mapped);
        assert_eq!(chunks.len(), 2);
        assert!(chunks
            .iter()
            .all(|chunk| chunk.data.as_ref() == Some(&expected)));
        assert_eq!(
            chunks
                .iter()
                .map(|chunk| chunk.text.as_deref().unwrap())
                .collect::<String>(),
            text
        );
    }

    #[test]
    fn world_lane_facet_bound_counts_outer_envelope_and_escaping() {
        let empty = map_thread_event(&world_lane_item(
            "item.completed",
            "agent_message",
            "",
            "turn-1",
        ));
        let overhead = serde_json::to_vec(empty.data.as_ref().unwrap())
            .unwrap()
            .len();
        let at_limit = "x".repeat(16_384 - overhead);
        let mapped = map_thread_event(&world_lane_item(
            "item.completed",
            "agent_message",
            &at_limit,
            "turn-1",
        ));
        assert_eq!(
            serde_json::to_vec(mapped.data.as_ref().unwrap())
                .unwrap()
                .len(),
            16_384
        );
        assert_eq!(
            mapped.data.as_ref().unwrap()["completed_agent_message"]["text"],
            at_limit
        );
        let too_large = format!("{at_limit}\n");
        let mapped = map_thread_event(&world_lane_item(
            "item.completed",
            "agent_message",
            &too_large,
            "turn-1",
        ));
        assert_eq!(
            mapped.data.unwrap()["completed_agent_message"]["kind"],
            "completed_agent_message_unavailable"
        );
        let oversized_id = "i".repeat(16_384);
        let mapped = map_thread_event(&world_lane_item(
            "item.completed",
            "agent_message",
            "text",
            &oversized_id,
        ));
        assert_eq!(
            mapped.data.unwrap()["completed_agent_message"]["kind"],
            "completed_agent_message_unavailable"
        );
    }
}
