//! Claude Code's output lines as events of the shared API.
use std::collections::HashMap;

use claude_code::ClaudeStreamJsonEvent as Event;
use serde_json::Value;

use super::super::{
    events,
    tool_contents::{add, Contents},
    tool_events::{ToolBytes, ToolEvent, ToolPhase, ToolStatus},
};
use super::{tools, AGENT_KIND, CAP_SESSION_HANDLE_V1};
use crate::{AgentWrapperEvent, AgentWrapperEventKind as Kind};

/// Lines Claude Code tells about itself, by the names in the program of 2.1.274. They are status, and
/// anything else is unknown.
const STATUS_TYPES: &[&str] = &[
    "auth_status",
    "conversation_reset",
    "keep_alive",
    "prompt_suggestion",
    "rate_limit_event",
    "tool_progress",
    "tool_use_summary",
];
const SYSTEM_SUBTYPES: &[&str] = &[
    "agents_killed",
    "api_error",
    "api_retry",
    "away_summary",
    "background_tasks_changed",
    "cloud_session_delta",
    "commands_changed",
    "compact_boundary",
    "control_request_progress",
    "elicitation_complete",
    "feedback_draft_queued",
    "file_snapshot",
    "files_persisted",
    "hook_progress",
    "hook_response",
    "hook_started",
    "informational",
    "local_command_output",
    "memory_recall",
    "memory_saved",
    "mirror_error",
    "model_consent_fallback",
    "model_fallback",
    "model_refusal_no_fallback",
    "notification",
    "permission_denied",
    "permission_retry",
    "plugin_install",
    "post_turn_summary",
    "scheduled_task_fire",
    "session_state_changed",
    "status",
    "stop_hook_summary",
    "task_notification",
    "task_progress",
    "task_started",
    "task_summary",
    "task_updated",
    "thinking",
    "thinking_tokens",
    "turn_duration",
    "turn_handoff_available",
    "turn_preempted",
    "vcs_state_changed",
    "worker_shutting_down",
];
/// The frame around the pieces of a message. The whole message comes on a line of its own.
const STREAM_FRAME: &[&str] = &[
    "message_start",
    "content_block_start",
    "content_block_stop",
    "message_delta",
    "message_stop",
    "ping",
    "error",
];

/// Remembers what later lines need: Claude Code prints a text in pieces and then whole, and the result
/// of a tool without the tool's name.
#[derive(Debug, Default)]
pub(super) struct Mapper {
    /// The limit for what goes in and out of a tool, if the run asked for it.
    pub(super) contents: Option<usize>,
    text: String,
    thinking: String,
    open_calls: HashMap<String, String>,
}

pub(super) fn is_from_sub_agent(message: &Value) -> bool {
    !message["parent_tool_use_id"].is_null()
}

impl Mapper {
    pub(super) fn map(&mut self, event: &Event) -> Vec<AgentWrapperEvent> {
        match event {
            Event::SystemInit { .. } => vec![status_event(Some("system init".into()))],
            Event::SystemOther { subtype, .. } if SYSTEM_SUBTYPES.contains(&subtype.as_str()) => {
                vec![status_event(Some(format!("system {subtype}")))]
            }
            Event::SystemOther { subtype, .. } => {
                vec![unknown(&format!("system/{subtype}"), false)]
            }
            Event::ResultSuccess { .. } => vec![status_event(Some("result success".into()))],
            // Why the run failed is said once, as its last event.
            Event::ResultError { .. } => vec![status_event(Some("result error".into()))],
            // The text is the provider's own, and can hold a credential.
            Event::AssistantMessage { raw, .. } if !raw["error"].is_null() => {
                vec![status_event(Some("model request failed".into()))]
            }
            Event::AssistantMessage { raw, .. } | Event::UserMessage { raw, .. } => {
                self.message(raw)
            }
            Event::StreamEvent { stream, raw, .. } => {
                if is_from_sub_agent(raw) {
                    Vec::new()
                } else {
                    self.piece(&stream.event_type, &stream.raw)
                }
            }
            Event::Unknown { raw, .. } => {
                let name = raw["type"].as_str().unwrap_or_default();
                if STATUS_TYPES.contains(&name) {
                    vec![status_event(Some(name.into()))]
                } else {
                    vec![unknown(name, false)]
                }
            }
        }
    }

    /// Text and reasoning as they are being written.
    fn piece(&mut self, event_type: &str, piece: &Value) -> Vec<AgentWrapperEvent> {
        if event_type != "content_block_delta" {
            if matches!(event_type, "message_start" | "content_block_start") {
                self.text.clear();
                self.thinking.clear();
            }
            if STREAM_FRAME.contains(&event_type) {
                return Vec::new();
            }
            return vec![unknown(&format!("stream_event/{event_type}"), false)];
        }
        let delta = &piece["delta"];
        let delta_type = delta["type"].as_str().unwrap_or_default();
        let (kind, field, so_far) = match delta_type {
            "text_delta" => (Kind::TextOutput, "text", &mut self.text),
            "thinking_delta" => (Kind::Reasoning, "thinking", &mut self.thinking),
            // The whole call follows. The others are marks on a text.
            "input_json_delta" | "signature_delta" | "citations_delta" => return Vec::new(),
            _ => return vec![unknown(&format!("stream_event/{delta_type}"), false)],
        };
        let Some(text) = delta[field].as_str() else {
            return vec![unknown(&format!("stream_event/{delta_type}"), true)];
        };
        so_far.push_str(text);
        text_events(kind, text)
    }

