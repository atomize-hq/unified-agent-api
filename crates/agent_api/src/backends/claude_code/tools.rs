//! Claude Code's tools in the words of the shared API: their kind, and what went in and came out.
use serde_json::Value;

use super::super::{
    tool_contents::{some_text, value_text, Contents},
    tool_events::{json_bytes, ToolBytes, ToolStatus},
};

const COMMAND: &str = "command_execution";
const FILE_CHANGE: &str = "file_change";
const WEB_SEARCH: &str = "web_search";
const SUB_AGENT: &str = "collab_tool_call";

/// The same kinds as Codex has for what both can do.
pub(super) fn kind(name: &str) -> &'static str {
    match name {
        "Bash" | "PowerShell" => COMMAND,
        "Edit" | "Write" | "NotebookEdit" => FILE_CHANGE,
        "WebSearch" => WEB_SEARCH,
        "TodoWrite" | "TaskCreate" | "TaskUpdate" | "TaskList" | "TaskGet" => "todo_list",
        "Agent" | "Task" => SUB_AGENT,
        _ if name.starts_with("mcp__") => "mcp_tool_call",
        _ => "tool_use",
    }
}

/// The one thing that matters for the common kinds, and all arguments for any other.
pub(super) fn input(kind: &str, input: &Value) -> Contents {
    let field = match kind {
        COMMAND => "command",
        WEB_SEARCH => "query",
        SUB_AGENT => "prompt",
        _ => "",
    };
    let text = input[field].as_str().and_then(some_text);
    Contents {
        input: text.or_else(|| value_text(input)),
        output: None,
    }
}

/// How a call ended.
pub(super) struct Finished {
    pub(super) status: ToolStatus,
    pub(super) exit_code: Option<i64>,
    pub(super) bytes: ToolBytes,
    pub(super) contents: Contents,
}

/// `block` is what the model was given. `details` is what Claude Code itself knows, when it says so.
pub(super) fn finished(kind: &str, block: &Value, details: &Value) -> Finished {
    let failed = block["is_error"] == true;
    let mut bytes = ToolBytes::default();
    let mut exit_code = None;
    let given = text_of(&block["content"]);
    let output = match kind {
        COMMAND => {
            let (code, stdout, stderr) = if failed {
                failed_command(given.unwrap_or_default())
            } else if let Some(stdout) = details["stdout"].as_str() {
                let stderr = details["stderr"].as_str().unwrap_or_default();
                (exit_of(details), stdout.to_string(), stderr)
            } else {
                (None, given.unwrap_or_default(), "")
            };
            exit_code = code;
            bytes.stdout = stdout.len();
            bytes.stderr = stderr.len();
            some_text(&(stdout + stderr))
        }
        FILE_CHANGE if !failed => match file_change(details) {
            Some((change, diff)) => {
                bytes.diff = diff;
                value_text(&serde_json::json!([change]))
            }
            None => given,
        },
        SUB_AGENT if !failed => text_of(&details["content"]).or(given),
        _ => given,
    };
    if !matches!(kind, COMMAND | FILE_CHANGE) {
        bytes.result = json_bytes(Some(&block["content"]));
    }
    Finished {
        status: if failed {
            ToolStatus::Failed
        } else {
            ToolStatus::Completed
        },
        exit_code,
        bytes,
        contents: Contents {
            input: None,
            output,
        },
    }
}

/// Claude Code calls some codes no failure, such as 1 of `grep`. It then says what the code meant, but not
/// which one it was. A command that went to the background has none yet.
fn exit_of(details: &Value) -> Option<i64> {
    let is_open = details["interrupted"] == true
        || !details["returnCodeInterpretation"].is_null()
        || !details["backgroundTaskId"].is_null();
    (!is_open).then_some(0)
}

/// The code is the first line of the text, and nowhere else.
fn failed_command(text: String) -> (Option<i64>, String, &'static str) {
    let (first, rest) = text.split_once('\n').unwrap_or((&text, ""));
    let code = first.strip_prefix("Exit code ");
    match code.and_then(|code| code.parse().ok()) {
        Some(code) => (Some(code), rest.to_string(), ""),
        None => (None, text, ""),
    }
}

