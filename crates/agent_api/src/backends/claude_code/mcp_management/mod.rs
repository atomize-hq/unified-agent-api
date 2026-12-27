#![allow(dead_code)]

use std::ffi::OsString;

use crate::{
    mcp::{AgentWrapperMcpCommandContext, AgentWrapperMcpCommandOutput},
    AgentWrapperError,
};

mod argv;
mod resolve;
mod runner;

const CLAUDE_BINARY_ENV: &str = "CLAUDE_BINARY";
const CLAUDE_HOME_ENV: &str = "CLAUDE_CONFIG_DIR";
const DISABLE_AUTOUPDATER_ENV: &str = "DISABLE_AUTOUPDATER";
const PATH_ENV: &str = "PATH";

const PINNED_CAPTURE_FAILURE: &str =
    "claude_code backend error: capture (details redacted when unsafe)";
const PINNED_MCP_RUNTIME_CONFLICT: &str =
    "claude_code backend error: installed claude does not support pinned mcp management command shape (details redacted)";
const PINNED_PREPARE_CLAUDE_HOME_FAILURE: &str =
    "claude_code backend error: prepare the settings folder (details redacted when unsafe)";
const PINNED_SPAWN_FAILURE: &str =
    "claude_code backend error: spawn (details redacted when unsafe)";
const PINNED_TIMEOUT_FAILURE: &str =
    "claude_code backend error: timeout (details redacted when unsafe)";
const PINNED_WAIT_FAILURE: &str = "claude_code backend error: wait (details redacted when unsafe)";
const PINNED_URL_BEARER_TOKEN_ENV_VAR_UNSUPPORTED: &str =
    "claude mcp add url transport does not support bearer_token_env_var";

pub(super) fn claude_mcp_list_argv() -> Vec<OsString> {
    argv::claude_mcp_list_argv()
}

pub(super) fn claude_mcp_get_argv(name: &str) -> Vec<OsString> {
    argv::claude_mcp_get_argv(name)
}

pub(super) fn claude_mcp_remove_argv(name: &str) -> Vec<OsString> {
    argv::claude_mcp_remove_argv(name)
}

pub(super) fn claude_mcp_add_argv(
    name: &str,
    transport: &crate::mcp::AgentWrapperMcpAddTransport,
) -> Result<Vec<OsString>, AgentWrapperError> {
    argv::claude_mcp_add_argv(name, transport)
}

pub(super) async fn run_claude_mcp(
    config: super::ClaudeCodeBackendConfig,
    argv: Vec<OsString>,
    context: AgentWrapperMcpCommandContext,
) -> Result<AgentWrapperMcpCommandOutput, AgentWrapperError> {
    let resolved = resolve::resolve_claude_mcp_command(&config, &context)?;
    let captured = runner::capture_claude_mcp_output(&resolved, &argv).await?;
    runner::finalize_claude_mcp_output(&argv, captured)
}

fn backend_error(
    message: &'static str,
    reason: crate::AgentWrapperErrorReason,
) -> AgentWrapperError {
    AgentWrapperError::Backend {
        message: message.to_string(),
        reason,
    }
}

fn invalid_request(message: &'static str) -> AgentWrapperError {
    AgentWrapperError::InvalidRequest {
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests;
