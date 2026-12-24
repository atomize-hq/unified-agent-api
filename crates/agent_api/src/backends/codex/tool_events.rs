//! The one shape in which both Codex routes report a tool call.
use serde_json::Value;

use crate::{AgentWrapperEvent, AgentWrapperEventKind, AgentWrapperKind};

use super::TOOLS_FACET_SCHEMA;

/// In bytes, so that a name never costs an event its data.
const LONGEST_TOOL_NAME: usize = 256;
const UNUSUAL_NAME: &str = "(unusual name)";

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(super) enum ToolPhase {
    Start,
    Delta,
    Complete,
    Fail,
}

/// How a call stands, in the words of the shared API.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(super) enum ToolStatus {
    Running,
    Completed,
    Failed,
    Unknown,
}

impl ToolStatus {
    /// Codex's own word, in the spelling of either route. A refused or interrupted call did not work.
    pub(super) fn from_word(word: &str) -> Self {
        match word {
            "in_progress" | "inProgress" => Self::Running,
            "completed" => Self::Completed,
            "failed" | "declined" | "interrupted" => Self::Failed,
            _ => Self::Unknown,
        }
    }
}

impl From<&codex::ItemStatus> for ToolStatus {
    fn from(status: &codex::ItemStatus) -> Self {
        match status {
            codex::ItemStatus::InProgress => Self::Running,
            codex::ItemStatus::Completed => Self::Completed,
            codex::ItemStatus::Failed | codex::ItemStatus::Declined => Self::Failed,
            _ => Self::Unknown,
        }
    }
}

#[derive(Copy, Clone, Debug, Default)]
pub(super) struct ToolBytes {
    pub(super) stdout: usize,
    pub(super) stderr: usize,
    pub(super) diff: usize,
    pub(super) result: usize,
}

/// What one event says about one tool call.
pub(super) struct ToolEvent<'a> {
    pub(super) item_id: &'a str,
    pub(super) thread_id: &'a str,
    pub(super) turn_id: &'a str,
    pub(super) kind: &'a str,
    pub(super) name: Option<String>,
    pub(super) phase: ToolPhase,
    pub(super) status: ToolStatus,
    pub(super) exit_code: Option<i64>,
    pub(super) bytes: ToolBytes,
}

impl ToolEvent<'_> {
    pub(super) fn into_event(self) -> AgentWrapperEvent {
        let kind = match self.phase {
            ToolPhase::Start | ToolPhase::Delta => AgentWrapperEventKind::ToolCall,
            ToolPhase::Complete | ToolPhase::Fail => AgentWrapperEventKind::ToolResult,
        };
        AgentWrapperEvent {
            agent_kind: AgentWrapperKind("codex".to_string()),
            kind,
            channel: Some("tool".to_string()),
            text: None,
            message: None,
            data: Some(self.facet()),
        }
    }

    pub(super) fn facet(&self) -> Value {
        let phase = match self.phase {
            ToolPhase::Start => "start",
            ToolPhase::Delta => "delta",
            ToolPhase::Complete => "complete",
            ToolPhase::Fail => "fail",
        };
        let status = match self.status {
            ToolStatus::Running => "running",
            ToolStatus::Completed => "completed",
            ToolStatus::Failed => "failed",
            ToolStatus::Unknown => "unknown",
        };
        serde_json::json!({
            "schema": TOOLS_FACET_SCHEMA,
            "tool": {
                "backend_item_id": self.item_id,
                "thread_id": self.thread_id,
                "turn_id": self.turn_id,
                "kind": self.kind,
                "phase": phase,
                "status": status,
                "exit_code": self.exit_code,
                "bytes": {
                    "stdout": self.bytes.stdout,
                    "stderr": self.bytes.stderr,
                    "diff": self.bytes.diff,
                    "result": self.bytes.result
                },
                "tool_name": self.name.as_deref().map(bounded_name),
                "tool_use_id": self.item_id
            }
        })
    }
}

/// A name comes from outside, so one that is no name is replaced as a whole. Real ones can hold dots,
/// hyphens and slashes.
fn bounded_name(name: &str) -> &str {
    let fits = !name.is_empty() && name.len() <= LONGEST_TOOL_NAME;
    if fits && !name.chars().any(char::is_control) {
        name
    } else {
        UNUSUAL_NAME
    }
}

/// The tool's name as the model knows it, for the kinds that have only one tool. Codex does not
/// print it for these.
pub(super) fn fixed_name(kind: &str) -> Option<String> {
    let name = match kind {
        "command_execution" | "commandExecution" => "shell",
        "file_change" | "fileChange" => "apply_patch",
        "web_search" | "webSearch" => "web_search",
        "todo_list" => "update_plan",
        _ => return None,
    };
    Some(name.to_string())
}

/// A tool name alone does not say which server it belongs to.
pub(super) fn mcp_name(server: &str, tool: &str) -> String {
    format!("mcp__{server}__{tool}")
}

/// `spawnAgent` on the interactive route is `spawn_agent` on the other one.
pub(super) fn snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for letter in name.chars() {
        if letter.is_ascii_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.push(letter.to_ascii_lowercase());
    }
    out
}

pub(super) fn json_bytes(value: Option<&Value>) -> usize {
    let value = value.filter(|value| !value.is_null());
    value.map_or(0, |value| {
        serde_json::to_vec(value).map_or(0, |bytes| bytes.len())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_codex_has_for_a_status_is_told_apart() {
        for (word, status) in [
            ("in_progress", ToolStatus::Running),
            ("inProgress", ToolStatus::Running),
            ("completed", ToolStatus::Completed),
            ("failed", ToolStatus::Failed),
            ("declined", ToolStatus::Failed),
            ("interrupted", ToolStatus::Failed),
            ("a new word", ToolStatus::Unknown),
        ] {
            assert_eq!(ToolStatus::from_word(word), status, "{word}");
        }
    }

    #[test]
    fn names_are_bounded_and_spelled_alike_on_both_routes() {
        assert_eq!(snake_case("spawnAgent"), "spawn_agent");
        assert_eq!(snake_case("wait"), "wait");
        assert_eq!(bounded_name("shell"), "shell");
        for name in ["mcp__my.server-1__files/read", "mcp__büro__suche"] {
            assert_eq!(bounded_name(name), name);
        }
        let longest = "a".repeat(LONGEST_TOOL_NAME);
        assert_eq!(bounded_name(&longest), longest);
        for name in [
            &mcp_name("notes", &longest),
            "",
            "two\nlines",
            "\u{1b}[31mred",
        ] {
            assert_eq!(bounded_name(name), UNUSUAL_NAME, "{name:?}");
        }
    }
}
