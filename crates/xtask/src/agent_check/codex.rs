//! Everything the check knows about Codex: its settings, its model protocol and its wrapper.

use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use agent_api::{
    backends::codex::{CodexBackend, CodexBackendConfig},
    AgentWrapperBackend,
};
use codex::{CodexClient, ExecStreamRequest, SandboxCommandRequest, SandboxPlatform};
use serde_json::{json, Value};

use super::{
    bench::{Bench, Place, Route, Unknown, World},
    protection::Approval,
    report::{Report, Row},
    script::{
        all_text, call, call_id, say, Call, Failure, Item, ModelRequest, Reply, Script, Turn,
        CACHED_TOKENS, INPUT_TOKENS, OUTPUT_TOKENS, REASONING_TOKENS, SECRET_IN_ERROR, WRITTEN,
    },
    server::{HttpReply, MCP_RESULT},
    Agent, BackendOptions, KEY_ENV,
};

mod edits;
mod forks;
mod host;
mod names;
mod rules;
mod settings;

pub struct Codex;

const CUSTOM_SETTINGS: &str = "backend.codex.config.v1";

impl Agent for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn target(&self) -> Option<&'static str> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => Some("aarch64-apple-darwin"),
            ("linux", "x86_64") => Some("x86_64-unknown-linux-musl"),
            ("linux", "aarch64") => Some("aarch64-unknown-linux-musl"),
            _ => None,
        }
    }

    fn program(&self, target: &str) -> String {
        format!("codex-{target}")
    }

    /// Both are in the model list built into 0.156.1. An unlisted model loses some tools.
    fn models(&self) -> [&'static str; 2] {
        ["gpt-5.5", "gpt-5.4"]
    }

    fn write_settings(&self, place: &Place) -> io::Result<()> {
        let [model, _] = self.models();
        let url = &place.server_url;
        fs::write(
            place.settings.join("config.toml"),
            format!(
                r#"model = "{model}"
model_provider = "check"
check_for_update_on_startup = false

[analytics]
enabled = false

[feedback]
enabled = false

# These look for their catalogues on the internet.
[features]
apps = false
plugins = false
remote_plugin = false

# Off by default, and the only source of to-do lists.
[tools.update_plan]
enabled = true

[model_providers.check]
name = "check"
base_url = "{url}/v1"
env_key = "{KEY_ENV}"
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0

[mcp_servers.check]
url = "{url}/mcp"
"#
            ),
        )
    }

    fn settings_text(&self, settings: &Value) -> String {
        let settings = settings.as_object().into_iter().flatten();
        settings
            .map(|(name, value)| format!("{name} = {value}\n"))
            .collect()
    }

    fn instructions_file(&self) -> &'static str {
        "AGENTS.md"
    }

    fn custom_settings(&self) -> (&'static str, Value, &'static str) {
        let settings = json!({"model_reasoning_summary": "detailed"});
        (CUSTOM_SETTINGS, settings, "detailed")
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
        include_str!("codex/setting_names.txt")
    }

    fn settings_file_in(&self, folder: &Path) -> PathBuf {
        folder.join(".codex/config.toml")
    }

    fn settings_env(&self, place: &Place) -> (&'static str, PathBuf) {
        ("CODEX_HOME", place.settings.clone())
    }

    fn backend(&self, place: &Place, options: BackendOptions) -> Arc<dyn AgentWrapperBackend> {
        Arc::new(CodexBackend::new(CodexBackendConfig {
            binary: Some(place.launcher.clone()),
            codex_home: Some(place.settings.clone()),
            allow_mcp_write: options.allow_mcp_write,
            allow_external_sandbox_exec: options.allow_external_sandbox,
            allow_approval_hooks: options.allow_approval_hooks,
            ..CodexBackendConfig::default()
        }))
    }

    fn is_run(&self, arguments: &str) -> bool {
        arguments
            .split_whitespace()
            .any(|word| word == "exec" || word == "app-server")
    }

    fn mcp_list_arguments(&self) -> &'static [&'static str] {
        &["mcp", "list", "--json"]
    }

    fn read_model_request(&self, target: &str, body: &Value) -> Option<ModelRequest> {
        if target.split('?').next() != Some("/v1/responses") {
            return None;
        }
        let items = body["input"].as_array()?.iter().filter_map(|item| {
            if let Some(output) = item.get("output") {
                return Some(Item::ToolOutput {
                    call_id: item["call_id"].as_str()?.to_string(),
                    text: all_text(output),
                });
            }
            (item["role"] == "user").then(|| Item::User(all_text(&item["content"])))
        });
        Some(ModelRequest {
            model: body["model"].as_str().map(str::to_string),
            effort: body["reasoning"]["effort"].as_str().map(str::to_string),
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

    fn replies_with(&self, tool: Call, answer: &str) -> Vec<Reply> {
        match tool {
            // The provider runs its own search within one reply, so the answer comes with it.
            Call::WebSearch(_) => vec![Reply::Turn(Turn {
                calls: vec![tool],
                say: Some(answer.into()),
                ..Turn::default()
            })],
            // What a sub-agent answers comes with a later call that waits for it.
            Call::SubAgent(_) => vec![
                call(tool),
                call(Call::WaitForSubAgent(String::new())),
                say(answer),
            ],
            _ => vec![call(tool), say(answer)],
        }
    }

    fn save_hooks(&self, world: &World, hooks: &[(&str, String)]) -> Result<(), String> {
        settings::save_hooks(world, hooks)
    }

    fn allow_mcp_tools(&self, world: &World) -> Result<(), String> {
        let file = world.place.settings.join("config.toml");
        let settings = fs::read_to_string(&file).map_err(|error| error.to_string())?;
        let server = format!("url = \"{}/mcp\"\n", world.place.server_url);
        let allowed = "default_tools_approval_mode = \"approve\"\n\n\
                       [mcp_servers.check.tools.change]\napproval_mode = \"approve\"\n";
        let settings = settings.replace(&server, &format!("{server}{allowed}"));
        fs::write(&file, settings).map_err(|error| error.to_string())
    }

    /// For commands Codex asks nobody in a run, and no hook either.
    fn needs_approval(&self, _level: &str) -> Approval {
        Approval {
            hook: "PermissionRequest",
            what: Call::McpChange,
            done: MCP_RESULT,
        }
    }

    fn unknown_events(&self) -> &'static [Unknown] {
        &[
            Unknown {
                route: Route::Run,
                what: "event",
                after: r#""type":"item.completed""#,
                changes: &[(
                    r#""type":"item.completed""#,
                    r#""type":"uaa_check_unknown""#,
                )],
            },
            Unknown {
                route: Route::Run,
                what: "item",
                after: r#""type":"item.completed","item":{"id":"item_0""#,
                changes: &[
                    (r#""id":"item_0""#, r#""id":"item_900""#),
                    (
                        r#""type":"command_execution""#,
                        r#""type":"uaa_check_unknown""#,
                    ),
                ],
            },
        ]
    }

    fn broken_line(&self) -> Option<&'static Unknown> {
        Some(&Unknown {
            route: Route::Run,
            what: "broken line",
            after: r#""type":"item.completed""#,
            changes: &[(r#"{"type":"#, r#"{"type"#)],
        })
    }

    fn not_claimed(&self) -> &'static [(&'static str, &'static str)] {
        if cfg!(target_os = "macos") {
            &[
                (
                    "a crash leaves no process behind",
                    "macOS does not end a command when the Codex that started it is gone. Whoever started \
                     the run has to look for what is left after a crash",
                ),
                super::protection::NO_SANDBOX_ON_MACOS,
            ]
        } else {
            &[]
        }
    }

    fn own_checks(&self, bench: &Bench, report: &mut Report) -> Result<(), String> {
        sandbox_command(bench, report)?;
        full_auto(bench, report)?;
        edits::all(bench, report)?;
        forks::all(bench, report)?;
        host::all(bench, report)?;
        rules::all(bench, report)?;
        settings::started_programs(bench, report)?;
        settings::approval_hooks(bench, report)?;
        settings::project_and_approvals(bench, report)
    }
}

/// The provider's documented error bodies.
fn failed(failure: Failure) -> HttpReply {
    let (status, error) = match failure {
        Failure::SignIn => (
            401,
            json!({"type": "invalid_request_error", "code": "invalid_api_key",
                   "message": format!("Incorrect API key provided: {SECRET_IN_ERROR}")}),
        ),
        Failure::UsageLimit => (
            429,
            json!({"type": "usage_limit_reached", "plan_type": "plus",
                   "resets_at": 1_999_999_999, "message": "The usage limit has been reached"}),
        ),
        Failure::RejectedModel => (
            400,
            json!({"type": "invalid_request_error", "code": "model_not_found",
                   "message": "The requested model does not exist"}),
        ),
        Failure::Server => (500, json!({"type": "server_error", "message": "failed"})),
    };
    HttpReply::json(status, &json!({"error": error}))
}

fn turn_events(turn: &Turn, round: usize) -> String {
    let mut body = String::new();
    let mut send = |kind: &str, mut event: Value| {
        event["type"] = kind.into();
        body.push_str(&format!("event: {kind}\ndata: {event}\n\n"));
    };
    let response_id = format!("resp_{round}");
    send("response.created", json!({"response": {"id": response_id}}));
    let mut index = 0;
    if let Some(thought) = &turn.think {
        let id = format!("rs_{round}");
        let item = |summary: Value| json!({"type": "reasoning", "id": id, "summary": summary});
        send(
            "response.output_item.added",
            json!({"output_index": index, "item": item(json!([]))}),
        );
        send(
            "response.reasoning_summary_part.added",
            json!({"item_id": id, "output_index": index, "summary_index": 0}),
        );
        for delta in halves(thought) {
            send(
                "response.reasoning_summary_text.delta",
                json!({"item_id": id, "output_index": index, "summary_index": 0, "delta": delta}),
            );
        }
        let summary = json!([{"type": "summary_text", "text": thought}]);
        send(
            "response.output_item.done",
            json!({"output_index": index, "item": item(summary)}),
        );
        index += 1;
    }
    for (at, call) in turn.calls.iter().enumerate() {
        let item = call_item(call, &call_id(round, at));
        for kind in ["response.output_item.added", "response.output_item.done"] {
            send(kind, json!({"output_index": index, "item": item}));
        }
        index += 1;
    }
    if let Some(text) = &turn.say {
        let id = format!("msg_{round}");
        let item = |content: Value| json!({"type": "message", "id": id, "role": "assistant", "content": content});
        send(
            "response.output_item.added",
            json!({"output_index": index, "item": item(json!([]))}),
        );
        for delta in halves(text) {
            send(
                "response.output_text.delta",
                json!({"item_id": id, "output_index": index, "content_index": 0, "delta": delta}),
            );
        }
        let content = json!([{"type": "output_text", "text": text, "annotations": []}]);
        send(
            "response.output_item.done",
            json!({"output_index": index, "item": item(content)}),
        );
    }
    send(
        "response.completed",
        json!({"response": {"id": response_id, "usage": {
            "input_tokens": INPUT_TOKENS, "input_tokens_details": {"cached_tokens": CACHED_TOKENS},
            "output_tokens": OUTPUT_TOKENS, "output_tokens_details": {"reasoning_tokens": REASONING_TOKENS},
            "total_tokens": INPUT_TOKENS + OUTPUT_TOKENS,
        }}}),
    );
    body
}

/// Real replies arrive in pieces.
fn halves(text: &str) -> [&str; 2] {
    let middle = (0..=text.len() / 2)
        .rev()
        .find(|at| text.is_char_boundary(*at))
        .unwrap_or(0);
    let (first, second) = text.split_at(middle);
    [first, second]
}

fn call_item(call: &Call, id: &str) -> Value {
    let function = |name: &str, namespace: Option<&str>, arguments: Value| {
        let mut item = json!({"type": "function_call", "id": format!("fc_{id}"), "call_id": id,
                              "name": name, "arguments": arguments.to_string()});
        if let Some(namespace) = namespace {
            item["namespace"] = namespace.into();
        }
        item
    };
    match call {
        Call::Shell(command) => function("exec_command", None, json!({"cmd": command})),
        Call::Escalate(command) => function(
            "exec_command",
            None,
            json!({"cmd": command, "sandbox_permissions": "require_escalated",
                   "justification": "the check asks for it"}),
        ),
        Call::WriteFile(name) => json!({
            "type": "custom_tool_call", "id": format!("ctc_{id}"), "call_id": id,
            "name": "apply_patch",
            "input": format!("*** Begin Patch\n*** Add File: {name}\n+{WRITTEN}\n*** End Patch"),
        }),
        Call::WebSearch(query) => json!({
            "type": "web_search_call", "id": format!("ws_{id}"), "status": "completed",
            "action": {"type": "search", "query": query},
        }),
        Call::ToDo(step) => function(
            "update_plan",
            None,
            json!({"plan": [{"step": step, "status": "in_progress"}]}),
        ),
        Call::SubAgent(task) => function(
            "spawn_agent",
            Some("multi_agent_v1"),
            json!({"message": task}),
        ),
        Call::WaitForSubAgent(spawned) => {
            let spawned: Value = serde_json::from_str(spawned).unwrap_or_default();
            function(
                "wait_agent",
                Some("multi_agent_v1"),
                json!({"targets": [spawned["agent_id"]], "timeout_ms": 10_000}),
            )
        }
        Call::McpChange => function("change", Some("mcp__check"), json!({})),
        Call::Mcp(text) => function("echo", Some("mcp__check"), json!({"text": text})),
        Call::Own(item) => {
            let mut item = item.clone();
            item["id"] = format!("ctc_{id}").into();
            item["call_id"] = id.into();
            item
        }
    }
}

fn client(place: &Place) -> codex::CodexClientBuilder {
    CodexClient::builder()
        .binary(&place.launcher)
        .codex_home(&place.settings)
        .working_dir(&place.work)
        .mirror_stdout(false)
        .quiet(true)
        .timeout(Duration::from_secs(30))
}

/// `codex sandbox` has no shared API. Its row is about requests that reach the CLI.
fn sandbox_command(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let world = bench.world("sandbox-command", Vec::new())?;
    let platform = if cfg!(target_os = "macos") {
        SandboxPlatform::Macos
    } else {
        SandboxPlatform::Linux
    };
    let request = SandboxCommandRequest::new(platform, ["/bin/echo", "from-the-sandbox"]);
    let ran = bench.block_on(client(&world.place).build().run_sandbox(request));
    report.check(
        Row::Requests,
        "wrapper",
        "the sandbox command runs a program",
        match ran {
            Ok(run) if run.status.success() && run.stdout.trim() == "from-the-sandbox" => Ok(()),
            Ok(run) => Err(format!("{}: {}", run.status, last_line(&run.stderr))),
            Err(error) => Err(error.to_string()),
        },
    );
    Ok(())
}

/// `--full-auto` is a safety setting of the wrapper crate that the shared API never sends.
fn full_auto(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let world = bench.world("full-auto", vec![Script::new("full auto", vec![say("ok")])])?;
    let help = world.cli(&["exec", "--help"])?;
    let request = ExecStreamRequest {
        prompt: "full auto".into(),
        ephemeral: false,
        ignore_rules: false,
        ignore_user_config: false,
        idle_timeout: None,
        output_last_message: None,
        output_schema: None,
        json_event_log: None,
    };
    let client = client(&world.place).json(true).full_auto(true).build();
    let env = world.env();
    let ended = bench.block_on(async {
        let control = client
            .stream_exec_with_env_overrides_control(request, &env)
            .await?;
        drop(control.events);
        control.completion.await
    });
    let sent = world
        .launches()
        .iter()
        .any(|launch| launch.arguments.contains("--full-auto"));
    report.check(
        Row::Requests,
        "wrapper",
        "only flags this version knows are sent",
        if sent && !help.contains("--full-auto") {
            let how = match ended {
                Ok(_) => "accepted it".to_string(),
                Err(_) => "refused to run".to_string(),
            };
            Err(format!(
                "`full_auto` sends --full-auto, which is not in its help, and the CLI {how}"
            ))
        } else {
            Ok(())
        },
    );
    Ok(())
}

fn last_line(text: &str) -> &str {
    text.trim().lines().last().unwrap_or("no message")
}
