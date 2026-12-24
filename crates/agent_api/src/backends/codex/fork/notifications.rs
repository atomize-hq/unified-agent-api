//! What the messages of `codex app-server` mean to a caller.
use super::super::mapping::{text_event, unknown_event, ToolBytes, ToolEvent, ToolPhase};
use super::{error_event, status_event, AgentWrapperEvent, AgentWrapperEventKind, Value};

/// Sent on every fork: this crate still asks for the whole history. Any other notice is news.
const KNOWN_DEPRECATION: &str = "Full-history hydration is deprecated for paginated threads; use \
     `excludeTurns: true`, then page with `thread/turns/list` and `thread/items/list`.";

/// The key the broker adds to its own copy of a plan, because Codex has no item for it.
pub(super) const PLAN_PHASE: &str = "phase";

/// Known messages that tell a caller nothing. Add to this list only what was looked at.
pub(super) fn is_housekeeping(method: &str, params: &Value) -> bool {
    match method {
        "account/rateLimits/updated"
        | "item/reasoning/summaryPartAdded"
        | "mcpServer/startupStatus/updated"
        | "remoteControl/status/changed"
        | "thread/goal/cleared"
        | "thread/started"
        | "thread/status/changed"
        | "turn/diff/updated" => true,
        "deprecationNotice" => params["summary"] == KNOWN_DEPRECATION,
        _ => false,
    }
}

/// Messages this backend acts on or passes on. Everything else that is no housekeeping is unknown.
pub(super) fn is_known(method: &str) -> bool {
    matches!(
        method,
        "agentMessage/delta"
            | "configWarning"
            | "error"
            | "item/agentMessage/delta"
            | "item/commandExecution/outputDelta"
            | "item/completed"
            | "item/fileChange/patchUpdated"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta"
            | "item/started"
            | "reasoning/text/delta"
            | "serverRequest/resolved"
            | "thread/closed"
            | "thread/tokenUsage/updated"
            | "turn/completed"
            | "turn/plan/updated"
            | "turn/started"
            | "warning"
    )
}

/// A warning is about a whole session, or about none, so it names no turn.
pub(super) fn is_warning(method: &str) -> bool {
    matches!(method, "configWarning" | "warning")
}

/// Text of an item under way.
pub(super) fn is_text_piece(method: &str) -> bool {
    matches!(
        method,
        "item/agentMessage/delta" | "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta"
    )
}

/// The whole text of a finished item, with the method its pieces have.
pub(super) fn whole_text(item: &Value) -> Option<(&'static str, String)> {
    if item["type"] != "reasoning" {
        return None;
    }
    let joined = |field: &str| {
        let parts = item[field].as_array()?.iter().filter_map(Value::as_str);
        let text = parts.collect::<Vec<_>>().join("\n");
        (!text.is_empty()).then_some(text)
    };
    let text = joined("summary").or_else(|| joined("content"))?;
    Some(("item/reasoning/summaryTextDelta", text))
}

fn is_known_item(item_type: &str) -> bool {
    matches!(
        item_type,
        "agentMessage"
            | "collabAgentToolCall"
            | "commandExecution"
            | "fileChange"
            | "mcpToolCall"
            | "reasoning"
            | "userMessage"
            | "webSearch"
    )
}

