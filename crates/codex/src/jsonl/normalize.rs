//! From one printed line to one event.
use crate::{
    ExecStreamError, ItemDelta, ItemDeltaPayload, ItemEnvelope, ItemPayload, ItemSnapshot,
    ItemStatus, ThreadEvent,
};

use super::StreamContext;

/// Reads one line. JSON that names its type always becomes an event: what this crate cannot read is
/// kept as unknown. Only a line that is no such JSON is an error.
pub(crate) fn normalize_thread_event(
    line: &str,
    context: &mut StreamContext,
) -> Result<ThreadEvent, ExecStreamError> {
    // Consume the one-line startup window even if this line is malformed.
    let after_thread_open = std::mem::take(&mut context.after_thread_open);
    let parse = || {
        serde_json::from_str::<serde_json::Value>(line).map_err(|source| ExecStreamError::Parse {
            line: line.to_string(),
            source,
        })
    };
    let value = parse()?;

    let event_type = value
        .get("type")
        .and_then(|t| t.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| ExecStreamError::Normalize {
            line: line.to_string(),
            message: "event missing `type`".to_string(),
        })?;

    if after_thread_open && event_type == "item.completed" && is_model_metadata_fallback(line) {
        return Ok(ThreadEvent::ModelMetadataFallback);
    }
    let event = match known_event(value, &event_type, context) {
        Some(event) => event,
        None => unknown_event(parse()?, event_type, context),
    };
    context.after_thread_open = matches!(event, ThreadEvent::ThreadStarted(_));
    Ok(event)
}

/// `None` when the type is new, a field is missing, or nothing before it names the thread or turn.
fn known_event(
    mut value: serde_json::Value,
    event_type: &str,
    context: &mut StreamContext,
) -> Option<ThreadEvent> {
    match event_type {
        "thread.started" | "thread.resumed" => {
            let thread_id = extract_str_from_keys(&value, &["thread_id", "conversation_id", "id"])?;
            context.current_thread_id = Some(thread_id.to_string());
            context.current_turn_id = None;
        }
        "turn.started" => {
            let turn_id = extract_str_from_keys(&value, &["turn_id", "id"])
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    let next = context.next_synthetic_turn.max(1);
                    let id = format!("synthetic-turn-{next}");
                    context.next_synthetic_turn = next.saturating_add(1);
                    id
                });
            let thread_id = context.thread_id_of(&value)?;
            set_str(&mut value, "turn_id", turn_id.clone());
            set_str(&mut value, "thread_id", thread_id.clone());
            context.current_thread_id = Some(thread_id);
            context.current_turn_id = Some(turn_id);
        }
        "turn.completed" | "turn.failed" => {
            let turn_id = extract_str_from_keys(&value, &["turn_id", "id"])
                .map(|s| s.to_string())
                .or_else(|| context.current_turn_id.clone())?;
            let thread_id = context.thread_id_of(&value)?;
            set_str(&mut value, "turn_id", turn_id.clone());
            set_str(&mut value, "thread_id", thread_id.clone());
            context.current_turn_id = None;
            context.current_thread_id = Some(thread_id);
        }
        t if t.starts_with("item.") => {
            normalize_item_payload(&mut value, t);
            if t == "item.delta" || t == "item.updated" {
                normalize_item_delta_payload(&mut value);
            }
            let turn_id = context.turn_id_of(&value)?;
            let thread_id = context.thread_id_of(&value)?;
            set_str(&mut value, "turn_id", turn_id);
            set_str(&mut value, "thread_id", thread_id);
        }
        _ => {}
    }
    serde_json::from_value(value).ok()
}

/// Keeps what `known_event` could not read. An item that says which one it is keeps its place among
/// the other items.
fn unknown_event(
    raw: serde_json::Value,
    event_type: String,
    context: &StreamContext,
) -> ThreadEvent {
    unknown_item(&raw, &event_type, context).unwrap_or(ThreadEvent::Unknown { event_type, raw })
}

