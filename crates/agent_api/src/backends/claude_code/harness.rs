use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use claude_code::ClaudeStreamJsonEvent as Event;
use futures_util::{stream, StreamExt};
use tokio::sync::{oneshot, OnceCell};

use super::{
    failure::Failure,
    launch_settings::LaunchSettings,
    mapping::{error_event, session_handle_facet, status_event, Mapper},
    outcome::Outcome,
    protection::{self, protect, Limit},
    util::{
        build_fresh_run_print_request, parse_bool, preflight_allow_flag_support,
        render_backend_error_message, resolve_claude_effective_working_dir, startup_failure_spawn,
    },
    ClaudeCodeBackendConfig, AGENT_KIND, CLAUDE_EXEC_POLICY_PREFIX, EXT_ADD_DIRS_V1,
    EXT_EXTERNAL_SANDBOX_V1, EXT_NON_INTERACTIVE, SESSION_HANDLE_ID_BOUND_BYTES,
    SESSION_HANDLE_OVERSIZE_WARNING, SUPPORTED_EXTENSION_KEYS_DEFAULT,
    SUPPORTED_EXTENSION_KEYS_EXTERNAL_SANDBOX_OPT_IN,
};
use crate::{
    backend_harness::{
        normalize_add_dirs_v1, BackendHarnessAdapter, BackendHarnessErrorPhase, BackendSpawn,
        DynBackendEventStream, NormalizedRequest,
    },
    AgentWrapperCompletion, AgentWrapperError, AgentWrapperErrorReason, AgentWrapperEvent,
    AgentWrapperEventKind, AgentWrapperKind, AgentWrapperRunRequest, AgentWrapperUsage,
};

use super::super::{
    run_options::{HostAllows, Protection, Warning},
    session_selectors::{
        parse_session_fork_v1, parse_session_resume_v1, validate_resume_fork_mutual_exclusion,
        SessionSelectorV1, EXT_SESSION_FORK_V1, EXT_SESSION_RESUME_V1,
    },
    tool_contents,
};

#[derive(Clone, Debug)]
pub(super) struct ClaudeHarnessAdapter {
    custody: claude_code::ClaudeProcessCustody,
    /// Outlives a cancelled startup future and is released only after all child/stdio owners settle.
    files: Arc<Mutex<Option<Arc<protection::RunFiles>>>>,
    config: ClaudeCodeBackendConfig,
    run_start_cwd: Option<PathBuf>,
    termination: Option<
        Arc<super::super::termination::TerminationState<claude_code::ClaudeTerminationHandle>>,
    >,
    handle_state: Arc<Mutex<ClaudeHandleFacetState>>,
    mapper: Arc<Mutex<Mapper>>,
    allow_flag_preflight: Arc<OnceCell<bool>>,
}

#[derive(Clone, Debug)]
pub(super) struct ClaudeExecPolicy {
    pub(super) external_sandbox: bool,
    pub(super) protection: Protection,
    pub(super) resume: Option<SessionSelectorV1>,
    pub(super) fork: Option<SessionSelectorV1>,
    pub(super) resolved_working_dir: Option<PathBuf>,
    pub(super) add_dirs: Vec<PathBuf>,
    pub(super) launch: LaunchSettings,
}

#[derive(Clone, Debug)]
pub(super) struct ClaudeBackendCompletion {
    pub(super) status: std::process::ExitStatus,
    pub(super) final_text: Option<String>,
    pub(super) usage: Option<AgentWrapperUsage>,
    pub(super) failure: Option<Failure>,
}

#[derive(Debug)]
pub(super) enum ClaudeBackendEvent {
    Warning(Warning),
    Stream(claude_code::ClaudeStreamJsonEvent),
    TerminalError { message: String },
}

#[derive(Debug, Default)]
struct ClaudeHandleFacetState {
    session_id: Option<String>,
    handle_facet_emitted: bool,
    oversize_warning_emitted: bool,
}

#[derive(Debug)]
pub(super) enum ClaudeBackendError {
    Spawn(claude_code::ClaudeCodeError),
    StreamParse(claude_code::ClaudeStreamJsonParseError),
    Completion(claude_code::ClaudeCodeError),
    ExternalSandboxPreflight {
        message: String,
    },
    /// Told before the run began.
    NotStarted {
        message: String,
    },
    NoSession(Failure),
}