/// `None` only for messages that this backend acts on without telling the caller.
pub(in crate::backends::codex) fn map_app_server_notification(
    method: &str,
    params: &Value,
) -> Option<AgentWrapperEvent> {
    let event =
        match method {
            "item/agentMessage/delta" | "agentMessage/delta" => delta_text(params)
                .map(|text| text_event(AgentWrapperEventKind::TextOutput, text, None)),
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => delta_text(params)
                .map(|text| text_event(AgentWrapperEventKind::Reasoning, text, None)),
            "reasoning/text/delta" => params["content"]["text"]
                .as_str()
                .or_else(|| params["text"].as_str())
                .or_else(|| params.as_str())
                .map(|text| text_event(AgentWrapperEventKind::Reasoning, text, None)),
            "turn/started" | "turn/completed" => Some(status_event(None)),
            // Codex's own words can hold anything, so only what they are about is passed on.
            "configWarning" => Some(status_event(Some(
                "codex configuration warning (details redacted)".into(),
            ))),
            "warning" => Some(status_event(Some(
                "codex warning (details redacted)".into(),
            ))),
            "item/started" => item_event(params, ToolPhase::Start),
            "item/completed" => item_event(params, ToolPhase::Complete),
            "item/commandExecution/outputDelta" => command_output(params),
            "turn/plan/updated" => plan_event(params),
            // DEF-03: backend messages can contain credentials even when retrying.
            "error" => Some(if params["willRetry"] == true {
                status_event(Some(
                    "codex app-server retrying after error (details redacted)".into(),
                ))
            } else {
                error_event("codex app-server error (details redacted)".into())
            }),
            "item/fileChange/patchUpdated"
            | "serverRequest/resolved"
            | "thread/closed"
            | "thread/tokenUsage/updated" => return None,
            _ if is_housekeeping(method, params) => return None,
            _ => None,
        };
    Some(event.unwrap_or_else(|| unknown_event(method, is_known(method))))
}

fn delta_text(params: &Value) -> Option<&str> {
    params["delta"].as_str().or_else(|| params.as_str())
}

/// The names of a field, in the spelling of 0.156.1 and in the older one.
fn either<'a>(params: &'a Value, new: &str, old: &str) -> Option<&'a str> {
    params[new].as_str().or_else(|| params[old].as_str())
}

fn item_event(params: &Value, phase: ToolPhase) -> Option<AgentWrapperEvent> {
    let item = &params["item"];
    let kind = item["type"].as_str().or(params["item_type"].as_str())?;
    if item.is_object() && !is_known_item(kind) {
        return Some(unknown_event(kind, false));
    }
    let event = ToolEvent {
        item_id: item["id"].as_str().or(params["item_id"].as_str())?,
        thread_id: either(params, "threadId", "thread_id")?,
        turn_id: either(params, "turnId", "turn_id")?,
        kind,
        phase,
        exit_code: None,
        bytes: ToolBytes::default(),
    };
    Some(event.into_event())
}

/// How much a running command printed since the last message.
fn command_output(params: &Value) -> Option<AgentWrapperEvent> {
    let event = ToolEvent {
        item_id: params["itemId"].as_str()?,
        thread_id: params["threadId"].as_str()?,
        turn_id: params["turnId"].as_str()?,
        kind: "commandExecution",
        phase: ToolPhase::Delta,
        exit_code: None,
        bytes: ToolBytes {
            stdout: params["delta"].as_str()?.len(),
            ..ToolBytes::default()
        },
    };
    Some(event.into_event())
}

/// The to-do list of a turn. Codex gives it no id on this route, so it gets one from its turn.
fn plan_event(params: &Value) -> Option<AgentWrapperEvent> {
    params["plan"].as_array()?;
    let turn_id = params["turnId"].as_str()?;
    let event = ToolEvent {
        item_id: &format!("{turn_id}:todo_list"),
        thread_id: params["threadId"].as_str()?,
        turn_id,
        kind: "todo_list",
        phase: match params[PLAN_PHASE].as_str() {
            Some("complete") => ToolPhase::Complete,
            Some("delta") => ToolPhase::Delta,
            _ => ToolPhase::Start,
        },
        exit_code: None,
        bytes: ToolBytes::default(),
    };
    Some(event.into_event())
}

pub(in crate::backends::codex) fn is_approval_request_notification(
    method: &str,
    params: &Value,
) -> bool {
    if matches!(
        method,
        "item/commandExecution/requestApproval"
            | "item/fileChange/requestApproval"
            | "item/permissions/requestApproval"
            | "execCommandApproval"
            | "applyPatchApproval"
    ) {
        return true;
    }
    if method != "codex/event" {
        return false;
    }

    let payload = params.get("msg").unwrap_or(params);
    let payload = match payload.as_object() {
        Some(payload) => payload,
        None => return false,
    };

    let event_type = payload.get("type").and_then(Value::as_str);
    if !matches!(event_type, Some("approval_required" | "approval")) {
        return false;
    }

    let approval_id = payload
        .get("approval_id")
        .or_else(|| payload.get("id"))
        .and_then(Value::as_str);
    approval_id.is_some_and(|id| !id.trim().is_empty())
}
