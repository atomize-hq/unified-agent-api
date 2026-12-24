//! The text of messages and reasoning, which Codex streams in pieces and repeats when the item ends.
use std::collections::BTreeMap;

use serde_json::Value;

/// What came last of an item's text.
struct Last {
    method: String,
    part: u64,
}

/// The items whose text already came in pieces.
#[derive(Default)]
pub(super) struct TextPieces(BTreeMap<String, Last>);

impl TextPieces {
    /// Whether the caller gets this message. Codex can stream a summary and the raw reasoning of the same
    /// item. The caller gets the kind that came first, never a mix. Parts of one kind are kept apart as
    /// they are in the finished item.
    pub(super) fn take(&mut self, method: &str, params: &mut Value) -> bool {
        let (item_type, part) = match method {
            "item/agentMessage/delta" => ("agentMessage", None),
            "item/reasoning/summaryTextDelta" => ("reasoning", params["summaryIndex"].as_u64()),
            "item/reasoning/textDelta" => ("reasoning", params["contentIndex"].as_u64()),
            _ => return true,
        };
        let Some(text) = params["delta"].as_str() else {
            return true;
        };
        if text.is_empty() {
            return false;
        }
        let part = part.unwrap_or(0);
        // Without an id, a piece counts for the next finished text of its type.
        let id = params["itemId"].as_str().filter(|id| !id.trim().is_empty());
        let id = id.unwrap_or(item_type).to_string();
        match self.0.get_mut(&id) {
            Some(last) if last.method != method => return false,
            Some(last) if last.part != part => {
                last.part = part;
                params["delta"] = format!("\n{text}").into();
            }
            Some(_) => {}
            None => {
                let method = method.to_string();
                self.0.insert(id, Last { method, part });
            }
        }
        true
    }

    /// The whole text of a finished item, with the method its pieces have. It is news only when no piece
    /// of it came.
    pub(super) fn finish(&mut self, item: &Value) -> Option<(&'static str, String)> {
        let item_type = item["type"].as_str()?;
        let mut came = item["id"]
            .as_str()
            .is_some_and(|id| self.0.remove(id).is_some());
        came |= self.0.remove(item_type).is_some();
        if came {
            return None;
        }
        match item_type {
            "agentMessage" => {
                let text = item["text"].as_str().filter(|text| !text.is_empty())?;
                Some(("item/agentMessage/delta", text.to_string()))
            }
            "reasoning" => {
                let text = joined(&item["summary"]).or_else(|| joined(&item["content"]))?;
                Some(("item/reasoning/summaryTextDelta", text))
            }
            _ => None,
        }
    }
}

fn joined(parts: &Value) -> Option<String> {
    let parts = parts.as_array()?.iter().filter_map(Value::as_str);
    let parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}
