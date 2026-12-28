use super::*;

fn server(name: &str, status: &str, tools: Value) -> Value {
    json!({"name": name, "status": status, "tools": tools})
}

fn tool(name: &str, annotations: Value) -> Value {
    json!({"name": name, "annotations": annotations})
}

#[test]
fn a_tool_is_named_only_when_its_server_says_that_it_reads() {
    let reads = json!({"readOnly": true});
    let servers = [
        server(
            "one",
            "connected",
            json!([
                tool("look", reads.clone()),
                tool("change", json!({})),
                {"name": "bare"},
                tool("both", json!({"readOnly": true, "destructive": true})),
                tool("open", json!({"readOnly": true, "openWorld": true})),
                tool("word", json!({"readOnly": "true"})),
            ]),
        ),
        // The same name on another server is another tool.
        server(
            "two",
            "connected",
            json!([tool("look", json!({})), tool("change", reads.clone())]),
        ),
        server(
            "my.srv x",
            "connected",
            json!([
                tool("look.all", reads.clone()),
                tool("Größe", reads.clone()),
                tool("🦀", reads.clone())
            ]),
        ),
        server("late", "pending", json!([tool("look", reads.clone())])),
        server("broken", "failed", json!([tool("look", reads)])),
    ];
    assert_eq!(
        names_that_only_read(&servers),
        [
            "mcp__my_srv_x__Gr__e",
            "mcp__my_srv_x____",
            "mcp__my_srv_x__look_all",
            "mcp__one__look",
            "mcp__one__open",
            "mcp__two__change",
        ]
    );
}

/// A rule would count for both, so both have to be harmless.
#[test]
fn two_tools_with_one_name_have_to_agree() {
    let (reads, writes) = (json!({"readOnly": true}), json!({}));
    let clash = |second: Value| {
        [
            server("a", "connected", json!([tool("b__c", reads.clone())])),
            second,
        ]
    };
    let same = server("a__b", "connected", json!([tool("c", reads.clone())]));
    assert_eq!(names_that_only_read(&clash(same)), ["mcp__a__b__c"]);
    let other = server("a__b", "connected", json!([tool("c", writes)]));
    assert!(names_that_only_read(&clash(other)).is_empty());
    // Nobody knows what this one will bring.
    let late = server("a__b", "pending", json!([]));
    assert!(names_that_only_read(&clash(late)).is_empty());
}

#[test]
fn names_of_connectors_are_written_shorter() {
    assert_eq!(in_a_rule("claude.ai My  Notes!"), "claude_ai_My_Notes");
    assert_eq!(in_a_rule("claude ai  x"), "claude_ai__x");
}

#[test]
fn the_question_is_only_for_a_run_that_could_have_a_server() {
    let place = tempfile::tempdir().unwrap();
    let (config, work) = (place.path().join("config"), place.path().join("up/work"));
    for folder in [&config.join("plugins"), &work] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let client = ClaudeClient::builder()
        .env("HOME", place.path().display().to_string())
        .env("CLAUDE_CONFIG_DIR", config.display().to_string())
        .working_dir(&work)
        .build();
    let user = ClaudePrintRequest::new("x").setting_sources("user");
    let project = user.clone().setting_sources("user,project,local");
    let may = |request: &ClaudePrintRequest| client.may_have_mcp_servers(request);
    if administrators_folder().exists() {
        return;
    }
    assert!(!may(&user) && !may(&project));
    assert!(may(&user.clone().mcp_config("{}")));

    let one = json!({"x": {"command": "x"}});
    let state = config.join(".claude.json");
    let plugins = config.join("plugins/installed_plugins.json");
    let above = place.path().join("up/.mcp.json");
    for (file, content, for_user) in [
        (
            &state,
            json!({"mcpServers": {}, "projects": {"/x": {"mcpServers": {}}}}),
            None,
        ),
        (&state, json!({"mcpServers": one}), Some(true)),
        (
            &state,
            json!({"claudeAiMcpEverConnected": ["x"]}),
            Some(true),
        ),
        (
            &state,
            json!({"projects": {"/x": {"mcpServers": one}}}),
            Some(false),
        ),
        (&plugins, json!({"plugins": {}}), None),
        (&plugins, json!({"plugins": {"p@m": []}}), Some(true)),
        (&above, json!({"mcpServers": one}), Some(false)),
    ] {
        std::fs::write(file, content.to_string()).unwrap();
        assert_eq!(may(&user), for_user == Some(true), "{content}");
        assert_eq!(may(&project), for_user.is_some(), "{content}");
        std::fs::remove_file(file).unwrap();
    }
    std::fs::write(&state, "not JSON").unwrap();
    assert!(may(&user));
}

