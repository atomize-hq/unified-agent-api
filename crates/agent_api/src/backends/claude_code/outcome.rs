//! What a run comes to: its answer, its cost and why it failed. Collected from all of its output, also
//! when the caller stopped listening.
use claude_code::ClaudeStreamJsonEvent as Event;
use serde_json::Value;

use super::super::session_selectors::SessionSelectorV1;
use super::{failure::Failure, mapping::is_from_sub_agent, usage};
use crate::{AgentWrapperUsage, AgentWrapperUsageScope};

/// One run can print several results: work in the background gives the model another turn. The last
/// result decides the outcome; new builds provide usage deltas that accumulate within this process.
#[derive(Debug, Default)]
pub(super) struct Outcome {
    selector: Option<SessionSelectorV1>,
    answer: Option<String>,
    last_text: Option<String>,
    /// Claude Code's word for what was wrong with the last model request, if anything was.
    refused: Option<String>,
    /// Whether a result was printed, or may have been in a line that nobody could read.
    pub(super) has_result: bool,
    usage: Option<AgentWrapperUsage>,
    usage_lost: bool,
    /// How many results that count only for themselves were read.
    counted: u64,
    /// Since the last result.
    line_lost: bool,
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
                self.read_usage(raw);
                let answer = raw["result"].as_str().filter(|answer| !answer.is_empty());
                if let Some(answer) = answer {
                    self.answer = Some(answer.to_string());
                }
            }
            Event::ResultError { raw, .. } => {
                self.has_result = true;
                self.read_usage(raw);
                let refused = self.refused.take();
                let failure = Failure::of_result(raw, refused.as_deref(), self.selector.as_ref());
                self.failure = Some(failure);
            }
            _ => {}
        }
    }

    fn read_usage(&mut self, raw: &Value) {
        self.line_lost = false;
        let next = usage::of_result(raw);
        let Some(since_last) = raw.get("model_usage_since_last_result") else {
            self.usage = next;
            return;
        };
        // The numbers show when one did not arrive, and its usage is in no other.
        let is_next = raw["result_index"].as_u64() == Some(self.counted);
        self.counted += 1;
        // It says that nothing was used, which is not the same as saying nothing.
        let nothing = AgentWrapperUsage {
            input_tokens: 0,
            cached_input_tokens: 0,
            output_tokens: 0,
            reasoning_output_tokens: 0,
            covers: AgentWrapperUsageScope::Run,
        };
        let is_empty = since_last
            .as_object()
            .is_some_and(|models| models.is_empty());
        let next = next.or(is_empty.then_some(nothing));
        self.usage_lost |= next.is_none() || !is_next;
        if self.usage_lost {
            self.usage = None;
        } else if let (Some(total), Some(next)) = (&mut self.usage, &next) {
            total.input_tokens += next.input_tokens;
            total.cached_input_tokens += next.cached_input_tokens;
            total.output_tokens += next.output_tokens;
            total.reasoning_output_tokens += next.reasoning_output_tokens;
        } else {
            self.usage = next;
        }
    }

    /// It may have been a result.
    pub(super) fn lose_line(&mut self) {
        self.has_result = true;
        self.line_lost = true;
    }

    /// Of the whole run, or nothing.
    pub(super) fn usage(&self) -> Option<AgentWrapperUsage> {
        self.usage.filter(|_| !self.line_lost)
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

    /// The result of a recording, as the one with this number of its process.
    fn recorded(name: &str, index: u64) -> Value {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../xtask/tests/recordings/claude_code/2.1.352")
            .join(format!("{name}.jsonl"));
        let text = std::fs::read_to_string(file).unwrap();
        let mut result: Value = serde_json::from_str(text.lines().next_back().unwrap()).unwrap();
        assert_eq!(result["type"], "result");
        result["result_index"] = index.into();
        result
    }

    fn input_tokens(lines: &[Value]) -> Option<u64> {
        read(lines).usage().map(|usage| usage.input_tokens)
    }

    #[test]
    fn results_that_count_only_for_themselves_add_up() {
        let good = |index| recorded("run-session", index);
        let failed = |index| recorded("run-server-error", index);
        assert_eq!(input_tokens(&[good(0)]), Some(48_611));
        assert_eq!(input_tokens(&[good(0), good(1)]), Some(2 * 48_611));
        // This one used nothing, which is not the same as unknown.
        assert_eq!(input_tokens(&[failed(0), good(1)]), Some(48_611));
        assert_eq!(input_tokens(&[good(0), failed(1)]), Some(48_611));
        assert_eq!(input_tokens(&[failed(0)]), Some(0));
    }

    #[test]
    fn a_result_that_is_missing_or_incomplete_leaves_no_usage() {
        let good = |index| recorded("run-session", index);
        let mut incomplete = good(1);
        incomplete["model_usage_since_last_result"] = Value::Null;
        assert_eq!(input_tokens(&[good(0), incomplete, good(2)]), None);
        assert_eq!(input_tokens(&[good(1)]), None);
        assert_eq!(input_tokens(&[good(0), good(2), good(3)]), None);

        let mut outcome = read(&[good(0)]);
        outcome.lose_line();
        assert!(outcome.usage().is_none(), "it may have been a result");
        // The next number tells that it was none.
        let event = ClaudeStreamJsonParser::new().parse_json(&good(1)).unwrap();
        outcome.read(&event.unwrap());
        assert_eq!(outcome.usage().unwrap().input_tokens, 2 * 48_611);
    }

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
        assert_eq!(outcome.usage().unwrap().input_tokens, 3);
        assert_eq!(outcome.failure, None);
        // An earlier count is not the one of the whole run.
        let mut last = result("done", 4);
        last["modelUsage"]["m"]
            .as_object_mut()
            .unwrap()
            .remove("thinkingTokens");
        assert!(read(&[result("done", 2), last]).usage().is_none());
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
