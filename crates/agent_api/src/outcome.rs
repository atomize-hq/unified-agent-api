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

/// Why a run failed, as far as the backend knows. Only [`NotStarted`](Self::NotStarted) says that the
/// prompt was not submitted. After any other reason it may have reached the model.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum AgentWrapperErrorReason {
    /// The agent never got ready to take a prompt, so nothing was submitted.
    NotStarted,
    /// The model provider refused the agent's sign-in or key.
    SignIn,
    /// The account has used up what it may use.
    UsageLimit,
    /// The model provider does not offer the model to this account.
    RejectedModel,
    /// The time limit of the run, or one the backend sets for a single answer, ran out.
    TimedOut,
    /// The caller cancelled the run.
    Cancelled,
    /// The agent program ended without saying why.
    Crashed,
    /// Anything else, and whatever the backend cannot tell.
    Other,
}
