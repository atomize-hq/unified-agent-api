use std::{
    collections::BTreeMap,
    path::PathBuf,
    pin::Pin,
    process::ExitStatus,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use codex::{CodexError, ExecStreamError, ExecStreamRequest, ItemPayload, ThreadEvent, TurnFailed};
use futures_core::Stream;
use futures_util::StreamExt;
use tokio::sync::{mpsc, oneshot};

use crate::{
    backend_harness::{BackendSpawn, EventObservabilitySignal, DEFAULT_EVENT_CHANNEL_CAPACITY},
    backends::{
        run_options::{Protection, Warning},
        spawn_path::resolve_effective_working_dir,
    },
    AgentWrapperErrorReason,
};

use super::failure::{self, Failure};

mod edit_log;
mod last_session;
mod sessions;

/// The recorded session a run begins with, and whether it goes on in it or in a new one.
#[derive(Clone, Debug)]
pub(super) enum Continued {
    Resume(super::SessionSelectorV1),
    Fork(super::SessionSelectorV1),
}

impl Continued {
    fn selector(&self) -> &super::SessionSelectorV1 {
        match self {
            Self::Resume(selector) | Self::Fork(selector) => selector,
        }
    }

    /// Why this run must stop, when Codex works in the session `reported` and was given `source`.
    fn mismatch(&self, source: &str, reported: &str) -> Option<&'static str> {
        match (self, sessions::same_thread(source, reported)) {
            (Self::Resume(_), false) => Some(super::PINNED_OTHER_SESSION),
            (Self::Fork(_), true) => Some(super::PINNED_NOT_FORKED),
            _ => None,
        }
    }
}

pub(super) struct ExecFlowRequest {
    pub(super) custody: codex::ExecProcessCustody,
    /// Owns the app server that names the last session, when the run has to ask for it.
    pub(super) lookup_custody: codex::mcp::McpProcessCustody,
    pub(super) started_at: tokio::time::Instant,
    pub(super) config: super::CodexBackendConfig,
    pub(super) run_start_cwd: Option<PathBuf>,
    pub(super) termination:
        Option<Arc<super::super::termination::TerminationState<super::CodexTerminationHandle>>>,
    pub(super) add_dirs: Vec<PathBuf>,
    pub(super) external_sandbox: bool,
    pub(super) sandbox_mode: super::CodexSandboxMode,
    pub(super) protection: Protection,
    pub(super) launch: super::launch_settings::LaunchSettings,
    pub(super) continued: Option<Continued>,
    pub(super) prompt: String,
    pub(super) model_id: Option<String>,
    pub(super) working_dir: Option<PathBuf>,
    pub(super) effective_timeout: Option<Duration>,
    pub(super) env: BTreeMap<String, String>,
    pub(super) handle_state: Arc<Mutex<super::CodexHandleFacetState>>,
    /// Whether the caller asked for what went into its tools and came out.
    pub(super) tool_contents: bool,
}

#[derive(Clone, Debug, Default)]
struct CodexStreamState {
    saw_thread_id: bool,
    saw_stream_error: bool,
    failure: Option<Failure>,
    /// What the last failure that Codex reported was about.
    reported: Option<AgentWrapperErrorReason>,
    last_transport_error_code: Option<String>,
    last_transport_error_message: Option<String>,
}

/// Why a run that ended badly did so, when nothing more special is known.
fn unexplained(state: &CodexStreamState, status: ExitStatus) -> Failure {
    #[cfg(unix)]
    let killed = std::os::unix::process::ExitStatusExt::signal(&status).is_some();
    #[cfg(not(unix))]
    let killed = false;
    let reason = match state.reported {
        Some(reason) if reason != AgentWrapperErrorReason::Other => reason,
        // The report may have been in a line that nobody could read.
        None if !state.saw_stream_error => AgentWrapperErrorReason::Crashed,
        _ if killed => AgentWrapperErrorReason::Crashed,
        _ => AgentWrapperErrorReason::Other,
    };
    let message = failure::message(reason).map(str::to_string);
    Failure {
        message: message
            .unwrap_or_else(|| format!("codex exited non-zero: {status:?} (stderr redacted)")),
        reason,
    }
}

async fn forward_backend_event(
    event_tx: &mpsc::Sender<Result<super::CodexBackendEvent, super::CodexBackendError>>,
    forward: &mut bool,
    event: Result<super::CodexBackendEvent, super::CodexBackendError>,
) {
    if !*forward {
        return;
    }

    if event_tx.send(event).await.is_err() {
        *forward = false;
    }
}