#[cfg(target_os = "linux")]
mod program {
    use std::{fs, os::unix::fs::PermissionsExt, time::Instant};

    use super::*;

    /// A program that starts two servers which never end by themselves, one of them in a session of its
    /// own, and then does `then`.
    fn fake(place: &Path, then: &str) -> ClaudeClient {
        let file = place.join("claude");
        let servers =
            "sleep 300 & echo $! >> pids; setsid sleep 300 & echo $! >> pids; echo $$ >> pids";
        fs::write(&file, format!("#!/bin/sh\n{servers}\n{then}\n")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        ClaudeClient::builder()
            .binary(&file)
            .env(
                "CLAUDE_CONFIG_DIR",
                place.join("config").display().to_string(),
            )
            .working_dir(place)
            .timeout(Some(Duration::from_secs(2)))
            .build()
    }

    fn request() -> ClaudePrintRequest {
        ClaudePrintRequest::new("x").mcp_config("{}")
    }

    fn alive(place: &Path) -> Vec<String> {
        let pids = fs::read_to_string(place.join("pids")).unwrap_or_default();
        let runs = |pid: &&str| {
            let state = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            state
                .rsplit(") ")
                .next()
                .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('Z'))
        };
        pids.lines().filter(runs).map(str::to_string).collect()
    }

    async fn started(place: &Path) {
        while alive(place).len() < 3 {
            time::sleep(Duration::from_millis(10)).await;
        }
    }

    const ANSWER: &str = r#"echo '{"type":"control_response","response":{"response":{"mcpServers":[
        {"name":"one","status":"connected","tools":[{"name":"look","annotations":{"readOnly":true}}]},
        {"name":"two","status":"STATUS"}]}}}' | tr -d '\n'; echo"#;

    #[tokio::test]
    async fn it_asks_until_every_server_has_answered_and_leaves_none_behind() {
        let place = tempfile::tempdir().unwrap();
        let (pending, failed) = (
            ANSWER.replace("STATUS", "pending"),
            ANSWER.replace("STATUS", "failed"),
        );
        let then = format!("read a; {pending}; read b; {failed}; read c || exit 0");
        let client = fake(place.path(), &then);
        let custody = ClaudeProcessCustody::new();
        let request = request();
        let names = client.read_only_mcp_tools_with_custody(&request, &custody);
        assert_eq!(names.await.unwrap(), ["mcp__one__look"]);
        assert_eq!(
            fs::read_to_string(place.path().join("pids"))
                .unwrap()
                .lines()
                .count(),
            3
        );
        assert!(alive(place.path()).is_empty());
        // The run can still start.
        custody.ensure_open().unwrap();
    }

    #[tokio::test]
    async fn a_program_that_says_nothing_useful_allows_nothing_and_stops_nothing() {
        for then in [
            "exit 1",
            "read a; echo no JSON",
            "read a; echo '{\"type\":\"control_response\"}'",
        ] {
            let place = tempfile::tempdir().unwrap();
            let client = fake(place.path(), then);
            let custody = ClaudeProcessCustody::new();
            let request = request();
            let names = client.read_only_mcp_tools_with_custody(&request, &custody);
            assert!(names.await.unwrap().is_empty(), "{then}");
            assert!(alive(place.path()).is_empty(), "{then}");
            custody.ensure_open().unwrap();
        }
    }

    #[tokio::test]
    async fn nothing_is_left_after_the_limit_of_the_run_a_cancel_or_a_dropped_question() {
        for case in ["limit", "cancel", "drop"] {
            let place = tempfile::tempdir().unwrap();
            let client = fake(place.path(), "exec sleep 300");
            let custody = ClaudeProcessCustody::new();
            let started_at = Instant::now();
            let request = request();
            let mut asked = Box::pin(client.read_only_mcp_tools_with_custody(&request, &custody));
            tokio::select! {
                _ = &mut asked => assert_eq!(case, "limit"),
                () = started(place.path()), if case != "limit" => {}
            }
            match case {
                "limit" => {
                    let took = started_at.elapsed();
                    assert!(took >= Duration::from_secs(2) && took < Duration::from_secs(8));
                }
                "cancel" => {
                    custody.request_termination();
                    assert!(asked.await.is_err());
                }
                _ => drop(asked),
            }
            custody.settle().await.unwrap();
            assert!(alive(place.path()).is_empty(), "{case}");
        }
    }
}
