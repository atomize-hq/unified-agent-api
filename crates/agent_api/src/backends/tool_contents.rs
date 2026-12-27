//! What went into a tool call and what came out, for a run that asked for it: how a run asks, and how
//! much it gets. Every agent finds its own contents and adds them here and nowhere else, so a run that
//! did not ask cannot get them.
use serde_json::Value;

use crate::{AgentWrapperError, AgentWrapperEvent, AgentWrapperEventKind, AgentWrapperRunRequest};

pub(super) const EXT_TOOLS_CONTENTS_V1: &str = "agent_api.tools.contents.v1";
const DEFAULT_BYTES: usize = 16 * 1024;
/// An event may hold an input and a result, and one over 64 KiB loses all its data.
pub(super) const MOST_BYTES: usize = 24 * 1024;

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

#[derive(Default)]
pub(super) struct Contents {
    pub(super) input: Option<String>,
    pub(super) output: Option<String>,
}

pub(super) fn some_text(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

/// Text stays as it is. Everything else is given as JSON.
pub(super) fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => some_text(text),
        Value::Object(map) if map.is_empty() => None,
        Value::Array(list) if list.is_empty() => None,
        other => Some(other.to_string()),
    }
}

pub(super) fn add(event: &mut AgentWrapperEvent, found: Contents, limit: usize) {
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
}
