//! Which session `resume last` means, asked before any run starts.
//!
//! `codex exec resume --last` opens a new session when it finds none and reports success, so the
//! selection cannot be left to it, and `codex exec fork` has no such option. This lists the sessions of
//! the run's folder, and the run then resumes or forks the one it found by id.
use std::{collections::BTreeMap, ffi::OsString, path::Path, time::Duration};

use codex::mcp::{ClientInfo, CodexAppServer, McpError, McpProcessCustody, StdioServerConfig};
use tokio::time::Instant;

use super::{
    super::{CodexBackendConfig, CodexBackendError},
    sessions,
};

/// How long Codex may take to get ready, and then to list the sessions. Allows checked home admission,
/// launcher queueing and a busy machine; the run's own deadline covers both steps and still rules.
const SETUP_LIMIT: Duration = Duration::from_secs(60);

/// The app server starts like the run itself: with its folder, binary, home and environment.
fn app_server_config(
    config: &CodexBackendConfig,
    env: &BTreeMap<String, String>,
    cwd: &Path,
) -> Result<StdioServerConfig, CodexBackendError> {
    let mut server =
        StdioServerConfig::for_codex_command(config.binary.clone(), config.codex_home.clone())
            .map_err(|_| {
                CodexBackendError::AppServer(McpError::Server("native setup failed".into()))
            })?;
    server.startup_timeout = SETUP_LIMIT;
    server.current_dir = Some(cwd.to_path_buf());
    let env = env.iter();
    let env = env.map(|(name, value)| (OsString::from(name), OsString::from(value)));
    server.env.extend(env);
    Ok(server)
}

/// The session last used in `cwd`, if it has one.
async fn select_last(server: &CodexAppServer, cwd: &Path) -> Result<Option<String>, McpError> {
    tokio::time::timeout(SETUP_LIMIT, sessions::select_last(server, cwd))
        .await
        .unwrap_or(Err(McpError::Timeout(SETUP_LIMIT)))
}

