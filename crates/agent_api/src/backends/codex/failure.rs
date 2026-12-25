//! Why a run failed, read from what Codex reports. Its own words can hold a credential, so they only
//! decide the reason and are never passed on.
use codex::{mcp::McpError, CodexError, ExecStreamError};
use serde_json::Value;

use super::CodexBackendError;
use crate::AgentWrapperErrorReason as Reason;

/// How a run failed, in words a caller may read.
#[derive(Clone, Debug)]
pub(super) struct Failure {
    pub(super) message: String,
    pub(super) reason: Reason,
}

impl Failure {
    /// A failure that Codex did not explain in a way this file knows.
    pub(super) fn other(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            reason: Reason::Other,
        }
    }
}

/// The app server ended badly after everything else went well.
pub(super) const EXIT_FAILED: &str = "app-server exit failed";
const SIGN_IN: &str = "codex backend error: sign-in refused (details redacted)";
const USAGE_LIMIT: &str = "codex backend error: usage limit reached (details redacted)";

/// Text that means the same whatever failed before it.
pub(super) fn message(reason: Reason) -> Option<&'static str> {
    match reason {
        Reason::SignIn => Some(SIGN_IN),
        Reason::UsageLimit => Some(USAGE_LIMIT),
        Reason::RejectedModel => Some(super::PINNED_MODEL_RUNTIME_REJECTION),
        _ => None,
    }
}

/// Codex 0.156.1 has a code only on the interactive route, and there mostly `other`. The rest is in its
/// text, which `agent check codex` compares with the real program.
pub(super) fn reported(text: &str, code: Option<&str>) -> Reason {
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| text.contains(phrase));
    match code {
        Some("usageLimitExceeded") => Reason::UsageLimit,
        Some("unauthorized") => Reason::SignIn,
        Some("model_not_found" | "model_runtime_rejection") => Reason::RejectedModel,
        _ if says(&["hit your usage limit", "Quota exceeded"]) => Reason::UsageLimit,
        _ if says(&[
            "401 Unauthorized",
            "Please log out and sign in again",
            "Please sign in again",
        ]) =>
        {
            Reason::SignIn
        }
        _ if says(&["model_not_found"]) => Reason::RejectedModel,
        _ => Reason::Other,
    }
}

/// The `error` of a message or a turn of the app server.
pub(super) fn of_turn(error: &Value) -> CodexBackendError {
    let text = error["message"].as_str().unwrap_or_default();
    CodexBackendError::Reported(reported(text, error["codexErrorInfo"].as_str()))
}

pub(super) fn reason(err: &CodexBackendError) -> Reason {
    match err {
        CodexBackendError::Exec(err) => of_exec(err),
        CodexBackendError::AppServer(err) => match err {
            McpError::Spawn { .. } | McpError::Handshake(_) => Reason::NotStarted,
            McpError::Timeout(_) => Reason::TimedOut,
            McpError::Disconnected | McpError::ChannelClosed => Reason::Crashed,
            McpError::Server(what) if what == EXIT_FAILED => Reason::Crashed,
            McpError::Rpc { message, .. } => reported(message, None),
            // An interrupted turn too: Codex ended it, and nobody here cancelled.
            _ => Reason::Other,
        },
        CodexBackendError::Reported(reason) => *reason,
        CodexBackendError::AppServerCleanup { original, .. }
        | CodexBackendError::ExecCleanup { original } => reason(original),
        CodexBackendError::Timeout { .. } => Reason::TimedOut,
        CodexBackendError::WorkingDirectoryUnresolved => Reason::NotStarted,
        CodexBackendError::AddDirsRejectedByRuntime
        | CodexBackendError::ForkSelectionEmpty
        | CodexBackendError::ForkSessionNotFound
        | CodexBackendError::ResumedOtherSession
        | CodexBackendError::CompletionTaskDropped => Reason::Other,
    }
}

fn of_exec(err: &ExecStreamError) -> Reason {
    match err {
        ExecStreamError::IdleTimeout { .. } => Reason::TimedOut,
        ExecStreamError::Codex(err) => match err {
            CodexError::Timeout { .. } => Reason::TimedOut,
            CodexError::Spawn { .. }
            | CodexError::TempDir(_)
            | CodexError::WorkingDirectory { .. }
            | CodexError::PrepareOutputDirectory { .. }
            | CodexError::PrepareCodexHome { .. }
            | CodexError::SandboxNotEnforced { .. }
            | CodexError::EmptyPrompt => Reason::NotStarted,
            _ => Reason::Other,
        },
        _ => Reason::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reported_failure_is_told_by_its_code_or_its_text() {
        for (text, code, expected) in [
            ("", Some("usageLimitExceeded"), Reason::UsageLimit),
            (
                "You\u{2019}ve hit your usage limit. Try",
                None,
                Reason::UsageLimit,
            ),
            (
                "Quota exceeded. Check your plan",
                Some("other"),
                Reason::UsageLimit,
            ),
            ("", Some("unauthorized"), Reason::SignIn),
            (
                "unexpected status 401 Unauthorized: no",
                Some("other"),
                Reason::SignIn,
            ),
            (
                "Your access token expired. Please log out and sign in again.",
                None,
                Reason::SignIn,
            ),
            (
                r#"{"error":{"code":"model_not_found"}}"#,
                None,
                Reason::RejectedModel,
            ),
            ("no", Some("model_runtime_rejection"), Reason::RejectedModel),
            (
                "unexpected status 500 Internal Server Error",
                Some("other"),
                Reason::Other,
            ),
            ("", None, Reason::Other),
        ] {
            assert_eq!(reported(text, code), expected, "{text:?} {code:?}");
        }
    }

    #[test]
    fn a_failed_cleanup_keeps_the_reason() {
        let stuck = CodexBackendError::AppServerCleanup {
            original: Box::new(CodexBackendError::AppServer(McpError::Disconnected)),
            cleanup: McpError::ChannelClosed,
        };
        assert_eq!(reason(&stuck), Reason::Crashed);
        // The client gave the connection up itself, so nothing crashed.
        let gave_up = McpError::Transport("malformed app-server JSON".into());
        assert_eq!(
            reason(&CodexBackendError::AppServer(gave_up)),
            Reason::Other
        );
    }
}
