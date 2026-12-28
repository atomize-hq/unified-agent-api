//! At a chosen level nothing saved lets the tools of MCP servers run.
use super::*;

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
