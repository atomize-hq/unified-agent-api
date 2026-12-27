#![allow(clippy::await_holding_lock)]

use std::time::Duration;

use agent_api::{
    mcp::{
        AgentWrapperMcpAddRequest, AgentWrapperMcpAddTransport, AgentWrapperMcpCommandContext,
        AgentWrapperMcpListRequest,
    },
    AgentWrapperBackend, AgentWrapperError,
};

use super::{
    claude_support::{
        backend_error_message, claude_config_env, claude_gateway, claude_mcp_supported,
        FAKE_CLAUDE_SCENARIO_ENV,
    },
    support::{process_env_lock, EnvGuard, McpTestSandbox},
};

const TIMEOUT_STDOUT_SENTINEL: &str = "fake_claude_mcp timeout stdout sentinel";
const TIMEOUT_STDERR_SENTINEL: &str = "fake_claude_mcp timeout stderr sentinel";
const FAST_EXIT_STDOUT_SENTINEL: &str = "fake_claude_mcp fast-exit stdout sentinel";
const FAST_EXIT_STDERR_SENTINEL: &str = "fake_claude_mcp fast-exit stderr sentinel";
const CLAUDE_BINARY_ENV: &str = "CLAUDE_BINARY";
const PATH_ENV: &str = "PATH";

#[tokio::test]
async fn claude_mcp_unresolved_default_binary_returns_backend_error_without_writing_record() {
    if !claude_mcp_supported() {
        return;
    }

    let _env_lock = process_env_lock().lock().expect("lock process env");
    let sandbox = McpTestSandbox::new("claude_mcp_unresolved_default_binary").expect("sandbox");
    let empty_path_dir = sandbox.root().join("empty-path");
    std::fs::create_dir_all(&empty_path_dir).expect("create empty PATH dir");
    let _ambient_path = EnvGuard::set(PATH_ENV, empty_path_dir.as_os_str().to_os_string());
    let _claude_binary = EnvGuard::unset(CLAUDE_BINARY_ENV);

    let backend = agent_api::backends::claude_code::ClaudeCodeBackend::new(
        agent_api::backends::claude_code::ClaudeCodeBackendConfig {
            binary: None,
            claude_home: Some(sandbox.claude_home().to_path_buf()),
            env: claude_config_env(&sandbox, std::iter::empty()),
            ..Default::default()
        },
    );
    let kind = backend.kind();
    let mut gateway = agent_api::AgentWrapperGateway::new();
    gateway
        .register(std::sync::Arc::new(backend))
        .expect("register claude backend");

    let err = gateway
        .mcp_list(&kind, AgentWrapperMcpListRequest::default())
        .await
        .expect_err("unresolved default binary must fail with Backend");

    let message = backend_error_message(err);
    assert!(
        message.contains("spawn"),
        "spawn failures should mention spawn in the redacted backend error: {message}"
    );
    assert!(
        !sandbox.record_path().exists(),
        "pre-spawn resolution failure must not create an invocation record"
    );
}

#[tokio::test]
async fn claude_mcp_drift_returns_backend_error_without_mutating_capabilities() {
    if !claude_mcp_supported() {
        return;
    }

    let _env_lock = process_env_lock().lock().expect("lock process env");
    let sandbox = McpTestSandbox::new("claude_mcp_drift").expect("sandbox");
    let (backend, gateway, kind) = claude_gateway(
        &sandbox,
        false,
        claude_config_env(
            &sandbox,
            [(FAKE_CLAUDE_SCENARIO_ENV.to_string(), "drift".to_string())],
        ),
        None,
        None,
    );
    let before = backend.capabilities().ids.clone();

    let err = gateway
        .mcp_list(&kind, AgentWrapperMcpListRequest::default())
        .await
        .expect_err("drift must fail closed");

    let message = backend_error_message(err);
    assert!(
        !message.contains("unknown subcommand 'list'"),
        "drift error leaked subprocess stderr: {message}"
    );
    assert_eq!(backend.capabilities().ids, before);
}

#[tokio::test]
async fn claude_mcp_add_flag_drift_returns_backend_error_without_mutating_capabilities() {
    if !claude_mcp_supported() {
        return;
    }

    let _env_lock = process_env_lock().lock().expect("lock process env");
    let sandbox = McpTestSandbox::new("claude_mcp_add_flag_drift").expect("sandbox");
    let (backend, gateway, kind) = claude_gateway(
        &sandbox,
        true,
        claude_config_env(
            &sandbox,
            [(
                FAKE_CLAUDE_SCENARIO_ENV.to_string(),
                "add_flag_drift".to_string(),
            )],
        ),
        None,
        None,
    );
    let before = backend.capabilities().ids.clone();

    let err = gateway
        .mcp_add(
            &kind,
            AgentWrapperMcpAddRequest {
                name: "demo".to_string(),
                transport: AgentWrapperMcpAddTransport::Stdio {
                    command: vec!["node".to_string()],
                    args: vec!["server.js".to_string()],
                    env: Default::default(),
                },
                context: Default::default(),
            },
        )
        .await
        .expect_err("add flag drift must fail closed");

    let message = backend_error_message(err);
    assert!(
        !message.contains("unexpected argument '--transport'"),
        "drift error leaked subprocess stderr: {message}"
    );
    assert_eq!(backend.capabilities().ids, before);
    assert!(
        sandbox.record_path().exists(),
        "add flag drift path should have spawned the fake claude binary"
    );
}

