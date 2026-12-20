//! Which session `resume last` means, asked before any run starts.
//!
//! `codex exec resume --last` opens a new session when it finds none and reports success, so the
//! selection cannot be left to it. This lists the sessions of the run's folder the way an
//! interactive resume or a fork does, and the run then resumes the one it found by id.
use std::{collections::BTreeMap, path::Path, time::Duration};

use codex::mcp::{ClientInfo, CodexAppServer, McpError, McpProcessCustody};
use tokio::time::Instant;

use super::super::{
    fork::{app_server_config, select_last, with_cleanup_error},
    CodexBackendConfig, CodexBackendError,
};

/// The time one run may take in total, counted from the caller's request.
#[derive(Clone, Copy)]
pub(super) struct Budget {
    limit: Option<Duration>,
    ends: Option<Instant>,
}
impl Budget {
    pub(super) fn new(limit: Option<Duration>, started_at: Instant) -> Self {
        let limit = limit.filter(|limit| !limit.is_zero());
        Self {
            limit,
            ends: limit.and_then(|limit| started_at.checked_add(limit)),
        }
    }
    fn exhausted(&self) -> CodexBackendError {
        CodexBackendError::Timeout {
            timeout: self.limit.unwrap_or_default(),
        }
    }
    /// What the lookup left for the run. Zero would mean "no limit" to the Codex client.
    pub(super) fn remaining(&self) -> Result<Duration, CodexBackendError> {
        match self.ends {
            None => Ok(self.limit.unwrap_or_default()),
            Some(ends) => Some(ends.saturating_duration_since(Instant::now()))
                .filter(|left| !left.is_zero())
                .ok_or_else(|| self.exhausted()),
        }
    }
    async fn within<T>(&self, work: impl std::future::Future<Output = T>) -> Option<T> {
        match self.ends {
            Some(ends) => tokio::time::timeout_at(ends, work).await.ok(),
            None => Some(work.await),
        }
    }
}

/// A session id becomes one argument of `codex exec resume`. One that Codex would read as an option,
/// `--last` above all, names no session.
pub(super) fn is_session_id(id: &str) -> bool {
    !id.trim().is_empty() && !id.starts_with('-')
}

/// Dropping this future stops the server, and `custody` still reports it. Every other end, running
/// out of time included, waits until the server is gone.
pub(super) async fn find(
    config: &CodexBackendConfig,
    env: &BTreeMap<String, String>,
    cwd: &Path,
    custody: McpProcessCustody,
    budget: Budget,
) -> Result<String, CodexBackendError> {
    let server = app_server_config(config, env, cwd)?;
    let process = custody.clone();
    let lookup = async {
        let server = CodexAppServer::with_capabilities_and_custody(
            server,
            ClientInfo {
                name: "agent_api".into(),
                version: env!("CARGO_PKG_VERSION").into(),
            },
            serde_json::json!({"experimentalApi": true}),
            custody,
        )
        .await?;
        let found = select_last(&server, cwd).await;
        let status = server.shutdown_and_wait().await;
        let (found, status) = (found?, status?);
        if !status.success() {
            return Err(McpError::Server("app-server exit failed".into()));
        }
        Ok(found)
    };
    let Some(found) = budget.within(lookup).await else {
        let settled = process.settle().await;
        let settled = settled.map_err(|error| McpError::Transport(error.to_string()));
        return Err(with_cleanup_error(budget.exhausted(), settled));
    };
    let id = found
        .map_err(CodexBackendError::AppServer)?
        .ok_or(CodexBackendError::ForkSelectionEmpty)?;
    if !is_session_id(&id) {
        return Err(CodexBackendError::AppServer(McpError::Server(
            "invalid thread identity".into(),
        )));
    }
    Ok(id)
}
