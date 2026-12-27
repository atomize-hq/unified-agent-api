//! Codex's own words for its tools, in the words of the shared API.
use super::super::tool_events::ToolStatus;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_codex_has_for_a_status_is_told_apart() {
        for (word, status) in [
            ("in_progress", ToolStatus::Running),
            ("completed", ToolStatus::Completed),
            ("failed", ToolStatus::Failed),
            ("declined", ToolStatus::Failed),
            ("a new word", ToolStatus::Unknown),
        ] {
            let known: codex::ItemStatus = serde_json::from_value(word.into()).unwrap();
            assert_eq!(ToolStatus::from(&known), status, "{word}");
        }
    }
}