    fn message(&mut self, raw: &Value) -> Vec<AgentWrapperEvent> {
        let outer = raw["type"].as_str().unwrap_or_default();
        let is_user = outer == "user";
        let content = &raw["message"]["content"];
        let Some(blocks) = content.as_array() else {
            return if is_user {
                vec![status_event(None)]
            } else {
                vec![unknown(outer, true)]
            };
        };
        // Beside a tool's result Claude Code says more about it, but only once for the whole line.
        let results = blocks.iter().filter(|block| block["type"] == "tool_result");
        let details = match results.count() {
            1 => &raw["tool_use_result"],
            _ => &Value::Null,
        };
        let mut mapped = Vec::new();
        for block in blocks {
            let block_type = block["type"].as_str().unwrap_or_default();
            match block_type {
                "tool_use" => mapped.push(self.call(block)),
                "tool_result" => mapped.push(self.result(block, details)),
                _ if is_user => mapped.push(status_event(None)),
                // Its answer is the result of the call that started it.
                "text" | "thinking" if is_from_sub_agent(raw) => {
                    mapped.push(status_event(Some("sub-agent message".into())));
                }
                "text" => match block["text"].as_str() {
                    Some(text) => {
                        mapped.extend(text_events(Kind::TextOutput, rest(&mut self.text, text)))
                    }
                    None => mapped.push(unknown("assistant/text", true)),
                },
                "thinking" => match block["thinking"].as_str() {
                    Some(text) => {
                        mapped.extend(text_events(Kind::Reasoning, rest(&mut self.thinking, text)))
                    }
                    None => mapped.push(unknown("assistant/thinking", true)),
                },
                "redacted_thinking" => mapped.push(status_event(Some("redacted thinking".into()))),
                _ => mapped.push(unknown(&format!("{outer}/{block_type}"), false)),
            }
        }
        mapped
    }

    fn call(&mut self, block: &Value) -> AgentWrapperEvent {
        let name = block["name"].as_str();
        let id = block["id"].as_str();
        if let (Some(id), Some(name)) = (id, name) {
            self.open_calls.insert(id.to_string(), name.to_string());
        }
        let kind = tools::kind(name.unwrap_or_default());
        let event = ToolEvent {
            agent: AGENT_KIND,
            item_id: id,
            thread_id: None,
            turn_id: None,
            kind,
            name: name.map(str::to_string),
            phase: ToolPhase::Start,
            status: ToolStatus::Running,
            exit_code: None,
            bytes: ToolBytes::default(),
        };
        self.with_contents(event, || tools::input(kind, &block["input"]))
    }

    fn result(&mut self, block: &Value, details: &Value) -> AgentWrapperEvent {
        let id = block["tool_use_id"].as_str();
        let name = id.and_then(|id| self.open_calls.remove(id));
        let kind = tools::kind(name.as_deref().unwrap_or_default());
        let done = tools::finished(kind, block, details);
        let event = ToolEvent {
            agent: AGENT_KIND,
            item_id: id,
            thread_id: None,
            turn_id: None,
            kind,
            name,
            phase: ToolPhase::Complete,
            status: done.status,
            exit_code: done.exit_code,
            bytes: done.bytes,
        };
        self.with_contents(event, || done.contents)
    }

    fn with_contents(
        &self,
        event: ToolEvent<'_>,
        contents: impl FnOnce() -> Contents,
    ) -> AgentWrapperEvent {
        let mut event = event.into_event();
        if let Some(limit) = self.contents {
            add(&mut event, contents(), limit);
        }
        event
    }
}

/// What of a whole text the caller has not seen in pieces. When the pieces were of something else, for
/// example because one was lost, it is all of it: better twice than never.
fn rest<'a>(so_far: &mut String, whole: &'a str) -> &'a str {
    let seen = std::mem::take(so_far);
    whole.strip_prefix(seen.as_str()).unwrap_or(whole)
}

fn text_events(kind: Kind, text: &str) -> Vec<AgentWrapperEvent> {
    if text.is_empty() {
        return Vec::new();
    }
    vec![events::text(AGENT_KIND, kind, text, None)]
}

fn unknown(name: &str, known: bool) -> AgentWrapperEvent {
    events::unknown(AGENT_KIND, name, known)
}

pub(super) fn session_handle_facet(session_id: &str) -> Value {
    serde_json::json!({
        "schema": CAP_SESSION_HANDLE_V1,
        "session": { "id": session_id },
    })
}

pub(super) fn status_event(message: Option<String>) -> AgentWrapperEvent {
    events::status(AGENT_KIND, message)
}

pub(super) fn error_event(message: String) -> AgentWrapperEvent {
    events::error(AGENT_KIND, message)
}