async fn wait_for_event_processing(
    events_done_rx: &mut Option<oneshot::Receiver<()>>,
    should_wait: bool,
) {
    if !should_wait {
        return;
    }

    let Some(rx) = events_done_rx.take() else {
        return;
    };

    // Consumer observability can end before the event task drains a buffered tail of suppressed
    // terminal errors. Only `events_done_rx` proves the drainer finished classification.
    let _ = rx.await;
}

struct ObservabilityEventStream {
    rx: mpsc::Receiver<Result<super::CodexBackendEvent, super::CodexBackendError>>,
    events_observability: Option<EventObservabilitySignal>,
}

impl ObservabilityEventStream {
    fn signal_observability(&self) {
        if let Some(signal) = self.events_observability.as_ref() {
            signal.signal();
        }
    }
}

impl Stream for ObservabilityEventStream {
    type Item = Result<super::CodexBackendEvent, super::CodexBackendError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let poll = Pin::new(&mut self.rx).poll_recv(cx);
        if matches!(poll, Poll::Ready(None)) {
            self.signal_observability();
        }
        poll
    }
}

impl Drop for ObservabilityEventStream {
    fn drop(&mut self) {
        self.signal_observability();
    }
}

pub(super) fn is_model_runtime_rejection_signal(code: Option<&str>) -> bool {
    code == Some("model_runtime_rejection")
}

fn is_unknown_bypass_flag_stderr(stderr: &str) -> bool {
    let stderr = stderr.to_ascii_lowercase();
    if !stderr.contains("dangerously-bypass-approvals-and-sandbox") {
        return false;
    }

    const UNKNOWN_SIGNALS: &[&str] = &[
        "unknown",
        "unrecognized",
        "unexpected",
        "unknown option",
        "unknown flag",
        "unrecognized option",
        "unrecognized flag",
        "unexpected argument",
        "found argument",
        "invalid option",
        "invalid flag",
    ];

    UNKNOWN_SIGNALS.iter().any(|signal| stderr.contains(signal))
}

fn map_sandbox_mode(mode: &super::CodexSandboxMode) -> codex::SandboxMode {
    match mode {
        super::CodexSandboxMode::ReadOnly => codex::SandboxMode::ReadOnly,
        super::CodexSandboxMode::WorkspaceWrite => codex::SandboxMode::WorkspaceWrite,
        super::CodexSandboxMode::DangerFullAccess => codex::SandboxMode::DangerFullAccess,
    }
}

pub(super) async fn spawn_exec_flow(
    req: ExecFlowRequest,
    warnings: &mut Vec<Warning>,
) -> Result<
    BackendSpawn<super::CodexBackendEvent, super::CodexBackendCompletion, super::CodexBackendError>,
    super::CodexBackendError,
