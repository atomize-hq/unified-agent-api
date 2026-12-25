//! How many tokens a run used. Codex counts the whole session on both routes.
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

    fn since(self, before: Self) -> Option<Self> {
        Some(Self {
            input: self.input.checked_sub(before.input)?,
            cached: self.cached.checked_sub(before.cached)?,
            output: self.output.checked_sub(before.output)?,
            reasoning: self.reasoning.checked_sub(before.reasoning)?,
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

/// The interactive route tells the total after every answer of the model, and once before a turn that
/// continues an earlier session.
#[derive(Default)]
pub(super) struct TurnUsage {
    before: Option<Tokens>,
    total: Option<Tokens>,
}

impl TurnUsage {
    /// Takes one `thread/tokenUsage/updated` of this session. `false` when nobody can read it.
    pub(super) fn read(&mut self, params: &Value, turn: Option<&str>) -> bool {
        let names = [
            "inputTokens",
            "cachedInputTokens",
            "outputTokens",
            "reasoningOutputTokens",
        ];
        let count = |which: &str| Tokens::read(&params["tokenUsage"][which], names);
        let Some(total) = count("total") else {
            return false;
        };
        if params["turnId"].as_str() != turn {
            // A turn before this one. Once this one has counts, nothing else belongs before it.
            if self.total.is_none() {
                self.before = Some(total);
            }
            return true;
        }
        if self.before.is_none() {
            // Nothing was said of earlier turns. The first answer of this one then tells.
            self.before = count("last").and_then(|last| total.since(last));
        }
        self.total = Some(total);
        true
    }

    /// What this turn used.
    pub(super) fn of_turn(&self) -> Option<AgentWrapperUsage> {
        let used = self.total?.since(self.before?)?;
        Some(used.covering(AgentWrapperUsageScope::Run))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn update(turn: &str, total: [u64; 4], last: [u64; 4]) -> Value {
        let counts = |[input, cached, output, reasoning]: [u64; 4]| {
            json!({"inputTokens": input, "cachedInputTokens": cached,
                   "outputTokens": output, "reasoningOutputTokens": reasoning})
        };
        json!({"threadId": "t", "turnId": turn,
               "tokenUsage": {"total": counts(total), "last": counts(last)}})
    }

    fn used(updates: &[Value]) -> Option<[u64; 4]> {
        let mut usage = TurnUsage::default();
        for update in updates {
            assert!(usage.read(update, Some("own")));
        }
        usage.of_turn().map(|usage| {
            assert_eq!(usage.covers, AgentWrapperUsageScope::Run);
            [
                usage.input_tokens,
                usage.cached_input_tokens,
                usage.output_tokens,
                usage.reasoning_output_tokens,
            ]
        })
    }

    #[test]
    fn a_turn_counts_only_what_it_used_itself() {
        let first = update("own", [10, 4, 3, 1], [10, 4, 3, 1]);
        assert_eq!(used(std::slice::from_ref(&first)), Some([10, 4, 3, 1]));
        // Two answers of the model in one turn.
        let second = update("own", [25, 9, 8, 3], [15, 5, 5, 2]);
        assert_eq!(used(&[first, second.clone()]), Some([25, 9, 8, 3]));
        // A session that was used before, whether Codex says so first or not.
        let before = update("old", [10, 4, 3, 1], [10, 4, 3, 1]);
        assert_eq!(used(&[before.clone(), second.clone()]), Some([15, 5, 5, 2]));
        assert_eq!(used(std::slice::from_ref(&second)), Some([15, 5, 5, 2]));
        assert_eq!(used(&[second, before]), Some([15, 5, 5, 2]));
    }

    #[test]
    fn missing_counts_are_not_zero() {
        assert_eq!(used(&[]), None);
        assert_eq!(used(&[update("old", [10, 4, 3, 1], [10, 4, 3, 1])]), None);
        let mut broken = update("own", [10, 4, 3, 1], [10, 4, 3, 1]);
        broken["tokenUsage"]["total"]["outputTokens"] = json!(null);
        let mut usage = TurnUsage::default();
        assert!(!usage.read(&broken, Some("own")));
        assert_eq!(usage.of_turn(), None);
        // A total that shrinks says nothing about this turn.
        let shrunk = [
            update("old", [10, 4, 3, 1], [10, 4, 3, 1]),
            update("own", [9, 4, 3, 1], [1, 0, 0, 0]),
        ];
        assert_eq!(used(&shrunk), None);
    }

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