/// One file in the shape Codex has for it, and the size of its text.
fn file_change(details: &Value) -> Option<(Value, usize)> {
    let path = details["filePath"].as_str()?;
    if details["type"] == "create" {
        let content = details["content"].as_str()?;
        let change = serde_json::json!({"path": path, "kind": "add", "content": content});
        return Some((change, content.len()));
    }
    let mut diff = String::new();
    for hunk in details["structuredPatch"].as_array()? {
        let number = |name: &str| hunk[name].as_u64();
        diff += &format!(
            "@@ -{},{} +{},{} @@\n",
            number("oldStart")?,
            number("oldLines")?,
            number("newStart")?,
            number("newLines")?
        );
        for line in hunk["lines"].as_array()? {
            diff += line.as_str()?;
            diff.push('\n');
        }
    }
    let size = diff.len();
    let change = serde_json::json!({"path": path, "kind": "update", "unified_diff": diff});
    Some((change, size))
}

/// Text stays text, also when it comes in blocks. Anything else is given as JSON.
fn text_of(content: &Value) -> Option<String> {
    let Some(blocks) = content.as_array() else {
        return value_text(content);
    };
    let texts: Option<Vec<_>> = blocks.iter().map(|block| block["text"].as_str()).collect();
    match texts {
        Some(texts) => some_text(&texts.join("\n")),
        None => value_text(content),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn command(block: Value, details: Value) -> (ToolStatus, Option<i64>, Option<String>) {
        let done = finished(COMMAND, &block, &details);
        (done.status, done.exit_code, done.contents.output)
    }

    /// Every result here was printed by Claude Code 2.1.274.
    #[test]
    fn a_command_gives_its_code_when_claude_code_says_it() {
        let plain = json!({"stdout": "", "stderr": "", "interrupted": false});
        let quiet = json!({"content": "(Bash completed with no output)", "is_error": false});
        assert_eq!(
            command(quiet.clone(), plain.clone()),
            (ToolStatus::Completed, Some(0), None)
        );
        let failed = json!({"content": "Exit code 4\na\nb", "is_error": true});
        assert_eq!(
            command(failed, json!("Error: Exit code 4\na\nb")),
            (ToolStatus::Failed, Some(4), Some("a\nb".into()))
        );
        let mut nothing_found = plain.clone();
        nothing_found["returnCodeInterpretation"] = json!("No matches found");
        assert_eq!(command(quiet.clone(), nothing_found).1, None);
        let mut background = plain;
        background["backgroundTaskId"] = json!("b1");
        assert_eq!(command(quiet, background).1, None);
        let denied = json!({"content": "Permission to use Bash has been denied", "is_error": true});
        assert_eq!(command(denied, Value::Null).1, None);
    }

    #[test]
    fn an_edit_has_the_shape_it_has_for_codex() {
        let given = json!({"content": "The file a.txt has been updated successfully."});
        let details = json!({"type": "update", "filePath": "a.txt", "content": "SECOND", "originalFile": "FIRST",
            "structuredPatch": [{"oldStart": 1, "oldLines": 1, "newStart": 1, "newLines": 1,
                                 "lines": ["-FIRST", "+SECOND"]}]});
        let done = finished(FILE_CHANGE, &given, &details);
        let diff = "@@ -1,1 +1,1 @@\n-FIRST\n+SECOND\n";
        let output: Value = serde_json::from_str(&done.contents.output.unwrap()).unwrap();
        assert_eq!(
            output,
            json!([{"path": "a.txt", "kind": "update", "unified_diff": diff}])
        );
        assert_eq!(done.bytes.diff, diff.len());

        let created =
            json!({"type": "create", "filePath": "a.txt", "content": "NEW", "structuredPatch": []});
        let done = finished(FILE_CHANGE, &given, &created);
        let output: Value = serde_json::from_str(&done.contents.output.unwrap()).unwrap();
        assert_eq!(
            output,
            json!([{"path": "a.txt", "kind": "add", "content": "NEW"}])
        );

        // An edit that told nothing more still gives what the model was told.
        let done = finished(FILE_CHANGE, &given, &Value::Null);
        assert!(done.contents.output.unwrap().starts_with("The file a.txt"));
    }

    #[test]
    fn text_in_blocks_stays_text_and_a_picture_does_not_hide_it() {
        let texts = json!([{"type": "text", "text": "a"}, {"type": "text", "text": "b"}]);
        assert_eq!(text_of(&texts).as_deref(), Some("a\nb"));
        let mixed = json!([{"type": "text", "text": "a"}, {"type": "image", "source": {}}]);
        assert_eq!(text_of(&mixed), Some(mixed.to_string()));
        assert_eq!(text_of(&json!([])), None);
        assert_eq!(text_of(&Value::Null), None);
    }
}
