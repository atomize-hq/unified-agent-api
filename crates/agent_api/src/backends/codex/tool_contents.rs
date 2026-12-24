//! What went into a tool call and what came out, for a run that asked for it.
//!
//! Everything else about a tool is mapped without its contents. They are added here and nowhere else,
//! so a run that did not ask cannot get them.
use codex::{ItemDeltaPayload, ItemPayload, ThreadEvent};
use serde_json::Value;

use crate::{AgentWrapperError, AgentWrapperEvent, AgentWrapperEventKind, AgentWrapperRunRequest};

pub(super) const EXT_TOOLS_CONTENTS_V1: &str = "agent_api.tools.contents.v1";
const DEFAULT_BYTES: usize = 16 * 1024;
/// An event may hold an input and a result, and one over 64 KiB loses all its data.
const MOST_BYTES: usize = 24 * 1024;

/// The limit for each input and each result, or `None` when the run did not ask for them.
pub(super) fn requested(
    request: &AgentWrapperRunRequest,
) -> Result<Option<usize>, AgentWrapperError> {
    let Some(value) = request.extensions.get(EXT_TOOLS_CONTENTS_V1) else {
        return Ok(None);
    };
    let limit = match value {
        Value::Bool(on) => Some(on.then_some(DEFAULT_BYTES)),
        Value::Object(options) if options.len() == 1 => options
            .get("max_bytes")
            .and_then(Value::as_u64)
            .and_then(|bytes| usize::try_from(bytes).ok())
            .filter(|bytes| (1..=MOST_BYTES).contains(bytes))
            .map(Some),
        _ => None,
    };
    limit.ok_or_else(|| AgentWrapperError::InvalidRequest {
        message: format!("invalid {EXT_TOOLS_CONTENTS_V1}"),
    })
}

/// How one run wants them.
#[derive(Clone, Debug, Default)]
pub(super) struct ToolContents {
    pub(super) limit: Option<usize>,
    /// The calls of this MCP server are observed privately, so they never show their contents here.
    pub(super) private_mcp_server: Option<String>,
}

#[derive(Default)]
struct Contents {
    input: Option<String>,
    output: Option<String>,
}

impl ToolContents {
    pub(super) fn add_from_exec(&self, event: &mut AgentWrapperEvent, source: &ThreadEvent) {
        let Some(limit) = self.limit else { return };
        let found = match source {
            ThreadEvent::ItemStarted(envelope) | ThreadEvent::ItemCompleted(envelope) => {
                self.of_item(&envelope.item.payload)
            }
            ThreadEvent::ItemDelta(delta) => match &delta.delta {
                ItemDeltaPayload::TodoList(state) => {
                    same(value_text(&serde_json::json!(state.items)))
                }
                _ => return,
            },
            _ => return,
        };
        add(event, found, limit);
    }

    pub(super) fn add_from_app_server(
        &self,
        event: &mut AgentWrapperEvent,
        method: &str,
        params: &Value,
    ) {
        let Some(limit) = self.limit else { return };
        let found = match method {
            "item/started" | "item/completed" => self.of_app_server_item(&params["item"]),
            "turn/plan/updated" => same(value_text(&params["plan"])),
            _ => return,
        };
        add(event, found, limit);
    }

    fn is_private(&self, server: Option<&str>) -> bool {
        self.private_mcp_server.is_some() && self.private_mcp_server.as_deref() == server
    }

    fn of_item(&self, item: &ItemPayload) -> Contents {
        match item {
            ItemPayload::CommandExecution(state) => Contents {
                input: some_text(&state.command),
                output: some_text(&format!("{}{}", state.stdout, state.stderr)),
            },
            ItemPayload::FileChange(state) if !state.changes.is_empty() => {
                same(value_text(&serde_json::json!(state.changes)))
            }
            ItemPayload::McpToolCall(state) if !self.is_private(Some(&state.server_name)) => {
                Contents {
                    input: state.arguments.as_ref().and_then(value_text),
                    output: first(state.result.as_ref(), state.extra.get("error")),
                }
            }
            ItemPayload::WebSearch(state) => Contents {
                input: some_text(&state.query),
                output: state.results.as_ref().and_then(value_text),
            },
            ItemPayload::CollabToolCall(state) => Contents {
                input: state.prompt.as_deref().and_then(some_text),
                output: (!state.agents_states.is_empty())
                    .then(|| value_text(&serde_json::json!(state.agents_states)))
                    .flatten(),
            },
            ItemPayload::TodoList(state) => same(value_text(&serde_json::json!(state.items))),
            _ => Contents::default(),
        }
    }

    fn of_app_server_item(&self, item: &Value) -> Contents {
        let text = |field: &str| item[field].as_str().and_then(some_text);
        match item["type"].as_str() {
            Some("commandExecution") => Contents {
                input: text("command"),
                output: text("aggregatedOutput"),
            },
            Some("fileChange") => same(value_text(&item["changes"])),
            Some("mcpToolCall") if !self.is_private(item["server"].as_str()) => Contents {
                input: value_text(&item["arguments"]),
                output: first(item.get("result"), item.get("error")),
            },
            Some("webSearch") => Contents {
                input: text("query"),
                output: value_text(&item["results"]),
            },
            Some("collabAgentToolCall") => Contents {
                input: text("prompt"),
                output: value_text(&item["agentsStates"]),
            },
            _ => Contents::default(),
        }
    }
}