fn with_cleanup_error(
    original: CodexBackendError,
    cleanup: Result<(), McpError>,
) -> CodexBackendError {
    match cleanup {
        Ok(()) => original,
        Err(cleanup) => CodexBackendError::AppServerCleanup {
            original: Box::new(original),
            cleanup,
        },
    }
}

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
    /// Out of time, with what became of the run that was stopped for it.
    fn stopped<E>(&self, settled: Result<(), E>) -> CodexBackendError {
        match settled {
            Ok(()) => self.exhausted(),
            Err(_) => CodexBackendError::ExecCleanup {
                original: Box::new(self.exhausted()),
            },
        }
    }
    /// Starting the run, which waits for admission and for Codex to take the prompt, and the run
    /// itself. Out of time, it waits until what it started is gone. `custody` reports how that went.
    pub(super) async fn bounds<T>(
        &self,
        custody: &codex::ExecProcessCustody,
        work: impl std::future::Future<Output = T>,
    ) -> Result<T, CodexBackendError> {
        if let Some(ended) = self.within(work).await {
            return Ok(ended);
        }
        custody.request_termination();
        Err(self.stopped(custody.settle().await))
    }
    /// Out of time already, the work is not even begun.
    async fn within<T>(&self, work: impl std::future::Future<Output = T>) -> Option<T> {
        match self.ends {
            Some(ends) if Instant::now() >= ends => None,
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

/// What the server answered counts only if it also ended well. If it did neither, both are reported.
fn answered<T>(
    found: Result<T, McpError>,
    status: Result<std::process::ExitStatus, McpError>,
) -> Result<T, CodexBackendError> {
    let found = match found {
        Ok(found) => found,
        Err(error) => {
            let error = CodexBackendError::AppServer(error);
            return Err(with_cleanup_error(error, status.map(drop)));
        }
    };
    if !status.map_err(CodexBackendError::AppServer)?.success() {
        return Err(CodexBackendError::AppServer(McpError::Server(
            super::super::failure::EXIT_FAILED.into(),
        )));
    }
    Ok(found)
}

/// Why a lookup has no answer at all: the server never got ready, or else time ran out. What it started
/// is gone first. The client reports only one of two failures itself, so `settled` is what the custody
/// says of the cleanup.
fn unanswered(
    budget: &Budget,
    unready: Option<CodexBackendError>,
    settled: Result<(), McpError>,
) -> CodexBackendError {
    with_cleanup_error(unready.unwrap_or_else(|| budget.exhausted()), settled)
}

/// `overrides` are those of the run, so that both read the same settings.
///
/// Dropping this future stops the server, and `custody` still reports it. Every other end, running
/// out of time included, waits until the server is gone.
pub(super) async fn find(
    config: &CodexBackendConfig,
    env: &BTreeMap<String, String>,
    cwd: &Path,
    overrides: BTreeMap<String, serde_json::Value>,
    custody: McpProcessCustody,
    budget: Budget,
) -> Result<String, CodexBackendError> {
    let server = app_server_config(config, env, cwd)?;
    let process = custody.clone();
    let settled = || async {
        let settled = process.settle().await;
        settled.map_err(|error| McpError::Transport(error.to_string()))
    };
    let lookup = async {
        let started = CodexAppServer::with_overrides_and_custody(
            server,
            overrides,
            ClientInfo {
                name: "agent_api".into(),
                version: env!("CARGO_PKG_VERSION").into(),
            },
            serde_json::json!({"experimentalApi": true}),
            custody,
        )
        .await;
        let server = started.map_err(CodexBackendError::AppServer)?;
        let found = select_last(&server, cwd).await;
        Ok((found, server.shutdown_and_wait().await))
    };
    let (found, status) = match budget.within(lookup).await {
        Some(Ok(ended)) => ended,
        unready => {
            return Err(unanswered(
                &budget,
                unready.and_then(Result::err),
                settled().await,
            ))
        }
    };
    let id = answered(found, status)?.ok_or(CodexBackendError::ForkSelectionEmpty)?;
    if !is_session_id(&id) {
        return Err(CodexBackendError::AppServer(McpError::Server(
            "invalid thread identity".into(),
        )));
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Neither ending hides that the server could not be cleaned up.
    #[test]
    fn a_lookup_without_an_answer_reports_a_failed_cleanup_too() {
        let budget = Budget::new(Some(Duration::from_secs(7)), Instant::now());
        let unready = || CodexBackendError::AppServer(McpError::Server("not ready".into()));
        let failed = || Err(McpError::Transport("still running".into()));
        for (start, expected) in [(Some(unready()), "not ready"), (None, "7s")] {
            let said = format!("{:?}", unanswered(&budget, start, failed()));
            assert!(said.contains(expected), "{said}");
            assert!(said.contains("still running"), "{said}");
        }
        let said = format!("{:?}", unanswered(&budget, Some(unready()), Ok(())));
        assert_eq!(said, format!("{:?}", unready()));
    }
    /// A caller that runs out of time also learns when what was started could not be cleaned up.
    #[test]
    fn running_out_of_time_reports_a_failed_cleanup() {
        let budget = Budget::new(Some(Duration::from_secs(7)), Instant::now());
        let limit = |error: &CodexBackendError| match error {
            CodexBackendError::Timeout { timeout } => timeout.as_secs(),
            other => panic!("{other:?}"),
        };
        assert_eq!(limit(&budget.stopped(Ok::<(), String>(()))), 7);
        match budget.stopped(Err("one program is still running")) {
            CodexBackendError::ExecCleanup { original } => assert_eq!(limit(&original), 7),
            other => panic!("{other:?}"),
        }
    }
    /// Nothing is begun after the limit, not even for a moment.
    #[tokio::test]
    async fn out_of_time_already_begins_nothing() {
        let began = std::cell::Cell::new(false);
        for (limit, begins) in [
            (Some(1), false),
            (Some(60_000), true),
            (Some(0), true),
            (None, true),
        ] {
            began.set(false);
            let started_at = Instant::now() - Duration::from_secs(1);
            let budget = Budget::new(limit.map(Duration::from_millis), started_at);
            let custody = Default::default();
            let ended = budget.bounds(&custody, async { began.set(true) }).await;
            assert_eq!((ended.is_ok(), began.get()), (begins, begins), "{limit:?}");
        }
    }
    /// The server can answer with an error and then not go away either.
    #[cfg(unix)]
    #[test]
    fn a_failed_answer_does_not_hide_a_failed_cleanup() {
        use std::os::unix::process::ExitStatusExt;
        let ended = |code| Ok(std::process::ExitStatus::from_raw(code));
        let refused = || Err::<(), _>(McpError::Server("refused".into()));
        let stuck = || Err(McpError::Transport("still running".into()));
        let shown = |answer, status| {
            super::super::super::harness::render_backend_error_message(
                &answered::<()>(answer, status).unwrap_err(),
            )
        };
        assert!(answered(Ok(7), ended(0)).is_ok_and(|id| id == 7));
        for (answer, status, message) in [
            (Ok(()), ended(256), "codex app-server rpc error"),
            (Ok(()), stuck(), "codex app-server rpc error"),
            (refused(), ended(256), "codex app-server rpc error"),
            (
                refused(),
                stuck(),
                "codex app-server rpc error; codex app-server cleanup failed (transport)",
            ),
        ] {
            assert_eq!(shown(answer, status), message);
        }
    }
}
