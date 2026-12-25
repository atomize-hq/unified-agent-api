//! How many tokens a run used. Codex counts the whole session.
use serde_json::Value;

use crate::{AgentWrapperUsage, AgentWrapperUsageScope};

#[derive(Clone, Copy)]
struct Tokens {
    input: u64,
    cached: u64,
    output: u64,
    reasoning: u64,
}

impl Tokens {
    /// All four counts, or none: a missing one is not zero.
    fn read(counts: &Value, [input, cached, output, reasoning]: [&str; 4]) -> Option<Self> {
        Some(Self {
            input: counts[input].as_u64()?,
            cached: counts[cached].as_u64()?,
            output: counts[output].as_u64()?,
            reasoning: counts[reasoning].as_u64()?,
        })
    }

    fn covering(self, covers: AgentWrapperUsageScope) -> AgentWrapperUsage {
        AgentWrapperUsage {
            input_tokens: self.input,
            cached_input_tokens: self.cached,
            output_tokens: self.output,
            reasoning_output_tokens: self.reasoning,
            covers,
        }
    }
}

/// `codex exec` tells the total only once, at the end. When the run began with a recorded session, what that
/// one used before is in it and is not known.
pub(super) fn of_exec(turn: &codex::TurnCompleted, has_source: bool) -> Option<AgentWrapperUsage> {
    let names = [
        "input_tokens",
        "cached_input_tokens",
        "output_tokens",
        "reasoning_output_tokens",
    ];
    let covers = if has_source {
        AgentWrapperUsageScope::Session
    } else {
        AgentWrapperUsageScope::Run
    };
    Some(Tokens::read(turn.extra.get("usage")?, names)?.covering(covers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_resumed_exec_run_counts_its_session() {
        let turn = |usage: Value| -> codex::TurnCompleted {
            serde_json::from_value(json!({"thread_id": "t", "turn_id": "u", "usage": usage}))
                .unwrap()
        };
        let counts = json!({"input_tokens": 10, "cached_input_tokens": 4, "output_tokens": 3,
                            "reasoning_output_tokens": 1});
        let new = of_exec(&turn(counts.clone()), false).unwrap();
        assert_eq!((new.input_tokens, new.cached_input_tokens), (10, 4));
        assert_eq!((new.output_tokens, new.reasoning_output_tokens), (3, 1));
        assert_eq!(new.covers, AgentWrapperUsageScope::Run);
        let resumed = of_exec(&turn(counts), true).unwrap();
        assert_eq!(resumed.covers, AgentWrapperUsageScope::Session);
        assert_eq!(of_exec(&turn(json!({"input_tokens": 10})), false), None);
        assert_eq!(of_exec(&turn(json!(null)), false), None);
    }
}