/// A list that is both what was asked and what is there at the end.
fn same(text: Option<String>) -> Contents {
    Contents {
        input: text.clone(),
        output: text,
    }
}

fn first(result: Option<&Value>, error: Option<&Value>) -> Option<String> {
    let result = result.and_then(value_text);
    result.or_else(|| error.and_then(value_text))
}

fn some_text(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

/// Text stays as it is. Everything else is given as JSON.
fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => some_text(text),
        Value::Object(map) if map.is_empty() => None,
        Value::Array(list) if list.is_empty() => None,
        other => Some(other.to_string()),
    }
}

fn add(event: &mut AgentWrapperEvent, found: Contents, limit: usize) {
    let is_result = match event.kind {
        AgentWrapperEventKind::ToolCall => false,
        AgentWrapperEventKind::ToolResult => true,
        _ => return,
    };
    let Some(tool) = event.data.as_mut().and_then(|data| data.get_mut("tool")) else {
        return;
    };
    let (field, text) = if is_result {
        ("output", found.output)
    } else {
        ("input", found.input)
    };
    if let Some(text) = text {
        let kept = cut(&text, limit);
        tool[field] = serde_json::json!({"text": kept, "truncated": kept.len() < text.len()});
    }
}

/// The longest start of `text` that takes at most `limit` bytes inside a JSON string.
fn cut(text: &str, limit: usize) -> &str {
    let mut used = 0;
    for (at, letter) in text.char_indices() {
        used += match letter {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
            '\0'..='\u{1f}' => 6,
            _ => letter.len_utf8(),
        };
        if used > limit {
            return &text[..at];
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(value: Value) -> Result<Option<usize>, AgentWrapperError> {
        requested(&AgentWrapperRunRequest {
            extensions: [(EXT_TOOLS_CONTENTS_V1.to_string(), value)].into(),
            ..Default::default()
        })
    }

    #[test]
    fn only_the_documented_values_are_accepted() {
        assert_eq!(requested(&Default::default()).unwrap(), None);
        assert_eq!(asked(serde_json::json!(false)).unwrap(), None);
        assert_eq!(asked(serde_json::json!(true)).unwrap(), Some(DEFAULT_BYTES));
        assert_eq!(asked(serde_json::json!({"max_bytes":1})).unwrap(), Some(1));
        assert_eq!(
            asked(serde_json::json!({"max_bytes":MOST_BYTES})).unwrap(),
            Some(MOST_BYTES)
        );
        for bad in [
            serde_json::json!(null),
            serde_json::json!("SECRET"),
            serde_json::json!(1),
            serde_json::json!({}),
            serde_json::json!({"max_bytes":0}),
            serde_json::json!({"max_bytes":MOST_BYTES + 1}),
            serde_json::json!({"max_bytes":-1}),
            serde_json::json!({"max_bytes":1.5}),
            serde_json::json!({"max_bytes":true}),
            serde_json::json!({"max_bytes":1,"SECRET":1}),
        ] {
            let error = asked(bad.clone()).unwrap_err().to_string();
            assert!(
                error.ends_with("invalid agent_api.tools.contents.v1"),
                "{bad}: {error}"
            );
        }
    }

    #[test]
    fn the_limit_counts_the_encoded_text() {
        let encoded = |text: &str| serde_json::to_string(text).unwrap().len() - 2;
        for text in [
            "plain text",
            "a\"b\\c\nd\te\u{1}f\u{8}\u{c}\r",
            "éé日本🦀🦀",
        ] {
            assert_eq!(cut(text, encoded(text)), text);
            for limit in 0..encoded(text) {
                let kept = cut(text, limit);
                assert!(text.starts_with(kept) && encoded(kept) <= limit, "{limit}");
                let next = text[kept.len()..].chars().next().unwrap();
                assert!(encoded(&format!("{kept}{next}")) > limit, "{limit}");
            }
        }
    }

    /// The worst case of both limits together still fits into one event.
    #[test]
    fn the_longest_contents_do_not_cost_an_event_its_data() {
        let contents = ToolContents {
            limit: Some(MOST_BYTES),
            private_mcp_server: None,
        };
        let params = serde_json::json!({"threadId":"t","turnId":"u","item":{"id":"i","type":"commandExecution",
            "status":"completed","command":"x","aggregatedOutput":"\u{1}\"é".repeat(20_000)}});
        let mut event =
            super::super::fork::map_app_server_notification("item/completed", &params).unwrap();
        contents.add_from_app_server(&mut event, "item/completed", &params);
        let [event] = crate::bounds::enforce_event_bounds(event)
            .try_into()
            .unwrap();
        let output = &event.data.unwrap()["tool"]["output"];
        assert_eq!(output["truncated"], true);
        let size = serde_json::to_string(&output["text"]).unwrap().len();
        assert!((MOST_BYTES - 6..=MOST_BYTES + 2).contains(&size), "{size}");
    }
}
