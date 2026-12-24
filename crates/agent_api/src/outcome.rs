//! What a caller learns about a run once it is over.

/// Tokens the model used, as the agent counted them. The agent's own count, not a price.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AgentWrapperUsage {
    /// Everything the model was given, the cached part included.
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    /// Everything the model wrote, its reasoning included.
    pub output_tokens: u64,
    pub reasoning_output_tokens: u64,
    pub covers: AgentWrapperUsageScope,
}

/// What the counts of an [`AgentWrapperUsage`] are the sum of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentWrapperUsageScope {
    /// This run alone. Counts of several runs can be added up.
    Run,
    /// The whole session so far, earlier runs included. Adding these up would count runs twice.
    Session,
}
