//! Agents by name, so that a caller needs no agent's own types.
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};

use crate::{AgentWrapperBackend, AgentWrapperError, AgentWrapperGateway, AgentWrapperKind};

/// What every agent can be set up with. An agent's own backend type may know more.
#[derive(Clone, Debug, Default)]
pub struct AgentWrapperBackendOptions {
    /// The agent's program. Without one, the one installed on this computer.
    pub binary: Option<PathBuf>,
    /// The folder with the agent's settings, sign-in and sessions. Without one, the user's own.
    pub home: Option<PathBuf>,
    /// Where runs work that name no folder.
    pub default_working_dir: Option<PathBuf>,
    /// For runs without a time limit. Zero is no limit, `None` is [`crate::DEFAULT_RUN_TIMEOUT`].
    pub default_timeout: Option<Duration>,
    /// Added to the environment of the agent's processes. A request's own values win.
    pub env: BTreeMap<String, String>,
    /// Whether callers may add and remove MCP servers.
    pub allow_mcp_write: bool,
    /// Whether a run may ask to go without the agent's sandbox. Dangerous.
    pub allow_external_sandbox_exec: bool,
    /// Whether a run may ask that hooks answer permission questions, which can let the model past the chosen
    /// safety level. `allow_external_sandbox_exec` permits it too.
    pub allow_approval_hooks: bool,
}

impl AgentWrapperGateway {
    /// Registers the agent of this name.
    ///
    /// Fails with `UnknownBackend` when this build has no such agent, and like [`Self::register`] when the
    /// name is taken. Starts nothing.
    pub fn register_by_name(
        &mut self,
        agent_kind: &AgentWrapperKind,
        options: AgentWrapperBackendOptions,
    ) -> Result<(), AgentWrapperError> {
        let backend = create(agent_kind.as_str(), options);
        self.register(backend.ok_or_else(|| AgentWrapperError::UnknownBackend {
            agent_kind: agent_kind.as_str().to_string(),
        })?)
    }
}

/// A build without agents has no use for the options.
#[allow(unused_variables)]
fn create(name: &str, options: AgentWrapperBackendOptions) -> Option<Arc<dyn AgentWrapperBackend>> {
    match name {
        #[cfg(feature = "codex")]
        "codex" => {
            use crate::backends::codex::{CodexBackend, CodexBackendConfig};
            Some(Arc::new(CodexBackend::new(CodexBackendConfig {
                binary: options.binary,
                codex_home: options.home,
                model: None,
                default_timeout: options.default_timeout,
                default_working_dir: options.default_working_dir,
                env: options.env,
                allow_mcp_write: options.allow_mcp_write,
                allow_external_sandbox_exec: options.allow_external_sandbox_exec,
                allow_approval_hooks: options.allow_approval_hooks,
            })))
        }
        #[cfg(feature = "claude_code")]
        "claude_code" => {
            use crate::backends::claude_code::{ClaudeCodeBackend, ClaudeCodeBackendConfig};
            Some(Arc::new(ClaudeCodeBackend::new(ClaudeCodeBackendConfig {
                binary: options.binary,
                claude_home: options.home,
                default_timeout: options.default_timeout,
                default_working_dir: options.default_working_dir,
                env: options.env,
                allow_mcp_write: options.allow_mcp_write,
                allow_external_sandbox_exec: options.allow_external_sandbox_exec,
                allow_approval_hooks: options.allow_approval_hooks,
            })))
        }
        _ => None,
    }
}
