use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use codex::mcp::{CodexAppServer, McpError, StdioServerConfig};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::{
    backend_harness::{BackendSpawn, DynBackendCompletionFuture, DynBackendEventStream},
    backends::spawn_path::resolve_effective_working_dir,
    AgentWrapperError, AgentWrapperEvent, AgentWrapperEventKind, AgentWrapperRunRequest,
};

use super::{
    mapping::{error_event, status_event},
    CodexApprovalPolicy, CodexBackendCompletion, CodexBackendConfig, CodexBackendError,
    CodexBackendEvent, CodexHandleFacetState, CodexSandboxMode, CodexTerminationHandle,
};

use super::super::{
    session_selectors::{parse_session_fork_v1, SessionSelectorV1, EXT_SESSION_FORK_V1},
    termination::{TerminationHandle, TerminationState},
};

#[derive(Clone, Debug)]
pub(super) struct ForkFlowRequest {
    pub(super) custody: codex::mcp::McpProcessCustody,
    pub(super) selector: Option<SessionSelectorV1>,
    pub(super) is_fork: bool,
    pub(super) model_id: Option<String>,
    pub(super) add_dirs: Vec<PathBuf>,
    pub(super) interaction_handler: Option<super::interaction::Handler>,
    pub(super) started_at: tokio::time::Instant,
    pub(super) prompt: String,
    pub(super) working_dir: Option<PathBuf>,
    pub(super) effective_timeout: Option<Duration>,
    pub(super) env: BTreeMap<String, String>,
    pub(super) config: CodexBackendConfig,
    pub(super) run_start_cwd: Option<PathBuf>,
    pub(super) termination: Option<Arc<TerminationState<CodexTerminationHandle>>>,
    pub(super) non_interactive: bool,
    pub(super) external_sandbox: bool,
    pub(super) approval_policy: Option<CodexApprovalPolicy>,
    pub(super) sandbox_mode: CodexSandboxMode,
    pub(super) launch: super::launch_settings::LaunchSettings,
    pub(super) handle_state: Arc<std::sync::Mutex<CodexHandleFacetState>>,
}

pub(super) fn extract_fork_selector_v1(
    request: &AgentWrapperRunRequest,
) -> Result<Option<SessionSelectorV1>, AgentWrapperError> {
    request
        .extensions
        .get(EXT_SESSION_FORK_V1)
        .map(parse_session_fork_v1)
        .transpose()
}

#[derive(Clone)]
pub(super) struct AppServerTurnCancelHandle {
    cancel: mpsc::UnboundedSender<()>,
}

impl TerminationHandle for AppServerTurnCancelHandle {
    fn request_termination(&self) {
        let _ = self.cancel.send(());
    }
}

fn map_sandbox_mode(mode: &CodexSandboxMode) -> &'static str {
    match mode {
        CodexSandboxMode::ReadOnly => "read-only",
        CodexSandboxMode::WorkspaceWrite => "workspace-write",
        CodexSandboxMode::DangerFullAccess => "danger-full-access",
    }
}

fn effective_approval_policy(
    non_interactive: bool,
    policy: Option<&CodexApprovalPolicy>,
) -> Option<Value> {
    if non_interactive {
        return Some(Value::String("never".into()));
    }
    policy.map(|policy| match policy {
        CodexApprovalPolicy::Untrusted => Value::String("untrusted".into()),
        CodexApprovalPolicy::OnFailure => Value::String("on-failure".into()),
        CodexApprovalPolicy::OnRequest => Value::String("on-request".into()),
        CodexApprovalPolicy::Never => Value::String("never".into()),
        CodexApprovalPolicy::Granular(value) => value.clone(),
    })
}

fn resolve_fork_effective_cwd(
    config: &CodexBackendConfig,
    run_start_cwd: Option<&PathBuf>,
    working_dir: Option<&PathBuf>,
) -> Result<PathBuf, CodexBackendError> {
    resolve_effective_working_dir(
        working_dir.map(PathBuf::as_path),
        config.default_working_dir.as_deref(),
        run_start_cwd.map(PathBuf::as_path),
    )
    .ok_or(CodexBackendError::WorkingDirectoryUnresolved)
}

/// How long Codex may take over each step before a turn starts. Allows checked home admission,
/// launcher queueing and a busy machine; the run's own deadline covers every step and still rules.
const SETUP_LIMIT: Duration = Duration::from_secs(60);

