//! What a run comes to: its answer, its cost and why it failed. Collected from all of its output, also
//! when the caller stopped listening.
use claude_code::ClaudeStreamJsonEvent as Event;
use serde_json::Value;

use super::super::session_selectors::SessionSelectorV1;
use super::{failure::Failure, mapping::is_from_sub_agent, usage};
use crate::AgentWrapperUsage;

/// One run can print several results: work in the background gives the model another turn. Each result
/// speaks for everything before it, so the last one decides.
#[derive(Debug, Default)]
pub(super) struct Outcome {
    selector: Option<SessionSelectorV1>,
    answer: Option<String>,
    last_text: Option<String>,
    /// Claude Code's word for what was wrong with the last model request, if anything was.
    refused: Option<String>,
    /// Whether a result was printed, or may have been in a line that nobody could read.
    pub(super) has_result: bool,
    pub(super) usage: Option<AgentWrapperUsage>,
    pub(super) failure: Option<Failure>,
}

impl Outcome {
    pub(super) fn new(selector: Option<SessionSelectorV1>) -> Self {
        Self {
            selector,
            ..Self::default()
        }
    }

    pub(super) fn read(&mut self, event: &Event) {
        match event {
            Event::AssistantMessage { raw, .. } if !is_from_sub_agent(raw) => {
                self.refused = raw["error"].as_str().map(str::to_string);
                if let (None, Some(text)) = (&self.refused, text_of(raw)) {
                    self.last_text = Some(text);
                }
            }
            Event::ResultSuccess { raw, .. } => {
                self.has_result = true;
                self.failure = None;
                self.usage = usage::of_result(raw);
                let answer = raw["result"].as_str().filter(|answer| !answer.is_empty());
                if let Some(answer) = answer {
                    self.answer = Some(answer.to_string());
                }
            }
            Event::ResultError { raw, .. } => {
                self.has_result = true;
                self.usage = usage::of_result(raw);
                let refused = self.refused.take();
                let failure = Failure::of_result(raw, refused.as_deref(), self.selector.as_ref());
                self.failure = Some(failure);
            }
            _ => {}
        }
    }

    /// The answer as Claude Code names it, or else the last thing the model said.
    pub(super) fn final_text(&self) -> Option<String> {
        self.answer.clone().or_else(|| self.last_text.clone())
    }
}

fn text_of(message: &Value) -> Option<String> {
    let blocks = message["message"]["content"].as_array()?;
    let texts = blocks.iter().filter(|block| block["type"] == "text");
    let texts: Vec<_> = texts.filter_map(|block| block["text"].as_str()).collect();
    (!texts.is_empty()).then(|| texts.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentWrapperErrorReason as Reason;
    use claude_code::ClaudeStreamJsonParser;
    use serde_json::json;

    fn read(lines: &[Value]) -> Outcome {
        let mut parser = ClaudeStreamJsonParser::new();
        let mut outcome = Outcome::default();
        for line in lines {
            let mut line = line.clone();
            line["session_id"] = json!("s");
            outcome.read(&parser.parse_json(&line).unwrap().unwrap());
        }
        outcome
    }

    fn says(text: &str, parent: Value) -> Value {
        json!({"type": "assistant", "parent_tool_use_id": parent,
               "message": {"content": [{"type": "text", "text": text}]}})
    }

    fn result(text: &str, tokens: u64) -> Value {
        json!({"type": "result", "subtype": "success", "is_error": false, "result": text,
               "modelUsage": {"m": {"inputTokens": tokens, "cacheReadInputTokens": 0,
               "cacheCreationInputTokens": 0, "outputTokens": 1, "thinkingTokens": 0}}})
    }

    #[test]
    fn the_last_result_that_says_something_is_the_answer() {
        let outcome = read(&[
            says("waiting", Value::Null),
            result("waiting", 1),
            says("done", Value::Null),
            result("done", 2),
            result("", 3),
        ]);
        assert_eq!(outcome.final_text().as_deref(), Some("done"));
        assert_eq!(outcome.usage.unwrap().input_tokens, 3);
        assert_eq!(outcome.failure, None);
        // An earlier count is not the one of the whole run.
        let mut last = result("done", 4);
        last["modelUsage"]["m"]
            .as_object_mut()
            .unwrap()
            .remove("thinkingTokens");
        assert!(read(&[result("done", 2), last]).usage.is_none());
    }

    #[test]
    fn a_sub_agent_does_not_speak_for_the_run() {
        let outcome = read(&[says("mine", Value::Null), says("its own", json!("call"))]);
        assert_eq!(outcome.final_text().as_deref(), Some("mine"));
    }

    #[test]
    fn a_refused_request_explains_the_result_unless_the_run_got_over_it() {
        let refused = json!({"type": "assistant", "error": "rate_limit",
            "message": {"content": [{"type": "text", "text": "SECRET"}]}});
        let failed =
            json!({"type": "result", "subtype": "success", "is_error": true, "result": "SECRET"});
        let outcome = read(&[refused.clone(), failed.clone()]);
        assert_eq!(outcome.failure.as_ref().unwrap().reason, Reason::UsageLimit);
        assert_eq!(outcome.final_text(), None);
        let outcome = read(&[refused.clone(), says("ok", Value::Null), failed.clone()]);
        assert_eq!(outcome.failure.unwrap().reason, Reason::Other);
        // It explains one result, and not one that comes later.
        let outcome = read(&[refused.clone(), failed.clone(), failed.clone()]);
        assert_eq!(outcome.failure.unwrap().reason, Reason::Other);
        let outcome = read(&[refused, failed, says("ok", Value::Null), result("ok", 1)]);
        assert_eq!(outcome.failure, None);
    }
}
