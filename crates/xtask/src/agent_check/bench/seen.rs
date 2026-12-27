//! What one run showed.
use std::time::Duration;

use agent_api::{
    AgentWrapperCompletion, AgentWrapperError, AgentWrapperErrorReason, AgentWrapperEvent,
    AgentWrapperEventKind, AgentWrapperUsage,
};
use serde_json::json;

use crate::agent_check::script::ModelRequest;

/// What the caller saw, plus what the CLI and the model server saw.
#[derive(Default)]
pub struct Seen {
    pub events: Vec<AgentWrapperEvent>,
    /// `None` only when the run did not end, or the handle was dropped.
    pub completion: Option<Result<AgentWrapperCompletion, AgentWrapperError>>,
    /// Events that came after the completion. The shared API promises none.
    pub late: usize,
    pub launched: usize,
    pub requests: Vec<ModelRequest>,
    pub took: Duration,
    /// Processes of this run that were still alive after it ended.
    pub leftovers: Vec<String>,
}

impl Seen {
    pub fn succeeded(&self) -> bool {
        matches!(&self.completion, Some(Ok(done)) if done.status.success() && done.lost_events == 0)
    }

    pub fn reason(&self) -> Option<AgentWrapperErrorReason> {
        match &self.completion {
            Some(Err(AgentWrapperError::Backend { reason, .. })) => Some(*reason),
            _ => None,
        }
    }

    /// The run in the words a caller can read: how it ended, and the last error event.
    pub fn ending(&self) -> String {
        let ended = match &self.completion {
            None => "did not end".to_string(),
            Some(Ok(done)) if done.lost_events > 0 => {
                format!(
                    "ended with {} and lost {} events",
                    done.status, done.lost_events
                )
            }
            Some(Ok(done)) if done.status.success() => "succeeded".to_string(),
            Some(Ok(done)) => format!("ended with {}", done.status),
            Some(Err(AgentWrapperError::Backend { message, reason })) => {
                format!("failed as {reason:?}: \"{message}\"")
            }
            Some(Err(error)) => format!("error \"{error}\""),
        };
        match self.errors().last() {
            Some(message) => format!("{ended}, last error event \"{message}\""),
            None => ended,
        }
    }

    pub fn errors(&self) -> impl Iterator<Item = &str> {
        self.of(AgentWrapperEventKind::Error)
            .map(|event| event.message.as_deref().unwrap_or("no message"))
    }

    pub fn of(&self, kind: AgentWrapperEventKind) -> impl Iterator<Item = &AgentWrapperEvent> {
        self.events.iter().filter(move |event| event.kind == kind)
    }

    pub fn text(&self) -> String {
        self.joined(AgentWrapperEventKind::TextOutput)
    }

    /// Streamed text comes in pieces, cut anywhere.
    pub fn joined(&self, kind: AgentWrapperEventKind) -> String {
        self.of(kind)
            .filter_map(|event| event.text.as_deref())
            .collect()
    }

    pub fn final_text(&self) -> Option<&str> {
        match &self.completion {
            Some(Ok(done)) => done.final_text.as_deref(),
            _ => None,
        }
    }

    pub fn usage(&self) -> Option<AgentWrapperUsage> {
        match &self.completion {
            Some(Ok(done)) => done.usage,
            _ => None,
        }
    }

    pub fn session_id(&self) -> Option<String> {
        let completed = match &self.completion {
            Some(Ok(done)) => done.data.as_ref(),
            _ => None,
        };
        completed
            .into_iter()
            .chain(self.events.iter().filter_map(|event| event.data.as_ref()))
            .find_map(|data| data["session"]["id"].as_str().map(str::to_string))
    }

    /// Everything the caller was given, as text to search.
    pub fn everything(&self) -> String {
        let mut all: Vec<String> = self.events.iter().map(event_text).collect();
        all.push(match &self.completion {
            Some(Ok(done)) => format!("{:?} {}", done.final_text, json!(done.data)),
            Some(Err(error)) => error.to_string(),
            None => String::new(),
        });
        all.join("\n")
    }

    pub fn tool_outputs(&self) -> String {
        let outputs = self.requests.iter().flat_map(ModelRequest::tool_outputs);
        outputs.collect::<Vec<_>>().join("\n")
    }
}

pub fn event_text(event: &AgentWrapperEvent) -> String {
    json!([event.channel, event.text, event.message, event.data]).to_string()
}