#[tokio::test]
async fn claude_mcp_timeout_returns_backend_error_without_leaking_partial_output() {
    if !claude_mcp_supported() {
        return;
    }

    let _env_lock = process_env_lock().lock().expect("lock process env");
    let sandbox = McpTestSandbox::new("claude_mcp_timeout").expect("sandbox");
    let (_backend, gateway, kind) = claude_gateway(
        &sandbox,
        false,
        claude_config_env(
            &sandbox,
            [(
                FAKE_CLAUDE_SCENARIO_ENV.to_string(),
                "sleep_for_timeout".to_string(),
            )],
        ),
        None,
        None,
    );

    let err = gateway
        .mcp_list(
            &kind,
            AgentWrapperMcpListRequest {
                context: AgentWrapperMcpCommandContext {
                    timeout: Some(Duration::from_millis(500)),
                    ..Default::default()
                },
            },
        )
        .await
        .expect_err("timeout should return Backend error");

    let message = backend_error_message(err);
    assert!(
        !message.contains(TIMEOUT_STDOUT_SENTINEL),
        "timeout error leaked stdout sentinel: {message}"
    );
    assert!(
        !message.contains(TIMEOUT_STDERR_SENTINEL),
        "timeout error leaked stderr sentinel: {message}"
    );
    assert!(
        message.contains("timeout"),
        "timeout failures should stay redacted but mention timeout: {message}"
    );
}

#[tokio::test]
async fn claude_mcp_zero_timeout_returns_backend_error_without_leaking_partial_output() {
    if !claude_mcp_supported() {
        return;
    }

    let _env_lock = process_env_lock().lock().expect("lock process env");
    let sandbox = McpTestSandbox::new("claude_mcp_zero_timeout").expect("sandbox");
    let (_backend, gateway, kind) = claude_gateway(
        &sandbox,
        false,
        claude_config_env(
            &sandbox,
            [(
                FAKE_CLAUDE_SCENARIO_ENV.to_string(),
                "sleep_for_timeout".to_string(),
            )],
        ),
        None,
        None,
    );

    let err = gateway
        .mcp_list(
            &kind,
            AgentWrapperMcpListRequest {
                context: AgentWrapperMcpCommandContext {
                    timeout: Some(Duration::ZERO),
                    ..Default::default()
                },
            },
        )
        .await
        .expect_err("zero timeout should return Backend error");

    let message = backend_error_message(err);
    assert!(
        !message.contains(TIMEOUT_STDOUT_SENTINEL),
        "zero-timeout error leaked stdout sentinel: {message}"
    );
    assert!(
        !message.contains(TIMEOUT_STDERR_SENTINEL),
        "zero-timeout error leaked stderr sentinel: {message}"
    );
    assert!(
        message.contains("timeout"),
        "zero-timeout failures should stay redacted but mention timeout: {message}"
    );
    assert!(
        !sandbox.record_path().exists(),
        "zero-timeout path must fail before spawning the fake claude binary"
    );
}

#[tokio::test]
async fn claude_mcp_zero_timeout_fast_exit_still_returns_timeout_error() {
    if !claude_mcp_supported() {
        return;
    }

    let _env_lock = process_env_lock().lock().expect("lock process env");
    let sandbox = McpTestSandbox::new("claude_mcp_zero_timeout_fast_exit").expect("sandbox");
    let (_backend, gateway, kind) = claude_gateway(
        &sandbox,
        false,
        claude_config_env(
            &sandbox,
            [(
                FAKE_CLAUDE_SCENARIO_ENV.to_string(),
                "fast_exit_with_output".to_string(),
            )],
        ),
        None,
        None,
    );

    let err = gateway
        .mcp_list(
            &kind,
            AgentWrapperMcpListRequest {
                context: AgentWrapperMcpCommandContext {
                    timeout: Some(Duration::ZERO),
                    ..Default::default()
                },
            },
        )
        .await
        .expect_err("zero timeout should fail even for fast-exit commands");

    let message = backend_error_message(err);
    assert!(
        !message.contains(FAST_EXIT_STDOUT_SENTINEL),
        "zero-timeout error leaked fast-exit stdout sentinel: {message}"
    );
    assert!(
        !message.contains(FAST_EXIT_STDERR_SENTINEL),
        "zero-timeout error leaked fast-exit stderr sentinel: {message}"
    );
    assert!(
        message.contains("timeout"),
        "zero-timeout fast-exit failures should stay redacted but mention timeout: {message}"
    );
    assert!(
        !sandbox.record_path().exists(),
        "zero-timeout fast-exit path must fail before spawning the fake claude binary"
    );
}
