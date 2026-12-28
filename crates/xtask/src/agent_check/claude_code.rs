//! Everything the check knows about Claude Code: its settings, its model protocol and its wrapper.

use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use agent_api::{
    backends::claude_code::{ClaudeCodeBackend, ClaudeCodeBackendConfig},
    AgentWrapperBackend,
};
use serde_json::{json, Value};

use super::{
    bench::{Bench, Place, Route, Unknown, World},
    home::Change,
    protection::{Approval, APPROVED},
    report::Report,
    script::{
        all_text, call_id, Call, Failure, Item, ModelRequest, Reply, Turn, CACHED_TOKENS,
        INPUT_TOKENS, OUTPUT_TOKENS, REASONING_TOKENS, SECRET_IN_ERROR, WRITTEN,
    },
    server::{HttpReply, MCP_RESULT},
    Agent, BackendOptions, HOME_ADDITIONS, KEY_ENV,
};

mod names;
mod protection;
mod settings;
mod sub_agents;

pub struct ClaudeCode;

const CUSTOM_SETTINGS: &str = "backend.claude_code.config.v1";

impl Agent for ClaudeCode {
    fn id(&self) -> &'static str {
        "claude_code"
    }

    fn target(&self) -> Option<&'static str> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => Some("darwin-arm64"),
            ("linux", "x86_64") => Some("linux-x64"),
            _ => None,
        }
    }

    fn program(&self, _target: &str) -> String {
        "package/claude".into()
    }

    fn models(&self) -> [&'static str; 2] {
        ["claude-sonnet-4-6", "claude-opus-4-6"]
    }

    /// The key comes from the environment, as it does for a person who has one.
    fn write_settings(&self, place: &Place) -> io::Result<()> {
        let [model, _] = self.models();
        let url = &place.server_url;
        let settings = json!({
            "model": model,
            "apiKeyHelper": format!("printf %s \"${KEY_ENV}\""),
            "env": {
                "ANTHROPIC_BASE_URL": url,
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
                "CLAUDE_CODE_MAX_RETRIES": "0",
            },
        });
        fs::write(place.settings.join("settings.json"), settings.to_string())?;
        let state = json!({"mcpServers": {"check": {"type": "http", "url": format!("{url}/mcp")}}});
        fs::write(place.settings.join(".claude.json"), state.to_string())
    }

    fn settings_text(&self, settings: &Value) -> String {
        settings.to_string()
    }

    fn instructions_file(&self) -> &'static str {
        "CLAUDE.md"
    }

    fn custom_settings(&self) -> (&'static str, Value, &'static str) {
        let settings = json!({"language": "SETTING-MARK"});
        (CUSTOM_SETTINGS, settings, "Always respond in SETTING-MARK")
    }

    fn setting_names(
        &self,
        program: &Path,
        home: &Path,
        known: &BTreeSet<&str>,
    ) -> Result<BTreeSet<String>, String> {
        names::read(program, home, known)
    }

    fn sorted_setting_names(&self) -> &'static str {
        include_str!("claude_code/setting_names.txt")
    }

    fn settings_file_in(&self, folder: &Path) -> PathBuf {
        folder.join(".claude/settings.json")
    }

    fn settings_env(&self, place: &Place) -> (&'static str, PathBuf) {
        ("CLAUDE_CONFIG_DIR", place.settings.clone())
    }

    fn backend(&self, place: &Place, options: BackendOptions) -> Arc<dyn AgentWrapperBackend> {
        Arc::new(ClaudeCodeBackend::new(ClaudeCodeBackendConfig {
            binary: Some(place.launcher.clone()),
            claude_home: Some(place.settings.clone()),
            allow_mcp_write: options.allow_mcp_write,
            allow_external_sandbox_exec: options.allow_external_sandbox,
            allow_approval_hooks: options.allow_approval_hooks,
            ..ClaudeCodeBackendConfig::default()
        }))
    }

    fn is_run(&self, arguments: &str) -> bool {
        // The questions before a run are asked this way.
        let is = |name: &str| arguments.split_whitespace().any(|word| word == name);
        is("--print") && !is("--input-format")
    }

    fn mcp_list_arguments(&self) -> &'static [&'static str] {
        &["mcp", "list"]
    }

    fn read_model_request(&self, target: &str, body: &Value) -> Option<ModelRequest> {
        if target.split('?').next() != Some("/v1/messages") {
            return None;
        }
        let messages = body["messages"].as_array()?.iter();
        let items = messages
            .filter(|message| message["role"] == "user")
            .flat_map(|message| match &message["content"] {
                Value::Array(blocks) => blocks.iter().filter_map(item).collect(),
                text => vec![Item::User(all_text(text))],
            });
        Some(ModelRequest {
            model: body["model"].as_str().map(str::to_string),
            effort: body["output_config"]["effort"].as_str().map(str::to_string),
            text: all_text(body),
            items: items.collect(),
        })
    }

    fn write_model_reply(&self, reply: &Reply, round: usize) -> HttpReply {
        match reply {
            Reply::Turn(turn) => HttpReply {
                status: 200,
                content_type: "text/event-stream",
                body: turn_events(turn, round),
            },
            Reply::Fail(failure) => failed(*failure),
            Reply::Hang => HttpReply::json(500, &json!({})),
        }
    }

    fn save_hooks(&self, world: &World, hooks: &[(&str, String)]) -> Result<(), String> {
        let hooks = hooks.iter().map(|(event, command)| {
            let hook = json!([{"hooks": [{"type": "command", "command": command}]}]);
            (event.to_string(), hook)
        });
        let hooks: serde_json::Map<_, _> = hooks.collect();
        protection::change_settings(world, |settings| settings["hooks"] = hooks.into())
    }

    fn allow_mcp_tools(&self, world: &World) -> Result<(), String> {
        let allowed = json!({"allow": ["mcp__check", "mcp__check__change"]});
        protection::change_settings(world, |settings| settings["permissions"] = allowed)
    }

    /// `read_only` asks no `PermissionRequest` hook and has no tool that writes files.
    fn needs_approval(&self, level: &str) -> Approval {
        if level == "read_only" {
            return Approval {
                hook: "PreToolUse",
                what: Call::McpChange,
                done: MCP_RESULT,
            };
        }
        Approval {
            hook: "PermissionRequest",
            what: Call::WriteFile(format!("../extra/{APPROVED}")),
            done: "File created successfully",
        }
    }

    fn unknown_events(&self) -> &'static [Unknown] {
        &[
            Unknown {
                route: Route::Run,
                what: "event",
                after: r#"{"type":"assistant""#,
                changes: &[(r#"{"type":"assistant""#, r#"{"type":"uaa_check_unknown""#)],
            },
            Unknown {
                route: Route::Run,
                what: "item",
                after: r#""input":{"command":"#,
                changes: &[(r#""type":"tool_use""#, r#""type":"uaa_check_unknown""#)],
            },
        ]
    }

    fn broken_line(&self) -> Option<&'static Unknown> {
        Some(&Unknown {
            route: Route::Run,
            what: "broken line",
            after: r#"{"type":"assistant""#,
            changes: &[(r#"{"type":"#, r#"{"type"#)],
        })
    }

    fn not_claimed(&self) -> &'static [(&'static str, &'static str)] {
        const HOME: (&str, &str) = (
            HOME_ADDITIONS,
            "Claude Code has no switch for these: logs of its MCP servers in ~/.cache/claude-cli-nodejs (on macOS \
             ~/Library/Caches/claude-cli-nodejs), logs of npm in ~/.npm/_logs, the empty folders \
             ~/.config/anthropic and ~/.claude/bridge-spawn, and one line in the user's global git ignore file. The \
             user accepted them on 2026-12-27. The contract for its runs says when they are written and what they \
             hold",
        );
        if cfg!(target_os = "macos") {
            &[
                HOME,
                super::protection::NO_SANDBOX_ON_MACOS,
                (
                    sub_agents::ADMINISTRATOR,
                    "On macOS these settings have fixed places that only an administrator can change, and a \
                     program cannot be shown other ones. Tests with a stand-in cover it",
                ),
                (
                    "a crash leaves no process behind",
                    "macOS does not end a command when the Claude Code that started it is gone. Whoever started \
                     the run has to look for what is left after a crash",
                ),
            ]
        } else {
            &[HOME]
        }
    }

    fn may_change_in_home(&self, change: &Change) -> bool {
        let parts: Vec<_> = change
            .path
            .iter()
            .map(|part| part.to_string_lossy())
            .collect();
        let mut parts: Vec<&str> = parts.iter().map(AsRef::as_ref).collect();
        if cfg!(target_os = "macos") {
            // The place for caches there. The rest of the path is the same.
            match parts[..] {
                ["Library"] => parts = vec![".cache"],
                ["Library", "Caches", ..] => drop(parts.splice(..2, [".cache"])),
                _ => {}
            }
        }
        match parts[..] {
            [".cache"]
            | [".cache", "claude-cli-nodejs"]
            | [".cache", "claude-cli-nodejs", _]
            | [".npm"]
            | [".npm", "_logs"]
            | [".config", "anthropic"]
            | [".claude", "bridge-spawn"] => change.is_new_folder(),
            [".cache", "claude-cli-nodejs", _, server] => {
                server.starts_with("mcp-logs-") && change.is_new_folder()
            }
            [".cache", "claude-cli-nodejs", _, server, file] => {
                server.starts_with("mcp-logs-") && file.ends_with(".jsonl") && change.is_new_file()
            }
            [".npm", "_logs", file] => file.ends_with("-debug-0.log") && change.is_new_file(),
            [".config", "git", "ignore"] => change.only_adds_line("**/.claude/.cc-writes/"),
            _ => false,
        }
    }

    fn own_checks(&self, bench: &Bench, report: &mut Report) -> Result<(), String> {
        settings::effort_words(bench, report)?;
        settings::hooks(bench, report)?;
        protection::all(bench, report)?;
        sub_agents::all(bench, report)
    }
}

/// Claude Code puts its own reminders beside the prompt, as text of the user. They are no prompt.
fn item(block: &Value) -> Option<Item> {
    match block["type"].as_str()? {
        "tool_result" => Some(Item::ToolOutput {
            call_id: block["tool_use_id"].as_str()?.to_string(),
            text: all_text(&block["content"]),
        }),
        "text" => {
            let text = block["text"].as_str()?;
            let is_reminder = text.trim_start().starts_with("<system-reminder>");
            (!is_reminder).then(|| Item::User(text.to_string()))
        }
        _ => None,
    }
}

/// The provider's documented error bodies.
fn failed(failure: Failure) -> HttpReply {
    let (status, kind, message) = match failure {
        Failure::SignIn => (
            401,
            "authentication_error",
            format!("invalid x-api-key: {SECRET_IN_ERROR}"),
        ),
        Failure::UsageLimit => (
            429,
            "rate_limit_error",
            "This request would exceed your account's rate limit.".into(),
        ),
        Failure::RejectedModel => (404, "not_found_error", "model: not-there".into()),
        Failure::Server => (500, "api_error", "Internal server error".into()),
    };
    let error = json!({"type": "error", "error": {"type": kind, "message": message}});
    HttpReply::json(status, &error)
}

fn turn_events(turn: &Turn, round: usize) -> String {
    let mut blocks = Vec::new();
    if let Some(thought) = &turn.think {
        blocks.push((
            json!({"type": "thinking", "thinking": "", "signature": ""}),
            vec![
                json!({"type": "thinking_delta", "thinking": thought}),
                json!({"type": "signature_delta", "signature": "c2lnbmVk"}),
            ],
        ));
    }
    let say = turn.say.iter().map(|text| {
        let delta = json!({"type": "text_delta", "text": text});
        (json!({"type": "text", "text": ""}), vec![delta])
    });
    blocks.extend(say);
    for (at, call) in turn.calls.iter().enumerate() {
        let (name, input) = tool_use(call);
        blocks.push((
            json!({"type": "tool_use", "id": call_id(round, at), "name": name, "input": {}}),
            vec![json!({"type": "input_json_delta", "partial_json": input.to_string()})],
        ));
    }

    let mut body = String::new();
    let mut send = |kind: &str, mut event: Value| {
        event["type"] = kind.into();
        body.push_str(&format!("event: {kind}\ndata: {event}\n\n"));
    };
    // The provider counts the cached part apart from the rest.
    let input = json!({
        "input_tokens": INPUT_TOKENS - CACHED_TOKENS, "cache_read_input_tokens": CACHED_TOKENS,
        "cache_creation_input_tokens": 0, "output_tokens": 1,
    });
    let message = json!({
        "id": format!("msg_{round}"), "type": "message", "role": "assistant",
        "model": "claude-sonnet-4-6", "content": [], "stop_reason": null, "stop_sequence": null,
        "usage": input,
    });
    send("message_start", json!({ "message": message }));
    for (index, (start, deltas)) in blocks.into_iter().enumerate() {
        send(
            "content_block_start",
            json!({"index": index, "content_block": start}),
        );
        for delta in deltas {
            send(
                "content_block_delta",
                json!({"index": index, "delta": delta}),
            );
        }
        send("content_block_stop", json!({ "index": index }));
    }
    let reason = if turn.calls.is_empty() {
        "end_turn"
    } else {
        "tool_use"
    };
    send(
        "message_delta",
        json!({"delta": {"stop_reason": reason, "stop_sequence": null},
               "usage": {"output_tokens": OUTPUT_TOKENS,
                         "output_tokens_details": {"thinking_tokens": REASONING_TOKENS}}}),
    );
    send("message_stop", json!({}));
    body
}

fn tool_use(call: &Call) -> (String, Value) {
    let (name, input) = match call {
        Call::Shell(command) => ("Bash", json!({ "command": command })),
        Call::Escalate(command) => (
            "Bash",
            json!({"command": command, "dangerouslyDisableSandbox": true}),
        ),
        Call::WriteFile(name) => ("Write", json!({"file_path": name, "content": WRITTEN})),
        Call::WebSearch(query) => ("WebSearch", json!({ "query": query })),
        Call::ToDo(step) => (
            "TaskCreate",
            json!({"subject": "a step", "description": step}),
        ),
        Call::SubAgent(task) => (
            "Agent",
            json!({"description": "a task", "prompt": task, "subagent_type": "general-purpose",
                   "run_in_background": false}),
        ),
        // It answers in the call that started it.
        Call::WaitForSubAgent(_) => ("Bash", json!({"command": "true"})),
        Call::McpChange => ("mcp__check__change", json!({})),
        Call::Mcp(text) => ("mcp__check__echo", json!({ "text": text })),
        Call::Own(call) => {
            let name = call["name"].as_str().unwrap_or_default().to_string();
            return (name, call["input"].clone());
        }
    };
    (name.to_string(), input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_check::home::Entry;

    fn accepted(path: &str, before: Option<Entry>, after: Option<Entry>) -> bool {
        let path = path.into();
        ClaudeCode.may_change_in_home(&Change {
            path,
            before,
            after,
        })
    }

    #[test]
    fn only_the_accepted_files_may_change_in_the_home() {
        let file = |text: &str| Some(Entry::File(text.into()));
        for folder in [
            ".npm/_logs",
            ".config/anthropic",
            ".claude/bridge-spawn",
            ".cache/claude-cli-nodejs/-work/mcp-logs-check",
        ] {
            assert!(accepted(folder, None, Some(Entry::Folder)), "{folder}");
            assert!(!accepted(folder, None, file("")), "{folder}");
            assert!(!accepted(folder, Some(Entry::Folder), None), "{folder}");
            let inside = format!("{folder}/other");
            assert!(!accepted(&inside, None, file("")), "{inside}");
        }
        for log in [
            ".npm/_logs/2026-12-27T08_08_58_368Z-debug-0.log",
            ".cache/claude-cli-nodejs/-work/mcp-logs-check/2026-12-27.jsonl",
        ] {
            assert!(accepted(log, None, file("log")), "{log}");
            assert!(!accepted(log, file("log"), file("changed")), "{log}");
        }
        for other in [".npm/_cacache", ".config/other", ".claude/projects"] {
            assert!(!accepted(other, None, Some(Entry::Folder)), "{other}");
        }
        // Only a Mac has the logs of MCP servers there, and nothing else in that folder is accepted.
        let on_mac = cfg!(target_os = "macos");
        for (path, right) in [
            ("Library", on_mac),
            ("Library/Caches", on_mac),
            (
                "Library/Caches/claude-cli-nodejs/-work/mcp-logs-check",
                on_mac,
            ),
            ("Library/Caches/other", false),
            ("Library/Preferences", false),
        ] {
            assert_eq!(accepted(path, None, Some(Entry::Folder)), right, "{path}");
        }
        let ignore = ".config/git/ignore";
        let line = "**/.claude/.cc-writes/";
        assert!(accepted(
            ignore,
            file("own\n"),
            file(&format!("own\n\n{line}\n"))
        ));
        assert!(!accepted(ignore, file("own\n"), file(&format!("{line}\n"))));
        assert!(!accepted(ignore, file("own\n"), file("own\nother\n")));
        assert!(!accepted(".gitconfig", file(""), file(line)));
    }
}