> {
    let ExecFlowRequest {
        custody,
        lookup_custody,
        started_at,
        config,
        run_start_cwd,
        termination,
        add_dirs,
        external_sandbox,
        mut sandbox_mode,
        protection,
        launch,
        continued,
        prompt,
        model_id,
        working_dir,
        effective_timeout,
        env,
        handle_state,
        tool_contents,
    } = req;

    let effective_model_id = model_id.clone().or_else(|| config.model.clone());

    let mut builder = codex::CodexClient::builder()
        .json(true)
        .mirror_stdout(false)
        .quiet(true)
        .color_mode(codex::ColorMode::Never)
        // Otherwise the wrapper picks the effort itself, over the settings of the user and the caller.
        .auto_reasoning_defaults(false)
        // Nobody can answer a question during a run.
        .approval_policy(codex::ApprovalPolicy::Never);

    if external_sandbox {
        builder = builder.dangerously_bypass_approvals_and_sandbox(true);
    } else {
        // Pinned exec ignores root -a and AutoReview can remove its headless
        // Never default. An explicit config override survives both paths.
        builder = builder.config_override("approval_policy", "\"never\"");
    }

    if let Some(binary) = config.binary.as_ref() {
        builder = builder.binary(binary.clone());
    }

    if let Some(codex_home) = config.codex_home.as_ref() {
        builder = builder.codex_home(codex_home.clone());
    }

    if let Some(model) = effective_model_id.as_ref() {
        builder = builder.model(model.clone());
    }

    let working_dir = resolve_effective_working_dir(
        working_dir.as_deref(),
        config.default_working_dir.as_deref(),
        run_start_cwd.as_deref(),
    )
    .ok_or(super::CodexBackendError::WorkingDirectoryUnresolved)?;
    builder = builder.working_dir(working_dir.clone());
    let mut overrides = launch.overrides(&working_dir);
    if let Some(effort) = &launch.effort {
        overrides.insert("model_reasoning_effort".into(), effort.as_str().into());
    }
    for (name, value) in &overrides {
        // Only values that TOML can hold were let in.
        if let Some(value) = codex::config_value(value) {
            builder = builder.config_override(name, value);
        }
    }

    // A run that a lookup or a question about its sandbox comes before is several programs, and one limit
    // covers all of them, from the caller's request on.
    let budget = last_session::Budget::new(effective_timeout, started_at);
    if let Some(super::SessionSelectorV1::Id { id }) = continued.as_ref().map(Continued::selector) {
        if sessions::thread_digits(id).is_none() {
            return Err(super::CodexBackendError::ForkSessionNotFound);
        }
    }

    let sandboxed = !external_sandbox && sandbox_mode != super::CodexSandboxMode::DangerFullAccess;
    if sandboxed {
        let client = builder.clone().build();
        let check = client.check_sandbox_with_custody(&env, &working_dir, &custody);
        match budget.bounds(&custody, check).await? {
            Ok(()) => {}
            Err(CodexError::SandboxUnavailable { .. }) if protection.run_without_sandbox => {
                sandbox_mode = super::CodexSandboxMode::DangerFullAccess;
                warnings.push(Warning::NoSandbox);
            }
            Err(error) => return Err(super::CodexBackendError::Exec(error.into())),
        }
    }
    // Saved allow rules and approval hooks must not open a sandbox that the caller chose.
    let enforced = protection.level.is_some()
        && !external_sandbox
        && sandbox_mode != super::CodexSandboxMode::DangerFullAccess;
    builder = builder
        .sandbox_mode(map_sandbox_mode(&sandbox_mode))
        .enforce_sandbox(enforced)
        .approval_hooks(protection.approval_hooks);

    let has_add_dirs = !add_dirs.is_empty();
    if has_add_dirs {
        let probe_client = builder.clone().build();
        let probe = probe_client
            .probe_capabilities_with_env_overrides_for_current_dir_with_custody(
                &env,
                &working_dir,
                Some(&custody),
            );
        let capabilities = match continued.as_ref().map(Continued::selector) {
            Some(super::SessionSelectorV1::Last) => budget.bounds(&custody, probe).await?,
            _ => probe.await,
        };
        if !capabilities.guard_add_dir().is_supported() {
            return Err(super::CodexBackendError::AddDirsRejectedByRuntime);
        }
        // Streaming uses this same builder, cwd, environment and custody. Retain
        // this attempt's actual probe result rather than launching a second pass.
        // Native admission and executable custody remain independent checks.
        builder = builder.capability_snapshot(capabilities);
    }

    // Codex crate treats `Duration::ZERO` as “no timeout”. It counts from the moment the program
    // exists, so a run of several programs leaves the limit to the budget.
    let mut looked_up = false;
    let source = match continued.as_ref().map(Continued::selector) {
        None => None,
        Some(super::SessionSelectorV1::Id { id }) => Some(id.clone()),
        Some(super::SessionSelectorV1::Last) => {
            let id = last_session::find(
                &config,
                &env,
                &working_dir,
                overrides,
                lookup_custody,
                budget,
            );
            let id = id.await?;
            looked_up = true;
            Some(id)
        }
    };
    let budgeted = looked_up || enforced;
    builder = builder.timeout(match effective_timeout {
        Some(limit) if !budgeted => limit,
        _ => Duration::ZERO,
    });
    builder = builder.add_dirs(add_dirs);

    let client = builder.build();
    let home = config.codex_home.as_deref();
    let mut edits = tool_contents
        .then(|| edit_log::EditLog::new(home, &env, &working_dir))
        .flatten();

    let source_id = source.clone();
    let has_source = continued.is_some();
    let suppress_transport_errors = has_source;
    let stream_state = Arc::new(Mutex::new(CodexStreamState::default()));

    let run = async {
        match (&continued, source) {
            (Some(Continued::Resume(_)), Some(id)) => {
                let request = codex::ResumeRequest::with_id(id).prompt(prompt);
                client
                    .stream_resume_with_env_overrides_custody(request, &env, &custody)
                    .await
            }
            (Some(Continued::Fork(_)), Some(id)) => {
                let request = codex::ForkRequest::new(id).prompt(prompt);
                client
                    .stream_fork_with_env_overrides_custody(request, &env, &custody)
                    .await
            }
            _ => {
                let request = ExecStreamRequest {
                    prompt,
                    ephemeral: false,
                    ignore_rules: false,
                    ignore_user_config: false,
                    idle_timeout: None,
                    output_last_message: None,
                    output_schema: None,
                    json_event_log: None,
                };
                client
                    .stream_exec_with_env_overrides_custody(request, &env, &custody)
                    .await
            }
        }
    };
    let handle = if budgeted {
        budget.bounds(&custody, run).await?
    } else {
        run.await
    }
    .map_err(super::CodexBackendError::Exec)?;

    let codex::ExecStreamControl {
        events,
        completion,
        termination: termination_handle,
    } = handle;

    let stop = termination_handle.clone();
    if let Some(state) = termination.as_ref() {
        state.set_handle(termination_handle);
    }

    let selected = continued.as_ref().map(|from| from.selector().clone());
    let (completion_tx, completion_rx) =
        oneshot::channel::<Result<super::CodexBackendCompletion, super::CodexBackendError>>();
    let (tail_tx, tail_rx) = oneshot::channel::<Option<String>>();
    let (events_done_tx, events_done_rx) = oneshot::channel::<()>();
    let stream_state_for_completion = Arc::clone(&stream_state);
    let has_effective_model_id = effective_model_id.is_some();
    let waits_on_event_classification = has_source || has_add_dirs || has_effective_model_id;
    let events_observability =
        waits_on_event_classification.then(EventObservabilitySignal::default);
    tokio::spawn(async move {
        let mut events_done_rx = Some(events_done_rx);
        let outcome = if budgeted {
            budget.bounds(&custody, completion).await
        } else {
            Ok(completion.await)
        };
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                let _ = completion_tx.send(Err(error));
                let _ = tail_tx.send(None);
                return;
            }
        };

        match outcome {
            Ok(exec_completion) => {
                // Completion classification depends on the event task when a suppressed terminal
                // `ThreadEvent::Error` can set backend-owned failure state, so this wait is a
                // correctness boundary rather than a latency optimization.
                wait_for_event_processing(&mut events_done_rx, waits_on_event_classification).await;
                let state = stream_state_for_completion.lock();
                let failure = state.ok().and_then(|state| state.failure.clone());
                let tail = failure.as_ref().map(|failure| failure.message.clone());
                let completion = super::CodexBackendCompletion {
                    status: exec_completion.status,
                    final_text: exec_completion.last_message,
                    usage: None,
                    failure,
                };
                let _ = completion_tx.send(Ok(completion));
                let _ = tail_tx.send(tail);
            }
            Err(ExecStreamError::Codex(CodexError::NonZeroExit { status, stderr })) => {
                // Everything Codex printed is read first. The reason can be in its last line.
                wait_for_event_processing(&mut events_done_rx, true).await;
                let state = stream_state_for_completion.lock();
                let state = state.map(|state| state.clone()).unwrap_or_default();

                let says_not_found =
                    |text: &Option<String>| text.as_deref().is_some_and(super::is_not_found_signal);
                let not_found = !state.saw_thread_id
                    && !state.saw_stream_error
                    && (super::is_not_found_signal(&stderr)
                        || says_not_found(&state.last_transport_error_message)
                        || says_not_found(&state.last_transport_error_code));
                let selector = selected.as_ref().filter(|_| not_found);
                let failure = if let Some(failure) = state.failure.clone() {
                    failure
                } else if external_sandbox && is_unknown_bypass_flag_stderr(&stderr) {
                    Failure::other(super::PINNED_EXTERNAL_SANDBOX_FLAG_UNSUPPORTED)
                } else if let Some(selector) = selector {
                    Failure::other(super::pinned_selection_failure_message(selector))
                } else {
                    unexplained(&state, status)
                };

                let tail = failure.message.clone();
                let completion = super::CodexBackendCompletion {
                    status,
                    final_text: None,
                    usage: None,
                    failure: Some(failure),
                };
                let _ = completion_tx.send(Ok(completion));
                let _ = tail_tx.send(Some(tail));
            }
            Err(err) => {
                let _ = completion_tx.send(Err(super::CodexBackendError::Exec(err)));
                let _ = tail_tx.send(None);
            }
        }
    });

    let (event_tx, event_rx) = mpsc::channel::<
        Result<super::CodexBackendEvent, super::CodexBackendError>,
    >(DEFAULT_EVENT_CHANNEL_CAPACITY);

    tokio::spawn(async move {
        let mut events = events;
        let mut events_done_tx = Some(events_done_tx);
        let mut tail_rx = Some(tail_rx);
        let mut forward = true;

        while let Some(item) = events.next().await {
            match item {
                Ok(mut thread_ev) => {
                    // Codex was told which session to use. Any other work is not this run.
                    let reported = thread_ev.thread_id();
                    let known = continued.as_ref().zip(source_id.as_deref()).zip(reported);
                    let wrong = known.and_then(|((from, id), got)| from.mismatch(id, got));
                    if let Some(message) = wrong {
                        if let Ok(mut snapshot) = stream_state.lock() {
                            snapshot.saw_thread_id = true;
                            snapshot.failure = Some(Failure::other(message));
                        }
                        stop.request_termination();
                        continue;
                    }
                    if let (ThreadEvent::TurnCompleted(turn), Ok(mut state)) =
                        (&thread_ev, handle_state.lock())
                    {
                        state.usage = super::usage::of_exec(turn, has_source);
                    }

                    let suppress_add_dirs_runtime_rejection = has_add_dirs
                        && matches!(
                            &thread_ev,
                            ThreadEvent::Error(err)
                                if super::is_add_dirs_runtime_rejection_signal(
                                    err.message.as_str()
                                )
                        );

                    let suppress_model_runtime_rejection =
                        effective_model_id.as_deref().is_some_and(|_| {
                            matches!(
                                &thread_ev,
                                ThreadEvent::Error(err)
                                    if is_model_runtime_rejection_signal(
                                        err.code.as_deref()
                                    )
                            )
                        });

                    if let Ok(mut snapshot) = stream_state.lock() {
                        if thread_ev.thread_id().is_some() {
                            snapshot.saw_thread_id = true;
                        }

                        if let ThreadEvent::Error(error)
                        | ThreadEvent::TurnFailed(TurnFailed { error, .. }) = &thread_ev
                        {
                            let code = error.code.as_deref();
                            snapshot.reported = Some(failure::reported(&error.message, code));
                        }

                        if suppress_add_dirs_runtime_rejection {
                            snapshot.failure =
                                Some(Failure::other(super::PINNED_ADD_DIRS_RUNTIME_REJECTION));
                        } else if suppress_model_runtime_rejection && snapshot.failure.is_none() {
                            snapshot.failure = Some(Failure {
                                message: super::PINNED_MODEL_RUNTIME_REJECTION.to_string(),
                                reason: AgentWrapperErrorReason::RejectedModel,
                            });
                        } else if suppress_transport_errors
                            && matches!(thread_ev, ThreadEvent::Error(_))
                        {
                            if let ThreadEvent::Error(err) = &thread_ev {
                                snapshot.last_transport_error_code = err.code.clone();
                                snapshot.last_transport_error_message = Some(err.message.clone());
                            }
                        }
                    }

                    if suppress_add_dirs_runtime_rejection
                        || suppress_model_runtime_rejection
                        || (suppress_transport_errors && matches!(thread_ev, ThreadEvent::Error(_)))
                    {
                        continue;
                    }

                    if let ThreadEvent::ItemCompleted(done) = &mut thread_ev {
                        if let ItemPayload::FileChange(edit) = &mut done.item.payload {
                            if let Some(log) = edits.take().filter(|_| forward) {
                                edits = log.complete(&done.thread_id, &mut edit.changes).await;
                            }
                        }
                    }

                    forward_backend_event(
                        &event_tx,
                        &mut forward,
                        Ok(super::CodexBackendEvent::Thread(Box::new(thread_ev))),
                    )
                    .await;
                }
                Err(err) => {
                    if let Ok(mut snapshot) = stream_state.lock() {
                        snapshot.saw_stream_error = true;
                    }

                    forward_backend_event(
                        &event_tx,
                        &mut forward,
                        Err(super::CodexBackendError::Exec(err)),
                    )
                    .await;
                }
            }
        }

        if let Some(tx) = events_done_tx.take() {
            let _ = tx.send(());
        }

        let tail = match tail_rx.take() {
            Some(rx) => rx.await.ok().flatten(),
            None => None,
        };

        if let Some(message) = tail {
            let event = super::CodexBackendEvent::TerminalError { message };
            forward_backend_event(&event_tx, &mut forward, Ok(event)).await;
        }
    });

    let events = Box::pin(ObservabilityEventStream {
        rx: event_rx,
        events_observability: events_observability.clone(),
    });

    let completion = Box::pin(async move {
        completion_rx
            .await
            .unwrap_or(Err(super::CodexBackendError::CompletionTaskDropped))
    });

    Ok(BackendSpawn {
        events,
        completion,
        events_observability,
    })
}
