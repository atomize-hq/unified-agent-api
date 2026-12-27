//! A `claude_code` backend whose sandbox always works. See `fake_sandbox.rs`.
use agent_api::backends::claude_code::{ClaudeCodeBackend, ClaudeCodeBackendConfig};

#[path = "fake_sandbox.rs"]
mod fake_sandbox;

pub fn claude(mut config: ClaudeCodeBackendConfig) -> ClaudeCodeBackend {
    let path = || fake_sandbox::path();
    config.env.entry("PATH".into()).or_insert_with(path);
    ClaudeCodeBackend::new(config)
}
