use super::*;

#[cfg(unix)]
async fn settled_cli_cleans_home_without_consuming_events(cancel: bool, sandbox: bool) {
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    fs::create_dir_all(home.join(".claude")).unwrap();
    let own_settings = home.join(".claude/settings.json");
    fs::write(&own_settings, r#"{"model":"users-own-model"}"#).unwrap();
    let binary = root.path().join("replay");
    // These are the empty paths reported by row 11 for fork-stop-dropping-the-run in 2.1.352.
    // Output comes only from that version's committed fork recording.
    let folders = [
        ".cache/claude/staging",
        ".claude/cache/model-catalog",
        ".claude/child-logs",
        ".claude/daemon",
        ".claude/debug",
        ".claude/file-history",
        ".claude/ssh",
        ".claude/telemetry",
    ];
    fs::write(
        &binary,
        "#!/bin/sh\n\
         PATH=/usr/bin:/bin\n\
         input=$(cat)\n\
         case $input in *get_settings*)\n\
         echo \"$SETTINGS\"; exit;;\n\
         esac\n\
         for folder in $MOUNT_POINTS; do mkdir -p \"$HOME/$folder\"; done\n\
         if [ \"$WAIT_FOR_CANCEL\" = true ]; then exec tail -f /dev/null; fi\n\
         cat \"$RECORDING\"\n",
    )
    .unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
    let adapter = new_test_adapter(ClaudeCodeBackendConfig {
        binary: Some(binary),
        allow_external_sandbox_exec: true,
        ..Default::default()
    });
    let request = AgentWrapperRunRequest {
        prompt: "go".into(),
        working_dir: Some(root.path().into()),
        extensions: match sandbox {
            true => [].into(),
            false => [(
                "agent_api.exec.safety_level.v1".into(),
                "full_access".into(),
            )]
            .into(),
        },
        ..Default::default()
    };
    let recording = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../xtask/tests/recordings/claude_code/2.1.352/fork.jsonl");
    let effective = serde_json::json!({"sandbox": {"enabled": true, "failIfUnavailable": true,
        "allowUnsandboxedCommands": false, "filesystem": {"disabled": false}, "allowAppleEvents": false}});
    let answer = serde_json::json!({"type": "control_response",
        "response": {"response": {"effective": effective, "sources": []}}});
    let normalized = NormalizedRequest {
        agent_kind: adapter.kind(),
        prompt: request.prompt.clone(),
        model_id: None,
        working_dir: request.working_dir.clone(),
        effective_timeout: Some(Duration::from_secs(10)),
        env: [
            ("HOME".into(), home.display().to_string()),
            (
                "PATH".into(),
                crate::backends::test_support::fake_sandbox::path(),
            ),
            ("SETTINGS".into(), answer.to_string()),
            ("MOUNT_POINTS".into(), folders.join(" ")),
            ("WAIT_FOR_CANCEL".into(), cancel.to_string()),
            ("RECORDING".into(), recording.display().to_string()),
        ]
        .into(),
        policy: adapter.validate_and_extract_policy(&request).unwrap(),
    };
    let spawned = adapter.spawn(normalized).await.unwrap();
    if cancel {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !home.join(".claude/telemetry").is_dir() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the CLI created its mount points");
        adapter.custody.request_termination();
    }
    tokio::time::timeout(Duration::from_secs(5), adapter.custody.settle())
        .await
        .expect("the CLI and its pipes settle")
        .unwrap();
    if !sandbox {
        // The sandbox makes none here, so these are the work of the agent.
        drop(spawned);
        drop(adapter);
        tokio::time::sleep(Duration::from_millis(200)).await;
        for name in folders {
            assert!(home.join(name).is_dir(), "took {name} away");
        }
        return;
    }
    // Neither the typed events nor backend completion has been polled. Cleanup must not wait for them.
    tokio::time::timeout(Duration::from_secs(2), async {
        while folders.iter().any(|name| home.join(name).exists()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("settled CLI left its empty home folders until event consumption");
    assert!(!home.join(".cache").exists());
    assert!(!home.join(".claude/cache").exists());
    assert_eq!(
        fs::read_to_string(own_settings).unwrap(),
        r#"{"model":"users-own-model"}"#
    );
    drop(spawned);
}

#[cfg(unix)]
#[tokio::test]
async fn finished_cli_cleans_home_before_buffered_events_are_consumed() {
    settled_cli_cleans_home_without_consuming_events(false, true).await;
}

#[cfg(unix)]
#[tokio::test]
async fn cancelled_cli_cleans_home_before_buffered_events_are_consumed() {
    settled_cli_cleans_home_without_consuming_events(true, true).await;
}

#[cfg(unix)]
#[tokio::test]
async fn without_a_sandbox_empty_folders_are_the_agents_and_stay() {
    settled_cli_cleans_home_without_consuming_events(false, false).await;
}

/// A cancelled startup future can end before an admitted CLI process finishes writing its mount points.
/// No CLI output is synthesized: admission is held before the sandbox probe starts a process.
#[tokio::test]
async fn cancelled_startup_keeps_folder_cleanup_until_process_settlement() {
    let home = tempfile::tempdir().unwrap();
    let work = home.path().join("work");
    std::fs::create_dir(&work).unwrap();
    std::fs::create_dir(work.join(".git")).unwrap();
    let adapter = new_test_adapter(ClaudeCodeBackendConfig::default());
    let entered = Arc::new(tokio::sync::Notify::new());
    let admission = entered.clone();
    adapter
        .custody
        .install_spawn_admission(move || {
            admission.notify_one();
            std::future::pending()
        })
        .unwrap();
    let request = AgentWrapperRunRequest {
        prompt: "hello".into(),
        working_dir: Some(work.clone()),
        ..Default::default()
    };
    let normalized = NormalizedRequest {
        agent_kind: adapter.kind(),
        prompt: request.prompt.clone(),
        model_id: None,
        working_dir: request.working_dir.clone(),
        effective_timeout: None,
        env: [
            ("HOME".into(), home.path().display().to_string()),
            (
                "PATH".into(),
                crate::backends::test_support::fake_sandbox::path(),
            ),
        ]
        .into_iter()
        .collect(),
        policy: adapter.validate_and_extract_policy(&request).unwrap(),
    };
    let custody = adapter.attempt_custody(&normalized).unwrap();
    let mut startup = adapter.spawn(normalized);
    tokio::select! {
        _ = entered.notified() => {},
        _ = &mut startup => panic!("startup passed the admission gate"),
        _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => panic!("no sandbox probe"),
    }
    drop(startup);

    // Reproduce the ordering from fork-stop-dropping-the-run: these appear after the startup
    // future was dropped, but before the harness acknowledges all the processes as settled.
    for name in [
        ".cache/claude/staging",
        ".claude/cache/model-catalog",
        ".claude/debug",
    ] {
        std::fs::create_dir_all(home.path().join(name)).unwrap();
    }
    std::fs::create_dir(work.join(".git/worktrees")).unwrap();
    (custody.request_termination)();
    (custody.settle)().await.unwrap();
    for name in [".cache", ".claude"] {
        assert!(
            !home.path().join(name).exists(),
            "left {name} after settlement"
        );
    }
    assert!(
        !work.join(".git/worktrees").exists(),
        "left an empty worktree mount point"
    );
}