fn lock<T>(shared: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn new_harness_adapter(
    config: ClaudeCodeBackendConfig,
    run_start_cwd: Option<PathBuf>,
    termination: Option<
        Arc<super::super::termination::TerminationState<claude_code::ClaudeTerminationHandle>>,
    >,
    allow_flag_preflight: Arc<OnceCell<bool>>,
) -> ClaudeHarnessAdapter {
    ClaudeHarnessAdapter {
        custody: claude_code::ClaudeProcessCustody::new(),
        files: Arc::new(Mutex::new(None)),
        config,
        run_start_cwd,
        termination,
        handle_state: Arc::new(Mutex::new(ClaudeHandleFacetState::default())),
        mapper: Arc::new(Mutex::new(Mapper::default())),
        allow_flag_preflight,
    }
}

#[cfg(test)]
pub(super) fn new_test_adapter(config: ClaudeCodeBackendConfig) -> ClaudeHarnessAdapter {
    new_harness_adapter(config, None, None, Arc::new(OnceCell::new()))
}

#[cfg(test)]
pub(super) fn new_test_adapter_with_run_start_cwd(
    config: ClaudeCodeBackendConfig,
    run_start_cwd: Option<PathBuf>,
) -> ClaudeHarnessAdapter {
    new_harness_adapter(config, run_start_cwd, None, Arc::new(OnceCell::new()))
}

/// Claude Code names every session by a UUID.
fn is_session_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

impl BackendHarnessAdapter for ClaudeHarnessAdapter {
    fn kind(&self) -> AgentWrapperKind {
        AgentWrapperKind(AGENT_KIND.to_string())
    }

    fn supported_extension_keys(&self) -> &'static [&'static str] {
        if self.config.allow_external_sandbox_exec {
            SUPPORTED_EXTENSION_KEYS_EXTERNAL_SANDBOX_OPT_IN
        } else {
            SUPPORTED_EXTENSION_KEYS_DEFAULT
        }
    }

    type Policy = ClaudeExecPolicy;

    fn validate_and_extract_policy(
        &self,
        request: &AgentWrapperRunRequest,
    ) -> Result<Self::Policy, AgentWrapperError> {
        // Nobody can answer a question during `claude --print`.
        let non_interactive = request.extensions.get(EXT_NON_INTERACTIVE);
        let non_interactive = non_interactive.map(|value| parse_bool(value, EXT_NON_INTERACTIVE));
        if !non_interactive.transpose()?.unwrap_or(true) {
            return Err(AgentWrapperError::InvalidRequest {
                message: format!(
                    "{EXT_NON_INTERACTIVE} must be true: a claude_code run cannot ask for approval"
                ),
            });
        }

        let contents = tool_contents::requested(request)?;
        lock(&self.mapper).contents = contents;

        let external_sandbox = request
            .extensions
            .get(EXT_EXTERNAL_SANDBOX_V1)
            .map(|value| parse_bool(value, EXT_EXTERNAL_SANDBOX_V1))
            .transpose()?
            .unwrap_or(false);

        let mut keys = request.extensions.keys();
        if external_sandbox && keys.any(|key| key.starts_with(CLAUDE_EXEC_POLICY_PREFIX)) {
            return Err(AgentWrapperError::InvalidRequest {
                message: format!(
                    "{EXT_EXTERNAL_SANDBOX_V1}=true must not be combined with backend.claude_code.exec.* keys"
                ),
            });
        }
        let host_allows = HostAllows {
            full_access: self.config.allow_external_sandbox_exec,
            approval_hooks: self.config.allow_approval_hooks,
        };
        let protection = Protection::requested(request, host_allows, &[])?;

        let resume = request
            .extensions
            .get(EXT_SESSION_RESUME_V1)
            .map(parse_session_resume_v1)
            .transpose()?;

        let fork = request
            .extensions
            .get(EXT_SESSION_FORK_V1)
            .map(parse_session_fork_v1)
            .transpose()?;

        let resolved_working_dir = resolve_claude_effective_working_dir(
            &self.config,
            self.run_start_cwd.as_deref(),
            request.working_dir.as_deref(),
        )?;

        validate_resume_fork_mutual_exclusion(&request.extensions)?;

        let add_dirs = match request.extensions.get(EXT_ADD_DIRS_V1) {
            Some(raw) => normalize_add_dirs_v1(Some(raw), resolved_working_dir.as_deref())?,
            None => Vec::new(),
        };

        Ok(ClaudeExecPolicy {
            external_sandbox,
            protection,
            resume,
            fork,
            resolved_working_dir,
            add_dirs,
            launch: LaunchSettings::requested(request, protection.approval_hooks)?,
        })
    }

    type BackendEvent = ClaudeBackendEvent;
    type BackendCompletion = ClaudeBackendCompletion;
    type BackendError = ClaudeBackendError;

    fn attempt_custody(
        &self,
        _req: &NormalizedRequest<Self::Policy>,
    ) -> Option<crate::backend_harness::BackendAttemptCustody> {
        let cancel = self.custody.clone();
        let settle = self.custody.clone();
        let observed = self.custody.clone();
        let admission_observed = self.custody.clone();
        let files = self.files.clone();
        Some(crate::backend_harness::BackendAttemptCustody {
            observe_closed_before_any_spawn: Some(Arc::new(move || {
                admission_observed.observed_closed_before_any_spawn()
            })),
            request_termination: Arc::new(move || cancel.request_termination()),
            observe_processes: Some(Arc::new(move || {
                observed
                    .observed_process_terminations()
                    .into_iter()
                    .map(|value| crate::AgentWrapperProcessTerminationObservation {
                        process_id: value.process_id,
                        status: value.status,
                        recovery_status: value.recovery_status,
                    })
                    .collect()
            })),
            settle: Arc::new(move || {
                let settle = settle.clone();
                let files = files.clone();
                Box::pin(async move {
                    let settled = settle
                        .settle()
                        .await
                        .map_err(|_| AgentWrapperError::Backend {
                            message: "claude process settlement failed".to_string(),
                            reason: crate::AgentWrapperErrorReason::Other,
                        });
                    // A CLI process can create mount points until it and its pipes are gone.
                    lock(&files).take();
                    settled
                })
            }),
        })
    }

    fn spawn(
        &self,
        req: NormalizedRequest<Self::Policy>,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        BackendSpawn<
                            Self::BackendEvent,
                            Self::BackendCompletion,
                            Self::BackendError,
                        >,
                        Self::BackendError,
                    >,
                > + Send
                + 'static,
        >,
    > {
        let config = self.config.clone();
        let custody = self.custody.clone();
        let files = self.files.clone();
        let termination = self.termination.clone();
        let allow_flag_preflight = Arc::clone(&self.allow_flag_preflight);
        let NormalizedRequest {
            prompt,
            model_id,
            working_dir: _raw_working_dir,
            effective_timeout,
            env,
            policy,
            ..
        } = req;
        let ClaudeExecPolicy {
            external_sandbox,
            protection,
            resume,
            fork,
            resolved_working_dir,
            add_dirs,
            launch,
        } = policy;
        let started_at = Instant::now();
        Box::pin(async move {
            let mut builder = claude_code::ClaudeClient::builder();
            if let Some(binary) = config.binary.as_ref() {
                builder = builder.binary(binary.clone());
            }
            if let Some(claude_home) = config.claude_home.as_ref() {
                builder = builder.claude_home(claude_home.clone());
            }

            if let Some(dir) = &resolved_working_dir {
                builder = builder.working_dir(dir.clone());
            }

            let timeout = effective_timeout.filter(|limit| !limit.is_zero());
            builder = builder.timeout(timeout);

            for (k, v) in &env {
                builder = builder.env(k.clone(), v.clone());
            }
            if let Some((name, value)) = launch.env() {
                builder = builder.env(name, value);
            }

            let limit = Limit {
                started_at,
                limit: timeout,
            };
            // Snapshot before the first helper or CLI query, and retain cleanup beyond startup cancellation.
            let client = limit.client(&builder).map_err(ClaudeBackendError::Spawn)?;
            let run_files = protection::RunFiles::new(
                resolved_working_dir.as_deref(),
                client.home_dir().as_deref(),
            )
            .map_err(protection::no_files)?;
            let run_files = Arc::new(run_files);
            *lock(&files) = Some(run_files.clone());
            let selector = resume.or(fork.clone());
            if let Some(selector) = &selector {
                let there = match selector {
                    // Claude Code takes other words for the title of a session, or for an option.
                    SessionSelectorV1::Id { id } => is_session_id(id),
                    // It would start a new session without a word.
                    SessionSelectorV1::Last => {
                        let client = limit.client(&builder).map_err(ClaudeBackendError::Spawn)?;
                        client.has_session_to_continue()
                    }
                };
                if !there {
                    return Err(ClaudeBackendError::NoSession(Failure::no_session(selector)));
                }
            }
            let mut warnings = Vec::new();
            if external_sandbox {
                warnings.push(Warning::ExternalSandbox);
            }
            if protection.approval_hooks {
                warnings.push(Warning::ApprovalHooks);
            }

            let mut allow_dangerously_skip_permissions = false;
            if external_sandbox {
                let client = limit.client(&builder).map_err(ClaudeBackendError::Spawn)?;
                allow_dangerously_skip_permissions =
                    match preflight_allow_flag_support(allow_flag_preflight.as_ref(), || {
                        client.help_with_custody(&custody)
                    })
                    .await
                    {
                        Ok(supported) => supported,
                        Err(message) => {
                            return Ok(startup_failure_spawn(
                                ClaudeBackendError::ExternalSandboxPreflight { message },
                                &warnings,
                            ));
                        }
                    };
            }

            let mut print_req = build_fresh_run_print_request(
                prompt,
                external_sandbox,
                allow_dangerously_skip_permissions,
                &add_dirs,
            );

            if let Some(model_id) = model_id {
                print_req = print_req.model(model_id);
            }
            let run = protection::Run {
                protection,
                external_sandbox,
                launch: &launch,
                working_dir: resolved_working_dir.as_deref(),
                add_dirs,
            };
            let protected = protect(
                run,
                &mut builder,
                limit,
                &custody,
                print_req,
                &mut warnings,
                &run_files,
            )
            .await;
            let mut print_req = match protected {
                Ok(protected) => protected,
                Err(err) if !warnings.is_empty() => {
                    return Ok(startup_failure_spawn(err, &warnings));
                }
                Err(err) => return Err(err),
            };
            // One limit covers the questions and the run.
            let client = limit.client(&builder).map_err(ClaudeBackendError::Spawn)?;

            print_req = print_req.fork_session(fork.is_some());
            match &selector {
                None => {}
                Some(SessionSelectorV1::Id { id }) => {
                    print_req = print_req.resume_value(id.clone());
                }
                Some(SessionSelectorV1::Last) => {
                    print_req = print_req.continue_session(true);
                }
            }

            let handle = match client
                .print_stream_json_control_with_custody(print_req, &custody)
                .await
            {
                Ok(handle) => handle,
                Err(err) if !warnings.is_empty() => {
                    let err = ClaudeBackendError::Spawn(limit.error(err));
                    return Ok(startup_failure_spawn(err, &warnings));
                }
                Err(err) => return Err(ClaudeBackendError::Spawn(limit.error(err))),
            };

            // This is the last CLI launch. Seal admission and clean up when its child/stdio owners
            // settle, independently of buffered events and the completion future that waits for them.
            let cleanup = custody.clone();
            tokio::spawn(async move {
                let _ = cleanup.settle().await;
                lock(&files).take();
            });

            if let Some(state) = termination.as_ref() {
                state.set_handle(handle.termination.clone());
            }

            let outcome = Arc::new(Mutex::new(Outcome::new(selector)));
            let (read_tx, read_rx) = oneshot::channel::<()>();
            let (failed_tx, failed_rx) = oneshot::channel::<String>();

            let reader = Arc::clone(&outcome);
            let events = handle.events.map(move |event| match event {
                Ok(event) => {
                    lock(&reader).read(&event);
                    Ok(ClaudeBackendEvent::Stream(event))
                }
                Err(err) => {
                    lock(&reader).has_result = true;
                    Err(ClaudeBackendError::StreamParse(err))
                }
            });
            // Why the run failed is known only once the program has ended. It is the last event.
            let last = stream::once(async move {
                let _ = read_tx.send(());
                let message = failed_rx.await.ok()?;
                Some(Ok(ClaudeBackendEvent::TerminalError { message }))
            });
            let events: DynBackendEventStream<ClaudeBackendEvent, ClaudeBackendError> =
                Box::pin(events.chain(last.filter_map(std::future::ready)));

            let warnings = warnings
                .into_iter()
                .map(ClaudeBackendEvent::Warning)
                .map(Ok);
            let events = Box::pin(stream::iter(warnings.collect::<Vec<_>>()).chain(events));

            let completion = Box::pin(async move {
                let _ = read_rx.await;
                let status = handle.completion.await;
                let status =
                    status.map_err(|err| ClaudeBackendError::Completion(limit.error(err)))?;
                let outcome = lock(&outcome);
                let failure = match &outcome.failure {
                    // Whatever it had said, it did not end by itself.
                    _ if Failure::crashed(&status) => Some(Failure::of_exit(&status)),
                    Some(failure) => Some(failure.clone()),
                    None if !status.success() => Some(Failure::of_exit(&status)),
                    None => (!outcome.has_result).then(Failure::no_result),
                };
                if let Some(failure) = &failure {
                    let _ = failed_tx.send(failure.message.clone());
                }
                Ok(ClaudeBackendCompletion {
                    status,
                    final_text: outcome.final_text(),
                    usage: outcome.usage,
                    failure,
                })
            });

            Ok(BackendSpawn {
                events,
                completion,
                events_observability: None,
            })
        })
    }

    fn map_event(&self, event: Self::BackendEvent) -> Vec<AgentWrapperEvent> {
        let event = match event {
            ClaudeBackendEvent::Warning(warning) => {
                return vec![status_event(Some(warning.text().to_string()))];
            }
            ClaudeBackendEvent::Stream(event) => event,
            ClaudeBackendEvent::TerminalError { message } => {
                return vec![error_event(message)];
            }
        };

        let mut emit_oversize_warning = false;

        // A result names a session too, but one that never began has no init.
        let is_result = matches!(
            event,
            Event::ResultSuccess { .. } | Event::ResultError { .. }
        );
        if let Ok(mut state) = self.handle_state.lock() {
            if state.session_id.is_none() && !is_result {
                if let Some(session_id) = event.session_id() {
                    let session_id = session_id.trim();
                    if !session_id.is_empty() {
                        if session_id.len() <= SESSION_HANDLE_ID_BOUND_BYTES {
                            state.session_id = Some(session_id.to_string());
                        } else if !state.oversize_warning_emitted {
                            state.oversize_warning_emitted = true;
                            emit_oversize_warning = true;
                        }
                    }
                }
            }
        }

        let mut mapped = lock(&self.mapper).map(&event);

        let emit_handle_facet: Option<String> =
            self.handle_state.lock().ok().and_then(|mut state| {
                if state.handle_facet_emitted {
                    return None;
                }
                let session_id = state.session_id.clone()?;
                state.handle_facet_emitted = true;
                Some(session_id)
            });

        if let Some(session_id) = emit_handle_facet.as_deref() {
            let mut attached = false;
            for event in &mut mapped {
                if event.kind == AgentWrapperEventKind::Status && event.data.is_none() {
                    event.data = Some(session_handle_facet(session_id));
                    attached = true;
                    break;
                }
            }

            if !attached {
                let mut event = status_event(None);
                event.data = Some(session_handle_facet(session_id));
                mapped.push(event);
            }
        }

        if emit_oversize_warning {
            mapped.push(status_event(Some(
                SESSION_HANDLE_OVERSIZE_WARNING.to_string(),
            )));
        }

        mapped
    }

    fn map_completion(
        &self,
        completion: Self::BackendCompletion,
    ) -> Result<AgentWrapperCompletion, AgentWrapperError> {
        if let Some(Failure { message, reason }) = completion.failure {
            return Err(AgentWrapperError::Backend { message, reason });
        }

        let handle_facet = self
            .handle_state
            .lock()
            .ok()
            .and_then(|state| state.session_id.clone())
            .map(|session_id| session_handle_facet(&session_id));

        Ok(AgentWrapperCompletion {
            status: completion.status,
            final_text: crate::bounds::enforce_final_text_bound(completion.final_text),
            data: handle_facet,
            usage: completion.usage,
            lost_events: 0,
        })
    }

    fn error_reason(&self, err: &Self::BackendError) -> AgentWrapperErrorReason {
        super::failure::reason(err)
    }

    fn redact_error(&self, phase: BackendHarnessErrorPhase, err: &Self::BackendError) -> String {
        match (phase, err) {
            (BackendHarnessErrorPhase::Stream, ClaudeBackendError::StreamParse(err)) => {
                err.message.clone()
            }
            _ => render_backend_error_message(err),
        }
    }
}

#[cfg(test)]
#[path = "tests/run_files.rs"]
mod run_files_tests;
