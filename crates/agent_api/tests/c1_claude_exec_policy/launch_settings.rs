use std::{collections::BTreeMap, time::Duration};

use super::{sessions::home_with_session, support::*};

fn request(options: serde_json::Value) -> AgentWrapperRunRequest {
    let options = options.as_object().expect("an object").clone();
    AgentWrapperRunRequest {
        prompt: "hello".into(),
        extensions: options.into_iter().collect(),
        ..Default::default()
    }
}

/// The environment and the arguments that the CLI's process got.
async fn launched(options: serde_json::Value) -> (BTreeMap<String, String>, Vec<String>) {
    let home = home_with_session();
    let snapshot = unique_temp_log_path("claude_launch_settings");
    let env = [
        ("FAKE_CLAUDE_SCENARIO", "claude_home_env_snapshot".into()),
        ("FAKE_CLAUDE_ENV_SNAPSHOT_PATH", snapshot.to_string_lossy()),
    ];
    let backend = crate::fake_sandbox::claude(ClaudeCodeBackendConfig {
        binary: Some(fake_claude_binary()),
        claude_home: Some(home.path().into()),
        env: env
            .map(|(key, value): (_, std::borrow::Cow<str>)| (key.into(), value.into_owned()))
            .into(),
        ..Default::default()
    });
    let mut handle = backend.run(request(options)).await.expect("run");
    drain_to_none(handle.events.as_mut(), Duration::from_secs(5)).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), handle.completion).await;
    let seen = read_env_snapshot(&snapshot);
    std::fs::remove_file(&snapshot).expect("remove the snapshot");
    let args = serde_json::from_str(&seen["ARGS"]).expect("a list");
    (seen, args)
}

pub fn after<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
    let values = args.windows(2).filter(|pair| pair[0] == flag);
    values.map(|pair| pair[1].as_str()).collect()
}

#[tokio::test]
async fn a_run_leaves_the_project_out_and_brings_nothing_of_its_own() {
    let (env, args) = launched(json!({})).await;
    assert_eq!(after(&args, "--setting-sources"), ["user"]);
    let settings = after(&args, "--settings");
    let settings: serde_json::Value = serde_json::from_str(settings[0]).expect("JSON");
    let names: Vec<_> = settings.as_object().expect("an object").keys().collect();
    assert_eq!(names, ["sandbox"]);
    assert_eq!(env["CLAUDE_CODE_EFFORT_LEVEL"], "");
}

#[tokio::test]
async fn the_options_reach_new_resumed_and_forked_sessions() {
    for session in [
        "",
        "agent_api.session.resume.v1",
        "agent_api.session.fork.v1",
    ] {
        let mut options = json!({
            "agent_api.exec.project_settings.v1": true,
            "agent_api.config.effort.v1": "low",
            "backend.claude_code.config.v1": {"language": "German"},
        });
        if !session.is_empty() {
            options[session] = json!({"selector": "last"});
        }
        let (env, args) = launched(options).await;
        assert_eq!(
            after(&args, "--setting-sources"),
            ["user,project,local"],
            "{session}"
        );
        assert_eq!(env["CLAUDE_CODE_EFFORT_LEVEL"], "low", "{session}");
        let settings = after(&args, "--settings");
        let [settings] = settings[..] else {
            panic!("{session}: {args:?}")
        };
        let mut settings: serde_json::Value = serde_json::from_str(settings).expect("JSON");
        settings["sandbox"].take();
        let effort = json!({"CLAUDE_CODE_EFFORT_LEVEL": "low"});
        assert_eq!(
            settings,
            json!({"language": "German", "env": effort, "sandbox": null})
        );
    }
}

#[tokio::test]
async fn what_must_not_pass_is_refused_before_anything_starts() {
    let log = unique_temp_log_path("claude_launch_refused");
    let backend = crate::fake_sandbox::claude(ClaudeCodeBackendConfig {
        binary: Some(fake_claude_binary()),
        env: BTreeMap::from([(
            "FAKE_CLAUDE_INVOCATION_LOG".into(),
            log.to_string_lossy().into_owned(),
        )]),
        ..Default::default()
    });
    for options in [
        json!({"agent_api.config.effort.v1": "banana"}),
        json!({"agent_api.exec.project_settings.v1": "yes"}),
        json!({"backend.claude_code.config.v1": {"model": "x"}}),
        json!({"backend.claude_code.config.v1": {"hooks": {"PreToolUse": []}}}),
        json!({"backend.codex.config.v1": {}}),
    ] {
        let error = match backend.run(request(options.clone())).await {
            Ok(_) => panic!("{options} was taken"),
            Err(error) => error,
        };
        assert!(
            matches!(
                error,
                AgentWrapperError::InvalidRequest { .. }
                    | AgentWrapperError::UnsupportedCapability { .. }
            ),
            "{options}: {error:?}"
        );
    }
    assert!(!log.exists());
}