fn unknown_item(
    raw: &serde_json::Value,
    event_type: &str,
    context: &StreamContext,
) -> Option<ThreadEvent> {
    let item = raw.get("item").unwrap_or(raw);
    let item_type = extract_str(item, "item_type")
        .or_else(|| raw.get("item").and_then(|item| extract_str(item, "type")))?
        .to_string();
    let item_id = extract_str_from_keys(item, &["item_id", "id"])?.to_string();
    let (thread_id, turn_id) = (context.thread_id_of(raw)?, context.turn_id_of(raw)?);
    let kept = item.clone();
    if matches!(event_type, "item.delta" | "item.updated") {
        return Some(ThreadEvent::ItemDelta(ItemDelta {
            thread_id,
            turn_id,
            item_id,
            index: None,
            delta: ItemDeltaPayload::Unknown {
                item_type,
                raw: kept,
            },
            extra: Default::default(),
        }));
    }
    let said = item
        .get("status")
        .and_then(|status| serde_json::from_value(status.clone()).ok());
    let envelope = |missing| ItemEnvelope {
        thread_id,
        turn_id,
        item: ItemSnapshot {
            item_id,
            index: None,
            status: said.unwrap_or(missing),
            payload: ItemPayload::Unknown {
                item_type,
                raw: kept,
            },
            extra: Default::default(),
        },
    };
    match event_type {
        "item.started" | "item.created" => {
            Some(ThreadEvent::ItemStarted(envelope(ItemStatus::InProgress)))
        }
        "item.completed" => Some(ThreadEvent::ItemCompleted(envelope(ItemStatus::Completed))),
        _ => None,
    }
}

// Codex 0.156.1 emits this advisory as its first error item, before a
// turn exists. Keep every other shape on the normal item/error path.
fn is_model_metadata_fallback(line: &str) -> bool {
    // Check the original shape, including duplicate and unknown fields,
    // before item normalization can flatten or overwrite them.
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Envelope<'a> {
        r#type: &'a str,
        #[serde(borrow)]
        item: Item<'a>,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Item<'a> {
        id: &'a str,
        r#type: &'a str,
        message: &'a str,
    }

    let Ok(Envelope {
        r#type: "item.completed",
        item:
            Item {
                id: "item_0",
                r#type: "error",
                message,
            },
    }) = serde_json::from_str(line)
    else {
        return false;
    };
    let Some(model) = message.strip_prefix("Model metadata for `")
        .and_then(|rest| rest.strip_suffix(
            "` not found. Defaulting to fallback metadata; this can degrade performance and cause issues.",
        ))
    else {
        return false;
    };
    !model.is_empty()
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:".contains(&b))
}

pub(super) fn extract_str<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
}

pub(super) fn extract_str_from_keys<'a>(
    value: &'a serde_json::Value,
    keys: &[&str],
) -> Option<&'a str> {
    for key in keys {
        if let Some(found) = extract_str(value, key) {
            return Some(found);
        }
    }
    None
}

fn set_str(value: &mut serde_json::Value, key: &str, new_value: String) {
    if let Some(map) = value.as_object_mut() {
        map.insert(key.to_string(), serde_json::Value::String(new_value));
    }
}

fn normalize_item_delta_payload(value: &mut serde_json::Value) {
    let Some(map) = value.as_object_mut() else {
        return;
    };

    if !map.contains_key("delta") {
        if let Some(content) = map.remove("content") {
            map.insert("delta".to_string(), content);
        }
    }

    let Some(item_type) = map.get("item_type").and_then(|value| value.as_str()) else {
        return;
    };

    if !matches!(item_type, "agent_message" | "reasoning") {
        return;
    }

    let Some(delta) = map.get_mut("delta") else {
        return;
    };

    if let Some(text_delta) = delta.as_str() {
        *delta = serde_json::json!({ "text_delta": text_delta });
    }
}

