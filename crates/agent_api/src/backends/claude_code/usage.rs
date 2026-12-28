//! How many tokens a run used. Claude Code counts this run alone, also when it continues a session.
use serde_json::Value;

use crate::{AgentWrapperUsage, AgentWrapperUsageScope};

/// New builds report session totals in `modelUsage`, and a delta (including sub-agents) in
/// `model_usage_since_last_result`. Older builds report cumulative counts for this run in `modelUsage`.
pub(super) fn of_result(result: &Value) -> Option<AgentWrapperUsage> {
    let models = result
        .get("model_usage_since_last_result")
        .unwrap_or(&result["modelUsage"])
        .as_object()?;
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
    fn a_missing_delta_count_never_falls_back_to_session_totals() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../xtask/tests/recordings/claude_code/2.1.352/run-session-2.jsonl");
        let text = std::fs::read_to_string(root).unwrap();
        let mut result = text
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|line| line["type"] == "result")
            .unwrap();
        let models = result["model_usage_since_last_result"]
            .as_object_mut()
            .unwrap();
        models
            .values_mut()
            .next()
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("thinkingTokens");
        assert_eq!(of_result(&result), None);
    }

    #[test]
    fn recorded_resumes_and_forks_count_only_the_current_run_on_both_versions() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../xtask/tests/recordings/claude_code");
        for version in ["2.1.274", "2.1.352"] {
            for name in [
                "run-session",
                "run-session-2",
                "run-session-3",
                "fork",
                "fork-2",
                "fork-3",
            ] {
                let text =
                    std::fs::read_to_string(root.join(version).join(format!("{name}.jsonl")))
                        .unwrap();
                let results = text
                    .lines()
                    .map(|line| serde_json::from_str::<Value>(line).unwrap());
                for result in results.filter(|line| line["type"] == "result") {
                    let usage = of_result(&result).unwrap();
                    assert_eq!(
                        (
                            usage.input_tokens,
                            usage.cached_input_tokens,
                            usage.output_tokens,
                            usage.reasoning_output_tokens
                        ),
                        (48_611, 12_007, 7_393, 2_011),
                        "{version}/{name}"
                    );
                    assert_eq!(usage.covers, AgentWrapperUsageScope::Run);
                }
            }
        }
    }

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