/// How every app server of this backend starts: the run's folder, binary, home and environment.
pub(super) fn app_server_config(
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
    server.env.extend(
        env.iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v))),
    );
    Ok(server)
}

/// The session last used in `cwd`, if it has one. Listing them is one step of the setup.
pub(super) async fn select_last(
    server: &CodexAppServer,
    cwd: &Path,
) -> Result<Option<String>, McpError> {
    tokio::time::timeout(SETUP_LIMIT, sessions::select_last(server, cwd))
        .await
        .unwrap_or(Err(McpError::Timeout(SETUP_LIMIT)))
}

/// Remembers the session for the run's result. An id over the published bound counts as unknown.
fn install_thread_id(handle_state: &Arc<std::sync::Mutex<CodexHandleFacetState>>, thread_id: &str) {
    if thread_id.len() > super::SESSION_HANDLE_ID_BOUND_BYTES {
        return;
    }
    if let Ok(mut state) = handle_state.lock() {
        state.thread_id = Some(thread_id.to_string());
    }
}

mod broker;
mod default_approval;
mod lifecycle;
mod native_config;
mod notifications;
mod sessions;
mod text_pieces;
mod turn;
pub(super) use notifications::{is_approval_request_notification, map_app_server_notification};
pub(super) use sessions::{same_thread, thread_digits};

pub(super) async fn spawn_fork_v1_flow(
    req: ForkFlowRequest,
) -> Result<
    BackendSpawn<CodexBackendEvent, CodexBackendCompletion, CodexBackendError>,
    CodexBackendError,
> {
    // No process await may precede BackendSpawn: the generic harness's startup-cancel
    // branch is safe only while there is no child. Our task owns every later await.
    let effective_cwd = resolve_fork_effective_cwd(
        &req.config,
        req.run_start_cwd.as_ref(),
        req.working_dir.as_ref(),
    )?;
    let (cancel_tx, cancel_rx) = mpsc::unbounded_channel();
    if let Some(state) = req.termination.as_ref() {
        state.set_handle(CodexTerminationHandle::AppServerTurn(
            AppServerTurnCancelHandle { cancel: cancel_tx },
        ));
    }
    let (event_tx, event_rx) =
        mpsc::channel::<CodexBackendEvent>(crate::backend_harness::DEFAULT_EVENT_CHANNEL_CAPACITY);
    let (completion_tx, completion_rx) = oneshot::channel();
    tokio::spawn(async move {
        let result = lifecycle::run(req, effective_cwd, cancel_rx, &event_tx).await;
        if let Err(err) = &result {
            let message = super::harness::render_backend_error_message(err);
            let _ = event_tx
                .send(CodexBackendEvent::TerminalError { message })
                .await;
        }
        let _ = completion_tx.send(result);
    });

    let events: DynBackendEventStream<CodexBackendEvent, CodexBackendError> = Box::pin(
        futures_util::stream::unfold(event_rx, |mut rx| async move {
            rx.recv().await.map(|event| (Ok(event), rx))
        }),
    );

    let completion: DynBackendCompletionFuture<CodexBackendCompletion, CodexBackendError> =
        Box::pin(async move {
            completion_rx
                .await
                .unwrap_or(Err(CodexBackendError::CompletionTaskDropped))
        });

    Ok(BackendSpawn {
        events,
        completion,
        events_observability: None,
    })
}

/// `initialize` and the message stream both notice a lost connection, in either order. Until the server
/// is ready that is a failed start, whichever is first.
fn during_start(error: CodexBackendError, ready: bool) -> CodexBackendError {
    match error {
        CodexBackendError::AppServer(codex::mcp::McpError::Transport(why)) if !ready => {
            CodexBackendError::AppServer(codex::mcp::McpError::Handshake(why))
        }
        CodexBackendError::AppServer(error @ codex::mcp::McpError::Disconnected) if !ready => {
            CodexBackendError::AppServer(codex::mcp::McpError::Handshake(error.to_string()))
        }
        error => error,
    }
}

pub(super) fn with_cleanup_error(
    original: CodexBackendError,
    cleanup: Result<(), codex::mcp::McpError>,
) -> CodexBackendError {
    match cleanup {
        Ok(()) => original,
        Err(cleanup) => CodexBackendError::AppServerCleanup {
            original: Box::new(original),
            cleanup,
        },
    }
}

#[cfg(test)]
#[cfg(unix)]
mod custody_tests;
