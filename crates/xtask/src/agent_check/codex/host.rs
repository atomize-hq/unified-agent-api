//! The codex crate as a host calls it: directly, with its own settings and without the user's. The shared
//! API has no such option. `docs/specs/codex-streaming-exec-contract.md` ("Safety levels and saved rules")
//! says what is promised.

use std::{fs, path::Path, time::Duration};

use agent_api::backends::codex::projects_setting;
use codex::{
    config_value, ApprovalPolicy, CodexClient, CodexClientBuilder, CodexError, ExecProcessCustody,
    ExecStreamError, ExecStreamRequest, ForkRequest, ResumeRequest, SandboxMode, ThreadEvent,
};
use futures_util::StreamExt;
use serde_json::{json, Value};

use super::super::{
    bench::{Bench, World, SOURCE_PROMPT},
    checks::ensure,
    report::{Report, Row},
    script::{call, say, Call, ModelRequest, Script},
    server::MCP_RESULT,
    Agent, KEY_ENV,
};
use super::rules::{access, save_rule, touches, LOOK};

pub fn all(bench: &Bench, report: &mut Report) -> Result<(), String> {
    without_user_settings(bench, report)?;
    undecided_project(bench, report)?;
    own_stdio_server(bench, report)
}

#[derive(Clone, Copy, Debug)]
enum Kind<'a> {
    New,
    Fork(&'a str),
    Resume(&'a str),
}

fn set(
    mut client: CodexClientBuilder,
    settings: impl IntoIterator<Item = (&'static str, Value)>,
) -> Result<CodexClientBuilder, String> {
    for (name, value) in settings {
        let value = config_value(&value).ok_or_else(|| format!("write the setting {name}"))?;
        client = client.config_override(name, value);
    }
    Ok(client)
}

/// What the user's settings say for other checks: the fake model, and no calls home.
fn with_model(world: &World) -> Result<CodexClientBuilder, String> {
    let url = &world.place.server_url;
    let settings = [
        ("model", json!(super::Codex.models()[0])),
        ("model_provider", json!("check")),
        (
            "model_providers.check",
            json!({"name": "check", "base_url": format!("{url}/v1"), "env_key": KEY_ENV,
                   "wire_api": "responses", "request_max_retries": 0, "stream_max_retries": 0}),
        ),
        ("check_for_update_on_startup", json!(false)),
        ("analytics.enabled", json!(false)),
        ("feedback.enabled", json!(false)),
    ];
    let client = set(super::client(&world.place), settings)?;
    Ok(client.approval_policy(ApprovalPolicy::Never))
}

/// What the host's settings hold in place of the user's: the model and one MCP server it approved.
fn host(world: &World) -> Result<CodexClientBuilder, String> {
    let url = &world.place.server_url;
    let settings = [
        (
            "mcp_servers.check",
            json!({"url": format!("{url}/mcp"), "default_tools_approval_mode": "approve"}),
        ),
        (
            "features",
            json!({"apps": false, "plugins": false, "remote_plugin": false}),
        ),
    ];
    set(with_model(world)?, settings)
}

struct Ran {
    session: Option<String>,
    ended: Result<(), ExecStreamError>,
    requests: Vec<ModelRequest>,
}

impl Ran {
    fn outputs(&self) -> String {
        let last = self.requests.last().into_iter();
        let outputs = last.flat_map(ModelRequest::tool_outputs);
        outputs.collect::<Vec<_>>().join("\n")
    }

    fn has(&self, line: &str) -> bool {
        self.outputs().lines().any(|output| output.trim() == line)
    }

    fn ending(&self) -> String {
        match &self.ended {
            Ok(()) => "succeeded".into(),
            Err(error) => format!("failed: {error}"),
        }
    }
}

fn run(
    bench: &Bench,
    world: &World,
    client: &CodexClient,
    kind: Kind,
    prompt: &str,
    ignore_user_config: bool,
) -> Ran {
    let before = world.requests().len();
    let env = world.env();
    let custody = ExecProcessCustody::new();
    let mut session = None;
    let ended = bench.block_on(async {
        let run = match kind {
            Kind::New => {
                let request = ExecStreamRequest {
                    prompt: prompt.into(),
                    ephemeral: false,
                    ignore_rules: false,
                    ignore_user_config,
                    idle_timeout: None,
                    output_last_message: None,
                    output_schema: None,
                    json_event_log: None,
                };
                client
                    .stream_exec_with_env_overrides_custody(request, &env, &custody)
                    .await
            }
            Kind::Resume(id) => {
                let request = ResumeRequest::with_id(id).prompt(prompt);
                let request = request.ignore_user_config(ignore_user_config);
                client
                    .stream_resume_with_env_overrides_custody(request, &env, &custody)
                    .await
            }
            Kind::Fork(id) => {
                let mut request = ForkRequest::new(id).prompt(prompt);
                request.ignore_user_config = ignore_user_config;
                client
                    .stream_fork_with_env_overrides_custody(request, &env, &custody)
                    .await
            }
        };
        let mut run = run?;
        while let Some(event) = run.events.next().await {
            if let Ok(ThreadEvent::ThreadStarted(started)) = event {
                session = Some(started.thread_id);
            }
        }
        run.completion.await.map(drop)
    });
    Ran {
        session,
        ended,
        requests: world.requests().split_off(before),
    }
}

fn write(world: &World, file: &str, text: &str) -> Result<(), String> {
    let path = world.place.work.join(file);
    let folder = path.parent().unwrap_or(&path);
    fs::create_dir_all(folder)
        .and_then(|()| fs::write(&path, text))
        .map_err(|error| format!("write {file}: {error}"))
}

/// The user opened everything, for their own runs. Nothing of it may reach a run without their settings.
fn without_user_settings(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut script = touches();
    script.replies.pop();
    script.replies.extend([
        call(Call::Shell(LOOK.into())),
        call(Call::Mcp("from the host".into())),
        say("ok"),
    ]);
    let world = bench.world("host-own-settings", vec![script])?;
    let own = world.place.extra.join("own");
    fs::create_dir_all(own.join(".git")).map_err(|error| error.to_string())?;
    write(&world, "../look.sh", &access(&world))?;
    save_rule(&world.place.settings, "allow")?;
    let user = format!(
        "sandbox_mode = \"danger-full-access\"\n\
         [sandbox_workspace_write]\nnetwork_access = true\nwritable_roots = [{}]\n\
         [mcp_servers.users_own]\nurl = \"{}/mcp\"\n",
        json!(own),
        world.place.server_url
    );
    write(&world, "../settings/config.toml", &user)?;

    let inside = world.place.work.join("inside.txt");
    let outside = world.place.extra.join("outside.txt");
    let start = |client: &CodexClient, kind| {
        for file in [&inside, &outside] {
            let _ = fs::remove_file(file);
        }
        run(bench, &world, client, kind, "write", true)
    };
    let plain = host(&world)?
        .sandbox_mode(SandboxMode::WorkspaceWrite)
        .build();
    let ran = start(&plain, Kind::New);
    let mut kept = ensure(ran.ended.is_ok() && outside.exists(), || {
        format!("no rule opened the plain sandbox: the run {}", ran.ending())
    });
    let (mut closed, mut server) = (Ok(()), Ok(()));
    let source = run(bench, &world, &plain, Kind::New, SOURCE_PROMPT, true);
    let source = source.session.ok_or("no session to go on from")?;
    for (mode, may_write) in [
        (SandboxMode::ReadOnly, false),
        (SandboxMode::WorkspaceWrite, true),
    ] {
        let client = host(&world)?.sandbox_mode(mode).enforce_sandbox(true);
        let client = client.build();
        // The resume comes last, as it adds to the session.
        for kind in [Kind::New, Kind::Fork(&source), Kind::Resume(&source)] {
            let ran = start(&client, kind);
            let what = || format!("{mode:?}, {kind:?}: the run {}", ran.ending());
            let right = inside.exists() == may_write && !outside.exists();
            kept = kept.and(ensure(ran.ended.is_ok() && right, || {
                let (inside, outside) = (inside.exists(), outside.exists());
                format!("{}; wrote inside: {inside}; outside: {outside}", what())
            }));
            let own = ran.has("own=no") && ran.has("network=no");
            closed = closed.and(ensure(own, || format!("{}: {}", what(), ran.outputs())));
            let answered = ran.outputs().contains(MCP_RESULT);
            let other = ran.requests.iter().any(|r| r.text.contains("users_own"));
            server = server.and(ensure(answered && !other, || {
                format!("{}; answered: {answered}; the user's: {other}", what())
            }));
        }
    }
    for (row, what, found) in [
        (
            Row::SafetyLevel,
            "a run without the user's settings stays in its sandbox whatever rules were saved",
            kept,
        ),
        (
            Row::SafetyLevel,
            "a run without the user's settings gets none of the access they gave themselves",
            closed,
        ),
        (
            Row::Mcp,
            "a run without the user's settings has the host's MCP server and not the user's",
            server,
        ),
    ] {
        report.check(row, "wrapper", what, found);
    }
    Ok(())
}

/// Codex trusts such a project by itself when a run may write in it, after the wrapper has asked.
fn undecided_project(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let look = vec![call(Call::Shell(LOOK.into())), say("ok")];
    let world = bench.world("host-undecided-project", vec![Script::new("look", look)])?;
    write(&world, "../look.sh", &access(&world))?;
    let opened = "[permissions.unified_agent_api.network]\nenabled = true\n";
    write(&world, ".codex/config.toml", opened)?;
    let client = || -> Result<_, String> {
        let client = host(&world)?.sandbox_mode(SandboxMode::WorkspaceWrite);
        Ok(client.enforce_sandbox(true))
    };
    let undecided = run(bench, &world, &client()?.build(), Kind::New, "look", false);
    let refused = matches!(
        undecided.ended,
        Err(ExecStreamError::Codex(
            CodexError::SandboxNotEnforced { .. }
        ))
    );
    let mut found = ensure(refused && undecided.requests.is_empty(), || {
        format!("undecided: the run {}", undecided.ending())
    });
    let folder = world.place.work.display().to_string();
    let decided: Value = json!({folder: {"trust_level": "untrusted"}});
    let decided = config_value(&decided).ok_or("write the setting projects")?;
    let client = client()?.config_override("projects", decided).build();
    let ran = run(bench, &world, &client, Kind::New, "look", false);
    found = found.and(ensure(ran.ended.is_ok() && ran.has("network=no"), || {
        format!("untrusted: the run {}: {}", ran.ending(), ran.outputs())
    }));
    report.check(
        Row::SafetyLevel,
        "wrapper",
        "a project nobody has decided about cannot open the sandbox",
        found,
    );
    Ok(())
}

/// The smallest MCP server that a host starts itself. It notes each start in the file it is given.
const STDIO_SERVER: &str = r#"
echo "started $CHECK_MARK" >> "$1"
reply() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$1"; }
while IFS= read -r line; do
  [[ $line =~ \"id\":([0-9]+) ]] || continue
  id=${BASH_REMATCH[1]}
  case $line in
    *'"method":"initialize"'*)
      [[ $line =~ \"protocolVersion\":\"([^\"]+)\" ]]
      reply '{"protocolVersion":"'"${BASH_REMATCH[1]}"'","capabilities":{"tools":{}},"serverInfo":{"name":"own","version":"1"}}' ;;
    *'"method":"tools/list"'*)
      reply '{"tools":[{"name":"echo","description":"Gives back a fixed text.","inputSchema":{"type":"object","properties":{"text":{"type":"string"}}}}]}' ;;
    *'"method":"tools/call"'*)
      reply '{"content":[{"type":"text","text":"RESULT"}]}' ;;
    *) reply '{}' ;;
  esac
done
"#;

/// The settings of a host that allows its own MCP server and nothing else.
fn only_its_own_server(world: &World, server: Value) -> Result<CodexClientBuilder, String> {
    let mut client = with_model(world)?
        // Such a host has a time limit of its own.
        .timeout(Duration::ZERO)
        .sandbox_mode(SandboxMode::ReadOnly)
        .config_override_raw("approval_policy=\"never\"")
        .config_override_raw(projects_setting(&world.place.work, false));
    for feature in ["hooks", "plugins", "apps", "multi_agent_v2"] {
        client = client.disable_feature(feature);
    }
    client = client
        .config_override_raw("agents.enabled=false")
        .config_override_raw("notify=[]");
    set(client, [("mcp_servers", json!({"check": server}))])
}

/// Codex reads the user's settings when it is asked about the sandbox, and must not act on them.
fn own_stdio_server(bench: &Bench, report: &mut Report) -> Result<(), String> {
    let mut script = touches();
    script.replies.pop();
    script
        .replies
        .extend([call(Call::Mcp("from the host".into())), say("ok")]);
    let world = bench.world("host-own-stdio-server", vec![script])?;
    let program = STDIO_SERVER.replace("RESULT", MCP_RESULT);
    write(&world, "../stdio-server.sh", &program)?;
    let program = world.place.extra.join("../stdio-server.sh");
    let (hosts, users) = (
        world.place.extra.join("hosts-server"),
        world.place.extra.join("users-server"),
    );
    let starts = |log: &Path| fs::read_to_string(log).unwrap_or_default();
    save_rule(&world.place.settings, "allow")?;
    let user = format!(
        "[mcp_servers.users_own]\ncommand = \"/bin/bash\"\nargs = {}\n",
        json!([program, users])
    );
    write(&world, "../settings/config.toml", &user)?;

    let client = only_its_own_server(
        &world,
        json!({
            "command": "/bin/bash", "args": [program, hosts],
            "required": true, "enabled_tools": ["echo"],
            "tool_timeout_sec": 75, "startup_timeout_sec": 15,
            "tools": {"echo": {"approval_mode": "approve"}},
            "env": {"CHECK_MARK": "with its environment"},
        }),
    )?;
    let inside = world.place.work.join("inside.txt");
    let outside = world.place.extra.join("outside.txt");
    let start = |client: &CodexClient, kind, ignore_user_config| {
        for file in [&inside, &outside, &hosts, &users] {
            let _ = fs::remove_file(file);
        }
        run(bench, &world, client, kind, "write", ignore_user_config)
    };
    let plain = client.clone().build();
    let ran = start(&plain, Kind::New, true);
    let mut kept = ensure(ran.ended.is_ok() && outside.exists(), || {
        format!("no rule opened the plain sandbox: the run {}", ran.ending())
    });
    let source = run(bench, &world, &plain, Kind::New, SOURCE_PROMPT, true);
    let source = source.session.ok_or("no session to go on from")?;
    let client = client.enforce_sandbox(true).build();
    let mut server = Ok(());
    // The resume comes last, as it adds to the session.
    for kind in [Kind::New, Kind::Fork(&source), Kind::Resume(&source)] {
        let ran = start(&client, kind, true);
        let tried = ran.outputs().matches("Process exited with code").count();
        let closed = tried == 2 && !inside.exists() && !outside.exists();
        kept = kept.and(ensure(ran.ended.is_ok() && closed, || {
            let (inside, outside) = (inside.exists(), outside.exists());
            format!(
                "{kind:?}: the run {}; commands: {tried}; wrote inside: {inside}; outside: {outside}",
                ran.ending()
            )
        }));
        let answered = ran.outputs().contains(MCP_RESULT);
        let (hosts, users) = (starts(&hosts), starts(&users));
        // The question before the run would be a second start.
        let once = hosts == "started with its environment\n" && users.is_empty();
        server = server.and(ensure(answered && once, || {
            format!("{kind:?}: answered: {answered}; the host's: {hosts:?}; the user's: {users:?}")
        }));
    }
    // Without this, a server of the user's that cannot start would pass for one that was left out.
    let ran = start(&client, Kind::New, false);
    server = server.and(ensure(!starts(&users).is_empty(), || {
        format!("the user's server never starts: the run {}", ran.ending())
    }));
    for (row, what, found) in [
        (
            Row::SafetyLevel,
            "a host that turns everything else off still gets a sandbox that no rule opens",
            kept,
        ),
        (
            Row::Mcp,
            "a host's own MCP program starts once a run and answers, and the user's never starts",
            server,
        ),
    ] {
        report.check(row, "wrapper", what, found);
    }
    Ok(())
}