/// The fields Codex prints next to an item's id, for the types that are nothing but such fields.
fn own_fields(item_type: &str) -> &'static [&'static str] {
    match item_type {
        "file_change" => &["changes"],
        "collab_tool_call" => &[
            "tool",
            "sender_thread_id",
            "receiver_thread_ids",
            "prompt",
            "agents_states",
        ],
        "web_search" => &["query", "action", "results"],
        "todo_list" => &["items"],
        "error" => &["message", "code"],
        _ => &[],
    }
}

fn normalize_item_payload(value: &mut serde_json::Value, event_type: &str) {
    let mut item_object = match value
        .get_mut("item")
        .and_then(|item| item.as_object_mut())
        .map(|map| map.clone())
    {
        Some(map) => map,
        None => return,
    };

    if !item_object.contains_key("item_type") {
        if let Some(item_type) = item_object.remove("type") {
            item_object.insert("item_type".to_string(), item_type);
        }
    }

    if !item_object.contains_key("content") {
        let item_type = item_object.get("item_type").and_then(|v| v.as_str());
        let own_fields = own_fields(item_type.unwrap_or_default());
        let mut content: Option<serde_json::Value> = None;
        if item_object
            .get("item_type")
            .and_then(serde_json::Value::as_str)
            == Some("mcp_tool_call")
        {
            let mut call = serde_json::Map::new();
            for field in ["server", "tool", "arguments", "result", "error"] {
                if let Some(value) = item_object.remove(field) {
                    call.insert(field.to_string(), value);
                }
            }
            if let Some(status) = item_object.get("status") {
                let status = match status.as_str() {
                    Some("in_progress") => serde_json::Value::String("running".into()),
                    _ => status.clone(),
                };
                call.insert("status".into(), status);
            }
            content = Some(serde_json::Value::Object(call));
        } else if !own_fields.is_empty() {
            // Without its first field this is no item of that type, so it stays as it is.
            if item_object.contains_key(own_fields[0]) {
                let mut own = serde_json::Map::new();
                if own_fields[0] == "query" {
                    // A web search has no status of its own.
                    let status = match item_object.get("status") {
                        Some(status) if !status.is_null() => status.clone(),
                        _ if event_type == "item.completed" => "completed".into(),
                        _ => "running".into(),
                    };
                    own.insert("status".into(), status);
                }
                for field in own_fields {
                    if let Some(value) = item_object.remove(*field) {
                        own.insert(field.to_string(), value);
                    }
                }
                content = Some(serde_json::Value::Object(own));
            }
        } else if let Some(text) = item_object.remove("text") {
            if let Some(text_str) = text.as_str() {
                content = Some(serde_json::json!({ "text": text_str }));
            } else {
                content = Some(text);
            }
        } else if let Some(command) = item_object.get("command").cloned() {
            let mut map = serde_json::Map::new();
            map.insert("command".to_string(), command);
            if let Some(stdout) = item_object.remove("aggregated_output") {
                map.insert("stdout".to_string(), stdout);
            }
            if let Some(exit_code) = item_object.remove("exit_code") {
                map.insert("exit_code".to_string(), exit_code);
            }
            if let Some(stderr) = item_object.remove("stderr") {
                map.insert("stderr".to_string(), stderr);
            }
            content = Some(serde_json::Value::Object(map));
        }

        if let Some(content_value) = content {
            item_object.insert("content".to_string(), content_value);
        }
    }

    let item_type = item_object
        .get("item_type")
        .and_then(|value| value.as_str())
        .or_else(|| item_object.get("type").and_then(|value| value.as_str()))
        .map(|value| value.to_string());

    if matches!(item_type.as_deref(), Some("agent_message" | "reasoning")) {
        if let Some(content) = item_object.get_mut("content") {
            if let Some(text) = content.as_str() {
                *content = serde_json::json!({ "text": text });
            }
        }
    }

    if let Some(root) = value.as_object_mut() {
        for (mut key, mut v) in item_object {
            if key == "type" {
                key = "item_type".to_string();
            }
            root.insert(key, v.take());
        }
        root.remove("item");
    }
}
