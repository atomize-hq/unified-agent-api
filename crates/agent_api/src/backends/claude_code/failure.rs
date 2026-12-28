//! Why a run failed, read from what Claude Code reports. Its own words can hold a credential, so they
//! only decide the reason and are never passed on.
use serde_json::Value;

use super::super::session_selectors::{
    SessionSelectorV1, PINNED_NO_SESSION_FOUND, PINNED_SESSION_NOT_FOUND,
};
use super::harness::ClaudeBackendError;
use crate::AgentWrapperErrorReason as Reason;

/// How a run failed, in words a caller may read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Failure {
    pub(super) message: String,
    pub(super) reason: Reason,
}

impl Failure {
    fn redacted(what: &str, reason: Reason) -> Self {
        Self {
            message: format!("claude_code backend error: {what} (details redacted)"),
            reason,
        }
    }

    /// The session the caller named, or the last one, is not there.
    pub(super) fn no_session(selector: &SessionSelectorV1) -> Self {
        let message = match selector {
            SessionSelectorV1::Last => PINNED_NO_SESSION_FOUND,
            SessionSelectorV1::Id { .. } => PINNED_SESSION_NOT_FOUND,
        };
        Self {
            message: message.to_string(),
            reason: Reason::Other,
        }
    }

    /// Claude Code ended without a report of its own that says why.
    pub(super) fn of_exit(status: &std::process::ExitStatus) -> Self {
        let message = match status.code() {
            Some(code) => format!("claude_code exited non-zero: code={code} (output redacted)"),
            None => "claude_code exited non-zero (output redacted)".to_string(),
        };
        Self {
            message,
            reason: exit_reason(status),
        }
    }

    /// Whether a signal ended it.
    pub(super) fn crashed(status: &std::process::ExitStatus) -> bool {
        exit_reason(status) == Reason::Crashed
    }

    /// Every run that Claude Code sees through ends with a result, also one it was told to stop.
    pub(super) fn no_result() -> Self {
        Self {
            message: "claude_code ended without a result".to_string(),
            reason: Reason::Other,
        }
    }

    /// `named` is the word Claude Code had for the last model request that failed.
    pub(super) fn of_result(
        result: &Value,
        named: Option<&str>,
        selector: Option<&SessionSelectorV1>,
    ) -> Self {
        if let Some(selector) = selector.filter(|_| lost_session(result)) {
            return Self::no_session(selector);
        }
        match named {
            Some("authentication_failed" | "oauth_org_not_allowed" | "cloud_credential_error") => {
                Self::redacted("sign-in refused", Reason::SignIn)
            }
            Some("rate_limit" | "billing_error") => {
                Self::redacted("usage limit reached", Reason::UsageLimit)
            }
            Some("model_not_found") => {
                Self::redacted("model rejected by runtime", Reason::RejectedModel)
            }
            _ => Self::redacted("the run failed", Reason::Other),
        }
    }
}

/// Said before the prompt is sent, with the id after it.
fn lost_session(result: &Value) -> bool {
    let errors = result["errors"].as_array().into_iter().flatten();
    errors
        .filter_map(Value::as_str)
        .any(|error| error.starts_with("No conversation found with session ID:"))
}

fn exit_reason(status: &std::process::ExitStatus) -> Reason {
    #[cfg(unix)]
    if std::os::unix::process::ExitStatusExt::signal(status).is_some() {
        return Reason::Crashed;
    }
    let _ = status;
    Reason::Other
}

pub(super) fn reason(err: &ClaudeBackendError) -> Reason {
    use claude_code::ClaudeCodeError as Claude;
    if let ClaudeBackendError::NoSession(failure) = err {
        return failure.reason;
    }
    if matches!(err, ClaudeBackendError::NotStarted { .. }) {
        return Reason::NotStarted;
    }
    let (ClaudeBackendError::Spawn(err) | ClaudeBackendError::Completion(err)) = err else {
        return Reason::Other;
    };
    match err {
        Claude::MissingBinary
        | Claude::Spawn { .. }
        | Claude::InvalidRequest(_)
        | Claude::SettingsRejected
        | Claude::SandboxUnavailable { .. }
        | Claude::SandboxNotEnforced { .. }
        | Claude::PrepareClaudeHome { .. }
        | Claude::ClaudeHomeSeedIo { .. } => Reason::NotStarted,
        Claude::Timeout { .. } => Reason::TimedOut,
        Claude::NonZeroExit { status } => exit_reason(status),
        _ => Reason::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_words_of_claude_code_decide_the_reason_and_go_no_further() {
        for (word, expected) in [
            (Some("authentication_failed"), Reason::SignIn),
            (Some("rate_limit"), Reason::UsageLimit),
            (Some("model_not_found"), Reason::RejectedModel),
            (Some("server_error"), Reason::Other),
            (Some("a new SECRET word"), Reason::Other),
            (None, Reason::Other),
        ] {
            let result = json!({"result": "SECRET", "errors": ["SECRET"]});
            let failure = Failure::of_result(&result, word, None);
            assert_eq!(failure.reason, expected, "{word:?}");
            assert!(!failure.message.contains("SECRET"));
        }
    }

    #[test]
    fn a_missing_session_is_named_only_when_one_was_asked_for() {
        let id = SessionSelectorV1::Id { id: "x".into() };
        let missing = json!({"errors": ["No conversation found with session ID: x"]});
        let said = |result: &Value, selector| Failure::of_result(result, None, selector).message;
        assert_eq!(said(&missing, Some(&id)), "session not found");
        assert_eq!(
            said(&missing, Some(&SessionSelectorV1::Last)),
            "no session found"
        );
        assert!(said(&missing, None).contains("the run failed"));
        // Such words in another error, or in the answer, say nothing about the session.
        for other in [
            json!({"errors": ["file not found in session x"]}),
            json!({"result": "No conversation found with session ID: x"}),
        ] {
            assert!(said(&other, Some(&id)).contains("the run failed"));
        }
    }
}
