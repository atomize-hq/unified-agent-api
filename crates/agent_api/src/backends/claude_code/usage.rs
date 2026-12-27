//! How many tokens a run used. Claude Code counts this run alone, also when it continues a session.
use serde_json::Value;

use crate::{AgentWrapperUsage, AgentWrapperUsageScope};

/// Read from `modelUsage`: the counts beside it leave out sub-agents. A result repeats everything the
/// run used so far, so the last one has it all.
pub(super) fn of_result(result: &Value) -> Option<AgentWrapperUsage> {
    let models = result["modelUsage"].as_object()?;
    let mut total = AgentWrapperUsage {
        input_tokens: 0,
        cached_input_tokens: 0,
        output_tokens: 0,
        reasoning_output_tokens: 0,
        covers: AgentWrapperUsageScope::Run,
    };
    if models.is_empty() {
        return None;
    }
    for counts in models.values() {
        // All of them, or none: a missing one is not zero.
        let count = |name: &str| counts[name].as_u64();
        let cached = count("cacheReadInputTokens")?;
        total.input_tokens += count("inputTokens")? + cached + count("cacheCreationInputTokens")?;
        total.cached_input_tokens += cached;
        total.output_tokens += count("outputTokens")?;
        total.reasoning_output_tokens += count("thinkingTokens")?;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_model_counts_and_the_cached_part_is_input_too() {
        let one = json!({"inputTokens": 10, "cacheReadInputTokens": 4, "cacheCreationInputTokens": 2,
                         "outputTokens": 5, "thinkingTokens": 3});
        let two = json!({"inputTokens": 100, "cacheReadInputTokens": 0,
                         "cacheCreationInputTokens": 0, "outputTokens": 50, "thinkingTokens": 0});
        let usage = of_result(&json!({"modelUsage": {"a": one, "b": two}})).unwrap();
        assert_eq!((usage.input_tokens, usage.cached_input_tokens), (116, 4));
        assert_eq!(
            (usage.output_tokens, usage.reasoning_output_tokens),
            (55, 3)
        );
        assert_eq!(usage.covers, AgentWrapperUsageScope::Run);
        for unknown in [
            json!({}),
            json!({"modelUsage": {}}),
            json!({"modelUsage": {"a": {"inputTokens": 1}}}),
        ] {
            assert_eq!(of_result(&unknown), None);
        }
    }
}
