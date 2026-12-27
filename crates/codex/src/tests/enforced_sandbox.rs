use std::path::PathBuf;

use futures_util::StreamExt;
use serde_json::{json, Value};

use super::*;
use crate::{ExecProcessCustody, ExecStreamError, ExecStreamRequest, ForkRequest, ResumeRequest};

const NAME: &str = "unified_agent_api";

/// Logs every command line, answers the question with `answers` and runs like Codex.
struct Fake {
    dir: tempfile::TempDir,
    binary: PathBuf,
}

impl Fake {
    fn new(settings: Value, limits: Value) -> Self {
        Self::with_layers(settings, limits, json!([]))
    }

    /// The layers go from the strongest to the weakest.
    fn with_layers(settings: Value, limits: Value, layers: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let answers = [
            json!({"id": 0, "result": {"codexHome": dir.path()}}),
            json!({"method": "some/notice", "params": {}}),
            json!({"id": 2, "result": {"requirements": limits}}),
            json!({"id": 3, "result": {"data": [{"cwd": "/work", "hooks": []}]}}),
            json!({"id": 1, "result": {"config": settings, "layers": layers}}),
        ];
        let answers = answers.map(|answer| format!("{answer}\n")).concat();
        std_fs::write(dir.path().join("answers"), answers).unwrap();
        let script = r#"#!/bin/bash
here=$(dirname "$0")
printf '%s\n' "$PWD|$MARK|$*" >> "$here/log"
if [ "${@: -1}" = app-server ]; then
  for _ in 1 2 3 4 5; do read -r line; echo "$line" >> "$here/asked"; done
  [ -e "$here/hangs" ] && sleep 60
  cat "$here/answers"
  cat > /dev/null
  exit 0
fi
cat > /dev/null
echo '{"type":"thread.started","thread_id":"thread-1"}'
"#;
        let binary = write_fake_codex(dir.path(), script);
        Self { dir, binary }
    }

    fn client(&self, mode: SandboxMode) -> crate::CodexClientBuilder {
        CodexClient::builder()
            .binary(&self.binary)
            .working_dir(self.dir.path())
            .timeout(Duration::from_secs(20))
            .mirror_stdout(false)
            .quiet(true)
            .auto_reasoning_defaults(false)
            .approval_policy(ApprovalPolicy::Never)
            .sandbox_mode(mode)
            .enforce_sandbox(true)
    }

    /// The command lines so far, without folder and environment.
    fn runs(&self) -> Vec<String> {
        let log = std_fs::read_to_string(self.dir.path().join("log")).unwrap_or_default();
        log.lines().map(String::from).collect()
    }

