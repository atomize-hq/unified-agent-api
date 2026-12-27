use std::time::Duration;

use super::support::*;

/// What the CLI's process got as `CLAUDE_CONFIG_DIR` and `HOME`.
async fn folders_of_a_run(home: &std::path::Path, env: &[(&str, &str)]) -> [String; 2] {
    let snapshot = unique_temp_log_path("claude_home_env_snapshot");
    let backend = crate::fake_sandbox::claude(ClaudeCodeBackendConfig {
        binary: Some(fake_claude_binary()),
        claude_home: Some(home.into()),
        env: [
            ("FAKE_CLAUDE_SCENARIO", "claude_home_env_snapshot".into()),
            ("FAKE_CLAUDE_ENV_SNAPSHOT_PATH", snapshot.to_string_lossy()),
        ]
        .map(|(key, value): (_, std::borrow::Cow<str>)| (key.to_string(), value.into_owned()))
        .into(),
        ..Default::default()
    });
    let request = AgentWrapperRunRequest {
        prompt: "hello".to_string(),
        env: env
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect(),
        ..Default::default()
    };
    let mut handle = backend.run(request).await.expect("run");
    drain_to_none(handle.events.as_mut(), Duration::from_secs(5)).await;
    let done = tokio::time::timeout(Duration::from_secs(5), handle.completion).await;
    assert!(done.expect("ends").expect("succeeds").status.success());
    let seen = read_env_snapshot(&snapshot);
    ["CLAUDE_CONFIG_DIR", "HOME"].map(|key| seen.get(key).cloned().unwrap_or_default())
}

#[tokio::test]
async fn a_settings_folder_is_created_and_leaves_the_home_folder_alone() {
    let home = unique_missing_dir_path("claude_home");
    let of_config = home.to_string_lossy().into_owned();
    let own_home = std::env::var("HOME").unwrap_or_default();
    assert_eq!(
        folders_of_a_run(&home, &[]).await,
        [of_config.clone(), own_home]
    );
    assert!(home.is_dir());

    // A caller with a HOME of its own still gets the chosen folder.
    assert_eq!(
        folders_of_a_run(&home, &[("HOME", "/other")]).await,
        [of_config, "/other".into()]
    );
    let elsewhere = [("CLAUDE_CONFIG_DIR", "/elsewhere"), ("HOME", "/other")];
    assert_eq!(
        folders_of_a_run(&home, &elsewhere).await,
        ["/elsewhere", "/other"]
    );
}
