//! What Codex gives of a tool's input and result.
use codex::{ItemDeltaPayload, ItemPayload, ThreadEvent};
use serde_json::Value;

use super::super::tool_contents::{add, some_text, value_text, Contents};
use crate::AgentWrapperEvent;

/// A list that is both what was asked and what is there at the end.
fn same(text: Option<String>) -> Contents {
    Contents {
        input: text.clone(),
        output: text,
    }
}

/// How one run wants them.
#[derive(Clone, Debug, Default)]
pub(super) struct ToolContents {
    pub(super) limit: Option<usize>,
    /// The calls of this MCP server are observed privately, so they never show their contents here.
    pub(super) private_mcp_server: Option<String>,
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
}

fn first(result: Option<&Value>, error: Option<&Value>) -> Option<String> {
    let result = result.and_then(value_text);
    result.or_else(|| error.and_then(value_text))
}

#[cfg(test)]
mod tests {
    use super::super::super::tool_contents::MOST_BYTES;
    use super::*;

    /// The worst case of both limits together still fits into one event.
    #[test]
    fn the_longest_contents_do_not_cost_an_event_its_data() {
        let contents = ToolContents {
            limit: Some(MOST_BYTES),
            private_mcp_server: None,
        };
        let source = serde_json::json!({"type":"item.completed","thread_id":"t","turn_id":"u",
            "item_id":"i","item_type":"command_execution",
            "content":{"command":"x","stdout":"\u{1}\"é".repeat(20_000),"exit_code":0}});
        let source: ThreadEvent = serde_json::from_value(source).unwrap();
        let mut event = super::super::mapping::map_thread_event(&source);
        contents.add_from_exec(&mut event, &source);
        let [event] = crate::bounds::enforce_event_bounds(event)
            .try_into()
            .unwrap();
        let output = &event.data.unwrap()["tool"]["output"];
        assert_eq!(output["truncated"], true);
        let size = serde_json::to_string(&output["text"]).unwrap().len();
        assert!((MOST_BYTES - 6..=MOST_BYTES + 2).contains(&size), "{size}");
    }
}