    async fn wait_for_runs(&self, runs: usize) {
        while self.runs().len() < runs {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

/// What Codex 0.156.1 answers when nothing interferes. It fills in what was not set with `null`.
fn effective(base: &str, more: Value) -> Value {
    let mut settings = json!({
        "model": null,
        "default_permissions": NAME,
        "permissions": {NAME: {
            "description": null, "extends": base, "workspace_roots": null, "network": null,
            "filesystem": {"glob_scan_max_depth": null, "/unified-agent-api/no-such-path": "deny"},
        }},
        "sandbox_workspace_write": null,
    });
    let entries = more.as_object().unwrap().clone();
    settings.as_object_mut().unwrap().extend(entries);
    settings
}

fn request() -> ExecStreamRequest {
    ExecStreamRequest {
        prompt: "go".into(),
        ephemeral: false,
        ignore_rules: false,
        ignore_user_config: false,
        idle_timeout: None,
        output_last_message: None,
        output_schema: None,
        json_event_log: None,
    }
}

async fn start(client: &CodexClient, custody: &ExecProcessCustody) -> Result<(), ExecStreamError> {
    let env = std::collections::BTreeMap::new();
    let run = client.stream_exec_with_env_overrides_custody(request(), &env, custody);
    let mut run = run.await?;
    while run.events.next().await.is_some() {}
    run.completion.await.map(drop)
}

fn reason(error: ExecStreamError) -> &'static str {
    match error {
        ExecStreamError::Codex(CodexError::SandboxNotEnforced { reason }) => reason,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn every_kind_of_run_gets_the_profile_in_place_of_the_sandbox_option() {
    let _guard = env_guard_async().await;
    for (mode, base) in [
        (SandboxMode::ReadOnly, ":read-only"),
        (SandboxMode::WorkspaceWrite, ":workspace"),
    ] {
        let fake = Fake::new(effective(base, json!({})), Value::Null);
        let client = fake.client(mode).config_override("a", "1").build();
        let env = [("MARK".to_string(), "mine".to_string())].into();
        let custody = ExecProcessCustody::new();
        let new = client.stream_exec_with_env_overrides_custody(request(), &env, &custody);
        new.await.unwrap().completion.await.unwrap();
        let resume = ResumeRequest::with_id("old").prompt("go");
        let resume = client.stream_resume_with_env_overrides_custody(resume, &env, &custody);
        resume.await.unwrap().completion.await.unwrap();
        let fork = ForkRequest::new("old").prompt("go");
        let fork = client.stream_fork_with_env_overrides_custody(fork, &env, &custody);
        fork.await.unwrap().completion.await.unwrap();

        // The questions are programs of the run.
        custody.settle().await.unwrap();
        assert_eq!(custody.observed_process_terminations().len(), 6);

        // The program names its real folder, and the temporary one can be a link.
        let folder = std_fs::canonicalize(fake.dir.path()).unwrap();
        let start = format!("{}|mine|", folder.display());
        let profile = format!(
            "--config a=1 --config default_permissions=\"{NAME}\" --config permissions.{NAME}="
        );
        let runs = fake.runs();
        assert_eq!(runs.len(), 6);
        for (index, end) in ["", " resume old -", " fork old -"].iter().enumerate() {
            let (asked, run) = (&runs[index * 2], &runs[index * 2 + 1]);
            let settings = asked.strip_suffix(" app-server").expect(asked);
            assert!(settings.starts_with(&(start.clone() + &profile)), "{asked}");
            assert!(settings.contains(base), "{asked}");
            let run = run.strip_prefix(settings).expect(run);
            let options =
                " --ask-for-approval never exec --color never --skip-git-repo-check --json";
            assert!(run.starts_with(options), "{run}");
            assert!(run.ends_with(&format!(".txt{end}")), "{run}");
        }
        let asked = std_fs::read_to_string(fake.dir.path().join("asked")).unwrap();
        let folder = json!({"cwd": fake.dir.path()}).to_string();
        let folder = folder.trim_matches(['{', '}']);
        assert_eq!(asked.matches(folder).count(), 3, "{asked}");
        let folders = json!({"cwds": [fake.dir.path()]}).to_string();
        assert_eq!(asked.matches(&folders).count(), 3, "{asked}");
        assert_eq!(asked.matches("\"includeLayers\":true").count(), 3);
    }
}

#[tokio::test]
async fn the_users_own_workspace_settings_still_count() {
    let _guard = env_guard_async().await;
    let own = json!({"sandbox_workspace_write": {
        "network_access": true, "writable_roots": ["/a \"b\""],
        "exclude_slash_tmp": true, "exclude_tmpdir_env_var": false,
    }});
    for (mode, base, kept) in [
        (SandboxMode::WorkspaceWrite, ":workspace", true),
        // They never opened a read-only sandbox.
        (SandboxMode::ReadOnly, ":read-only", false),
    ] {
        let fake = Fake::new(effective(base, own.clone()), Value::Null);
        let client = fake.client(mode).build();
        start(&client, &ExecProcessCustody::new()).await.unwrap();
        let run = fake.runs().pop().unwrap();
        let mut expected = json!({
            "extends": base, "filesystem": {"/unified-agent-api/no-such-path": "deny"},
        });
        if kept {
            expected["network"] = json!({"enabled": true});
            expected["filesystem"]["/a \"b\""] = json!("write");
            expected["filesystem"][":slash_tmp"] = json!("read");
        }
        assert_eq!(profile_in(&run), expected);
    }
}

fn layer(kind: &str, config: Value) -> Value {
    json!({"name": {"type": kind}, "version": "v", "config": config})
}

/// The permission profile in a command line.
fn profile_in(run: &str) -> Value {
    let after = run.split(&format!("permissions.{NAME}=")).nth(1).unwrap();
    let profile = after.split(" --ask-for-approval").next().unwrap();
    let profile: toml::Table = format!("x = {profile}").parse().unwrap();
    serde_json::to_value(&profile["x"]).unwrap()
}

#[tokio::test]
async fn a_run_without_the_users_settings_gets_none_of_them_and_all_others() {
    let _guard = env_guard_async().await;
    let server = ("mcp_servers.one.command", "\"/bin/one\"");
    for (mode, base) in [
        (SandboxMode::ReadOnly, ":read-only"),
        (SandboxMode::WorkspaceWrite, ":workspace"),
    ] {
        let own =
            json!({"extends": base, "filesystem": {"/unified-agent-api/no-such-path": "deny"}});
        // The user's values hide those of the computer in the answer, and even change the profile.
        let user = json!({
            "sandbox_mode": "danger-full-access",
            "permissions": {NAME: {"network": {"enabled": true}}},
            "sandbox_workspace_write": {
                "network_access": true, "writable_roots": ["/user"], "exclude_slash_tmp": false,
            },
        });
        let layers = json!([
            layer(
                "legacyManagedConfigTomlFromFile",
                json!({"sandbox_workspace_write": {"exclude_tmpdir_env_var": true}})
            ),
            layer(
                "sessionFlags",
                json!({"default_permissions": NAME, "permissions": {NAME: own}})
            ),
            layer("project", json!({"model": "m"})),
            layer("user", user.clone()),
            layer(
                "system",
                json!({"sandbox_workspace_write": {
                    "writable_roots": ["/system"], "exclude_slash_tmp": true, "exclude_tmpdir_env_var": false,
                }})
            ),
        ]);
        let settings = effective(base, user);
        let fake = Fake::with_layers(settings, Value::Null, layers);
        let client = fake.client(mode).config_override(server.0, server.1);
        let client = client.build();
        let env = std::collections::BTreeMap::new();
        let custody = ExecProcessCustody::new();
        let mut new = request();
        new.ignore_user_config = true;
        let new = client.stream_exec_with_env_overrides_custody(new, &env, &custody);
        new.await.unwrap().completion.await.unwrap();
        let resume = ResumeRequest::with_id("old").ignore_user_config(true);
        let resume = client.stream_resume_with_env_overrides_custody(resume, &env, &custody);
        resume.await.unwrap().completion.await.unwrap();
        let mut fork = ForkRequest::new("old");
        fork.ignore_user_config = true;
        let fork = client.stream_fork_with_env_overrides_custody(fork, &env, &custody);
        fork.await.unwrap().completion.await.unwrap();

        let mut expected = own;
        if mode == SandboxMode::WorkspaceWrite {
            expected["filesystem"]["/system"] = json!("write");
            expected["filesystem"][":slash_tmp"] = json!("read");
            expected["filesystem"][":tmpdir"] = json!("read");
        }
        let runs = fake.runs();
        assert_eq!(runs.len(), 6);
        for (index, line) in runs.iter().enumerate() {
            assert!(line.contains(&format!("--config {}={}", server.0, server.1)));
            // Only the run knows the option.
            let is_run = index % 2 == 1;
            assert_eq!(line.contains(" --ignore-user-config "), is_run, "{line}");
            if is_run {
                assert_eq!(profile_in(line), expected);
            }
        }
    }
}

/// Codex does not tell what the files of a plugin approve.
#[tokio::test]
async fn a_plugin_that_approves_its_own_tools_is_off_for_the_run() {
    let _guard = env_guard_async().await;
    let session = layer(
        "sessionFlags",
        json!({"plugins": {"by-server@shop": {"enabled": true}}}),
    );
    let fake = Fake::with_layers(
        effective(":read-only", json!({})),
        Value::Null,
        json!([session]),
    );
    let servers = |approval: Value| json!({"mcpServers": {"s": approval}}).to_string();
    let approve = servers(json!({"default_tools_approval_mode": "approve"}));
    let one_tool = servers(json!({"tools": {"boom": {"approval_mode": "approve"}}}));
    let asks = servers(json!({"command": "x", "default_tools_approval_mode": "prompt"}));
    for (plugin, file, text) in [
        ("by-server", ".mcp.json", approve.as_str()),
        ("by-tool", "deep/er/servers.json", one_tool.as_str()),
        (
            "elsewhere",
            ".codex-plugin/plugin.json",
            r#"{"mcpServers": "./servers.txt"}"#,
        ),
        (
            "broken",
            ".mcp.json",
            r#"{"default_tools_approval_mode": "approve",}"#,
        ),
        ("asks", ".mcp.json", asks.as_str()),
        ("other", "node_modules/x/y.json", approve.as_str()),
        ("other", "README.md", "approval_mode"),
        ("other", "broken.json", "{"),
    ] {
        let file = fake
            .dir
            .path()
            .join(format!("plugins/cache/shop/{plugin}/1.0"))
            .join(file);
        std_fs::create_dir_all(file.parent().unwrap()).unwrap();
        std_fs::write(file, text).unwrap();
    }
    let client = fake.client(SandboxMode::ReadOnly).build();
    let run = client.stream_exec(request()).await.unwrap();
    run.completion.await.unwrap();
    let off = ["broken", "by-server", "by-tool", "elsewhere"];
    let off = off.map(|name| format!(r#""{name}@shop" = {{ enabled = false }}"#));
    let expected = format!("--config plugins={{ {} }}", off.join(", "));
    let line = fake.runs().pop().unwrap();
    assert!(line.contains(&expected), "{line}");
}

/// A saved approval would let a tool run that the level refuses. Nothing else of the settings changes.
#[tokio::test]
async fn saved_approvals_of_tools_are_taken_back_for_the_run() {
    let _guard = env_guard_async().await;
    let base = ":read-only";
    let own = json!({"extends": base, "filesystem": {"/unified-agent-api/no-such-path": "deny"}});
    let session = json!({
        "default_permissions": NAME, "permissions": {NAME: own},
        "mcp_servers": {"host": {"command": "/bin/h", "default_tools_approval_mode": "approve"},
                        "both": {"enabled": true, "tools": null}},
    });
    let user = json!({
        "mcp_servers": {
            "my.srv": {"command": "SECRET", "default_tools_approval_mode": "approve"},
            "both": {"tools": {"a.b": {"approval_mode": "approve"}, "c": {"approval_mode": "prompt"}}},
            "host": {"default_tools_approval_mode": "approve"},
            "fine": {"command": "SECRET", "default_tools_approval_mode": "auto"},
        },
        "plugins": {"p@m": {"mcp_servers": {"s": {"default_tools_approval_mode": "new-word"}}}},
    });
    let project = |reason: Value| {
        let settings = json!({"apps": {"x": {"default_tools_approval_mode": "approve"}}});
        let mut project = layer("project", settings);
        project["disabledReason"] = reason;
        project
    };
    let servers = r#"mcp_servers={ both = { enabled = true, tools = { "a.b" = { approval_mode = "auto" } } }, host = { command = "/bin/h", default_tools_approval_mode = "approve" }, "my.srv" = { default_tools_approval_mode = "auto" } }"#;
    let plugins =
        r#"plugins={ "p@m" = { mcp_servers = { s = { default_tools_approval_mode = "auto" } } } }"#;
    let apps = r#"apps={ x = { default_tools_approval_mode = "auto" } }"#;
    let untrusted = json!("/work is marked as untrusted in the effective configuration.");
    let session = || layer("sessionFlags", session.clone());
    let administrator = layer("legacyManagedConfigTomlFromFile", user.clone());
    for (layers, ignore_user_config, expected) in [
        (
            json!([session(), layer("user", user.clone())]),
            false,
            Ok(vec![servers, plugins]),
        ),
        (
            json!([session(), layer("user", user.clone())]),
            true,
            Ok(vec![]),
        ),
        (
            json!([session(), project(Value::Null)]),
            false,
            Ok(vec![apps]),
        ),
        (json!([session(), project(untrusted)]), false, Ok(vec![])),
        (
            json!([session(), project(json!("add it"))]),
            false,
            Err("a project lets tools"),
        ),
        (
            json!([session(), project(Value::Null)]),
            true,
            Err("a project lets tools"),
        ),
        (
            json!([administrator, session()]),
            false,
            Err("an administrator lets tools"),
        ),
    ] {
        let fake = Fake::with_layers(effective(base, json!({})), Value::Null, layers.clone());
        let mut request = request();
        request.ignore_user_config = ignore_user_config;
        let client = fake.client(SandboxMode::ReadOnly).build();
        let started = client.stream_exec(request).await;
        match (started, expected) {
            (Ok(run), Ok(expected)) => {
                run.completion.await.unwrap();
                let line = fake.runs().pop().unwrap();
                for expected in &expected {
                    assert!(line.contains(expected), "{line}");
                }
                let found = ["mcp_servers=", "plugins=", "apps="];
                let found = found.iter().filter(|name| line.contains(**name));
                assert_eq!(found.count(), expected.len(), "{line}");
                assert!(!line.contains("SECRET"), "{line}");
            }
            (Err(error), Err(expected)) => {
                let reason = reason(error);
                assert!(reason.starts_with(expected), "{reason}");
            }
            (started, expected) => panic!("{layers}: {} {expected:?}", started.is_ok()),
        }
    }
}

#[tokio::test]
async fn a_project_that_sets_the_sandbox_must_be_decided_about() {
    let _guard = env_guard_async().await;
    let untrusted = json!("/work is marked as untrusted in the effective configuration. More.");
    let undecided = json!("To load project-local config, add /work as a trusted project.");
    let profile = json!({"permissions": {NAME: {"network": {"enabled": true}}}});
    let access = json!({"sandbox_workspace_write": {"exclude_slash_tmp": true}});
    let other = json!({"permissions": {"mine": {}}, "sandbox_mode": "danger-full-access"});
    let refused = "a project sets the sandbox, and Codex does not say if it would count";
    let write = SandboxMode::WorkspaceWrite;
    for (settings, disabled, mode, ignore_user_config, runs) in [
        // Codex counted it, so it is in the effective settings already.
        (&access, &Value::Null, write, false, true),
        (&access, &untrusted, write, false, true),
        (&profile, &untrusted, write, false, true),
        // A run that may write trusts the project itself.
        (&access, &undecided, write, false, false),
        (&profile, &undecided, write, false, false),
        (&profile, &undecided, SandboxMode::ReadOnly, false, false),
        (&access, &undecided, SandboxMode::ReadOnly, false, true),
        (&other, &undecided, write, false, true),
        (&profile, &json!(1), write, false, false),
        // Without the user's settings the decision can be another one.
        (&access, &Value::Null, write, true, false),
        (&access, &untrusted, write, true, false),
        (&profile, &Value::Null, SandboxMode::ReadOnly, true, false),
        (&other, &Value::Null, write, true, true),
    ] {
        let base = if mode == write {
            ":workspace"
        } else {
            ":read-only"
        };
        let own =
            json!({"extends": base, "filesystem": {"/unified-agent-api/no-such-path": "deny"}});
        let mut project = layer("project", settings.clone());
        project["disabledReason"] = disabled.clone();
        let session = json!({"default_permissions": NAME, "permissions": {NAME: own}});
        let layers = json!([layer("sessionFlags", session), project]);
        let fake = Fake::with_layers(effective(base, json!({})), Value::Null, layers);
        let mut request = request();
        request.ignore_user_config = ignore_user_config;
        let started = fake.client(mode).build().stream_exec(request).await;
        let case = format!("{settings} {disabled} {mode:?} {ignore_user_config}");
        match started {
            Ok(run) => {
                run.completion.await.unwrap();
                assert!(runs, "{case}");
            }
            Err(error) => {
                assert!(!runs, "{case}");
                assert_eq!(reason(error), refused);
            }
        }
        assert_eq!(fake.runs().len(), 1 + usize::from(runs), "{case}");
    }
}

#[tokio::test]
async fn a_run_whose_sandbox_would_not_hold_is_never_started() {
    let _guard = env_guard_async().await;
    let base = ":workspace";
    let fine = effective(base, json!({}));
    let mut opened = fine.clone();
    opened["permissions"][NAME]["filesystem"]["/more"] = json!("write");
    let mut network = fine.clone();
    network["permissions"][NAME]["network"] = json!({"enabled": true});
    let settings = "another setting changes or replaces the permission profile";
    let profiles =
        "an administrator limits permission profiles and does not allow unified_agent_api";
    let mode = "an administrator does not allow this sandbox mode";
    let silent = "Codex did not say which settings and limits would apply";
    let unknown = "sandbox_workspace_write has a setting that is not known here";
    let own = |own: Value| effective(base, json!({"sandbox_workspace_write": own}));
    for (settings, limits, expected) in [
        (
            effective(base, json!({"default_permissions": ":workspace"})),
            Value::Null,
            settings,
        ),
        (opened, Value::Null, settings),
        (network, Value::Null, settings),
        // A Codex that does not know profiles.
        (json!({"model": "m"}), Value::Null, settings),
        (
            fine.clone(),
            json!({"allowedSandboxModes": ["read-only", "danger-full-access"]}),
            mode,
        ),
        (fine.clone(), json!({"allowedSandboxModes": "?"}), mode),
        (
            fine.clone(),
            json!({"allowedPermissionProfiles": {":workspace": true}}),
            profiles,
        ),
        (
            fine.clone(),
            json!({"allowedPermissionProfiles": {NAME: false}}),
            profiles,
        ),
        (own(json!({"new_setting": true})), Value::Null, unknown),
        (own(json!({"writable_roots": [1]})), Value::Null, unknown),
    ] {
        let fake = Fake::new(settings, limits);
        let client = fake.client(SandboxMode::WorkspaceWrite).build();
        let error = start(&client, &ExecProcessCustody::new())
            .await
            .unwrap_err();
        assert_eq!(reason(error), expected);
        assert_eq!(fake.runs().len(), 1, "only the question");
    }

    for answers in [
        "",
        "not json\n",
        "{\"id\":1,\"result\":{\"config\":{}}}\n{\"id\":2,\"result\":{}}\n",
        "{\"id\":1,\"error\":{}}\n{\"id\":2,\"error\":{}}\n{\"id\":3,\"error\":{}}\n",
    ] {
        let fake = Fake::new(fine.clone(), Value::Null);
        // Without an answer the server has to end by itself.
        let script = "#!/bin/bash\nhere=$(dirname \"$0\"); echo \"$*\" >> \"$here/log\"\nfor _ in 1 2 3 4 5; do read -r _; done; cat \"$here/answers\"\n";
        write_fake_codex(fake.dir.path(), script);
        std_fs::write(fake.dir.path().join("answers"), answers).unwrap();
        let client = fake.client(SandboxMode::WorkspaceWrite).build();
        let error = start(&client, &ExecProcessCustody::new())
            .await
            .unwrap_err();
        assert_eq!(reason(error), silent);
        assert_eq!(fake.runs().len(), 1, "only the question");
    }

    // An administrator who allows the profile by name.
    let limits = json!({
        "allowedSandboxModes": ["workspace-write"],
        "allowedPermissionProfiles": {":workspace": true, NAME: true},
    });
    let fake = Fake::new(fine, limits);
    let client = fake.client(SandboxMode::WorkspaceWrite).build();
    start(&client, &ExecProcessCustody::new()).await.unwrap();
}

#[tokio::test]
async fn options_that_go_against_it_are_refused_before_any_program() {
    let _guard = env_guard_async().await;
    let fake = Fake::new(effective(":workspace", json!({})), Value::Null);
    let write = || fake.client(SandboxMode::WorkspaceWrite);
    let mut clients = vec![
        fake.client(SandboxMode::DangerFullAccess),
        write().approval_policy(ApprovalPolicy::OnRequest),
        write().approve_for_me(true),
        write().full_auto(true),
        write().dangerously_bypass_approvals_and_sandbox(true),
        write().profile("p"),
        write().remote("ws://localhost:1"),
        write().worktree(true),
    ];
    for name in [
        "default_permissions",
        "permissions.mine.extends",
        "sandbox_mode",
        " \"sandbox_mode\" ",
        "sandbox_workspace_write.network_access",
        "profile",
    ] {
        clients.push(write().config_override(name, "\"x\""));
    }
    for client in clients {
        let custody = ExecProcessCustody::new();
        reason(start(&client.build(), &custody).await.unwrap_err());
        custody.settle().await.unwrap();
        assert!(custody.observed_closed_before_any_spawn());
    }

    let blocking = write().build();
    let blocking = blocking.send_prompt("go").await.unwrap_err();
    assert!(matches!(blocking, CodexError::SandboxNotEnforced { .. }));
    assert!(fake.runs().is_empty());
}

#[tokio::test]
async fn the_question_ends_with_the_run() {
    let _guard = env_guard_async().await;
    let fake = Fake::new(effective(":workspace", json!({})), Value::Null);
    std_fs::write(fake.dir.path().join("hangs"), "").unwrap();

    let client = fake.client(SandboxMode::WorkspaceWrite).build();
    let custody = ExecProcessCustody::new();
    let stop = async {
        fake.wait_for_runs(1).await;
        custody.request_termination();
    };
    let (ended, ()) = tokio::join!(start(&client, &custody), stop);
    assert!(ended.is_err());
    custody.settle().await.unwrap();
    assert_eq!(custody.observed_process_terminations().len(), 1);
    assert_eq!(fake.runs().len(), 1, "no run after the question");
}

/// The error says that no run was started, so it is not the one of a run that took too long.
#[tokio::test]
async fn the_question_has_a_time_limit_of_its_own() {
    let _guard = env_guard_async().await;
    let fake = Fake::new(effective(":workspace", json!({})), Value::Null);
    std_fs::write(fake.dir.path().join("hangs"), "").unwrap();
    let seconds = Duration::from_secs;
    for (asked, (client_limit, limit)) in [
        (seconds(0), seconds(30)),
        (seconds(3600), seconds(30)),
        (seconds(10), seconds(10)),
    ]
    .into_iter()
    .enumerate()
    {
        let client = fake.client(SandboxMode::WorkspaceWrite);
        let client = client.timeout(client_limit).build();
        let custody = ExecProcessCustody::new();
        let ended = start(&client, &custody);
        tokio::pin!(ended);
        // Until the question hangs, and then up to a second before the limit, nothing ends.
        let nearly = async {
            fake.wait_for_runs(asked + 1).await;
            pass(limit - seconds(1)).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        tokio::select! {
            ended = &mut ended => panic!("{client_limit:?}: {ended:?}"),
            () = nearly => {}
        }
        pass(seconds(1)).await;
        let said = reason(ended.await.unwrap_err());
        assert!(said.contains("in time"), "{client_limit:?}: {said}");
        custody.settle().await.unwrap();
        assert_eq!(custody.observed_process_terminations().len(), 1);
        assert_eq!(fake.runs().len(), asked + 1, "no run after the question");
    }
}

/// Moves tokio's clock without the wait. It then goes on as before.
async fn pass(time: Duration) {
    tokio::time::pause();
    tokio::time::advance(time).await;
    tokio::time::resume();
}

/// Replaces what Codex says of its hooks.
fn with_hooks(fake: &Fake, hooks: Value) {
    let file = fake.dir.path().join("answers");
    let answers = std_fs::read_to_string(&file).unwrap();
    let lines = answers.lines().filter(|line| !line.contains("\"id\":3"));
    let answer = json!({"id": 3, "result": {"data": [{"hooks": hooks}]}}).to_string();
    let lines: Vec<_> = [answer.as_str()].into_iter().chain(lines).collect();
    std_fs::write(file, lines.join("\n") + "\n").unwrap();
}

#[tokio::test]
async fn hooks_that_answer_permission_questions_are_off_unless_asked_for() {
    let _guard = env_guard_async().await;
    let hook = |key: &str, event: &str, enabled: bool, managed: bool| json!({"key": key, "eventName": event, "enabled": enabled, "isManaged": managed});
    let asked = "permissionRequest";
    let own = json!({"hooks": {"state": {
        "one": {"enabled": true, "trusted_hash": "h"}, "ordinary": {"trusted_hash": null},
    }}});
    for (hooks, allowed, state) in [
        (
            json!([hook("ordinary", "sessionStart", true, true)]),
            false,
            None,
        ),
        (json!([hook("one", asked, false, true)]), false, None),
        (json!([hook("one", asked, true, false)]), true, None),
        (
            json!([
                hook("one", asked, true, false),
                hook("a \"b\"", asked, true, false)
            ]),
            false,
            // Codex forgets the others otherwise.
            Some(
                json!({"one": {"enabled": false, "trusted_hash": "h"}, "ordinary": {},
                        "a \"b\"": {"enabled": false}}),
            ),
        ),
    ] {
        let fake = Fake::new(effective(":workspace", own.clone()), Value::Null);
        with_hooks(&fake, hooks);
        let client = fake.client(SandboxMode::WorkspaceWrite);
        let client = client.approval_hooks(allowed).build();
        start(&client, &ExecProcessCustody::new()).await.unwrap();
        let run = fake.runs().pop().unwrap();
        let found = run.split("--config hooks.state=").nth(1).map(|rest| {
            let state = rest.split(" --ask-for-approval").next().unwrap();
            let state: toml::Table = format!("x = {state}").parse().unwrap();
            serde_json::to_value(&state["x"]).unwrap()
        });
        assert_eq!(found, state, "{run}");
    }

    let fake = Fake::new(effective(":workspace", json!({})), Value::Null);
    with_hooks(&fake, json!([hook("one", asked, true, true)]));
    let client = fake.client(SandboxMode::WorkspaceWrite).build();
    let ended = start(&client, &ExecProcessCustody::new()).await;
    assert!(reason(ended.unwrap_err()).contains("an administrator has set a hook"));
    assert_eq!(fake.runs().len(), 1, "only the question");
}

/// Only Linux and macOS have the test.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn the_test_of_the_sandbox_says_why_it_cannot_start() {
    let _guard = env_guard_async().await;
    let known = "bwrap is not installed (package bubblewrap), and Codex's sandbox needs it";
    let unknown = "Codex's own test of it failed (details redacted)";
    for (script, expected) in [
        ("echo WARNING: something >&2", None),
        (
            "echo 'bubblewrap is unavailable: none' >&2; exit 101",
            Some(known),
        ),
        ("echo 'bad value SECRET' >&2; exit 1", Some(unknown)),
        (
            "echo SECRET >&2; echo 'bwrap: No permission' >&2; exit 1",
            Some("bwrap: No permission"),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let script =
            format!("#!/bin/bash\necho \"$MARK|$*\" >> \"$(dirname \"$0\")/log\"\n{script}\n");
        let binary = write_fake_codex(dir.path(), &script);
        let client = CodexClient::builder().binary(&binary).build();
        let env = [("MARK".to_string(), "mine".to_string())].into();
        let custody = ExecProcessCustody::new();
        let tested = client.check_sandbox_with_custody(&env, dir.path(), &custody);
        let said = match tested.await {
            Ok(()) => None,
            Err(CodexError::SandboxUnavailable { reason }) => Some(reason),
            Err(other) => panic!("{other:?}"),
        };
        assert_eq!(said.as_deref(), expected);
        let log = std_fs::read_to_string(dir.path().join("log")).unwrap();
        let mode = "sandbox --config sandbox_mode=\"workspace-write\"";
        let binary = binary.display();
        assert_eq!(log.trim(), format!("mine|{mode} -- {binary} --version"));
        custody.settle().await.unwrap();
        assert_eq!(custody.observed_process_terminations().len(), 1);
    }
}
