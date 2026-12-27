#![cfg(unix)]

use claude_code::{ClaudeClient, ClaudePrintRequest, ClaudeProcessCustody};
use std::{fs, os::unix::fs::PermissionsExt};

#[tokio::test]
async fn a_recorded_settings_answer_preserves_validation_errors_without_exposing_them() {
    let dir = tempfile::tempdir().unwrap();
    let recording = dir.path().join("output.jsonl");
    fs::write(
        &recording,
        include_str!("fixtures/settings/invalid-language-2.1.352.jsonl"),
    )
    .unwrap();
    let program = dir.path().join("claude");
    fs::write(
        &program,
        format!("#!/bin/sh\ncat '{}'\n", recording.display()),
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let client = ClaudeClient::builder().binary(program).build();
    let answer = client
        .settings_of_run_with_custody(&ClaudePrintRequest::new(""), &ClaudeProcessCustody::new())
        .await
        .unwrap();
    assert!(answer["sources"]
        .as_array()
        .unwrap()
        .iter()
        .all(|it| it["source"] != "flagSettings"));
    assert_eq!(answer["errors"][0]["path"], "language");
}

#[tokio::test]
async fn invalid_sandbox_settings_report_validation_instead_of_a_missing_answer() {
    let dir = tempfile::tempdir().unwrap();
    let recording = dir.path().join("output.jsonl");
    fs::write(
        &recording,
        include_str!("fixtures/settings/invalid-sandbox-settings-2.1.352.jsonl"),
    )
    .unwrap();
    let program = dir.path().join("claude");
    fs::write(
        &program,
        format!("#!/bin/sh\ncat '{}'\n", recording.display()),
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let client = ClaudeClient::builder().binary(program).build();
    let error = client
        .settings_of_run_with_custody(
            &ClaudePrintRequest::new("").settings(r#"{"language":5}"#),
            &ClaudeProcessCustody::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "the settings of the run have a value that Claude Code does not accept"
    );
}
