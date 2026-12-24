//! DEF-01/AS-2 and DEF-02/AS-3: one owner and deadline, including startup.
use std::{path::PathBuf, time::Duration};

use tokio::sync::mpsc;

use super::super::{
    CodexApprovalPolicy, CodexBackendCompletion, CodexBackendError, CodexBackendEvent,
    CodexSandboxMode, SessionSelectorV1,
};
use super::{effective_approval_policy, install_thread_id, map_sandbox_mode, ForkFlowRequest};
use codex::mcp::{ClientInfo, CodexAppServer, McpError};

/// How long a started turn may take to be accepted. Everything before it has `super::SETUP_LIMIT`.
const ACCEPTANCE_LIMIT: Duration = Duration::from_secs(3);

pub(super) async fn run(
    req: ForkFlowRequest,
    cwd: PathBuf,
    mut cancel: mpsc::UnboundedReceiver<()>,
    events: &mpsc::Sender<CodexBackendEvent>,
) -> Result<CodexBackendCompletion, CodexBackendError> {
    let timeout = req.effective_timeout.filter(|duration| !duration.is_zero());
    // Captured by the adapter before the public harness returns a handle. Time spent
    // waiting for this owned task to be polled is part of the same budget.
    let deadline = timeout.and_then(|duration| req.started_at.checked_add(duration));
    let expired = async {
        match deadline {
            Some(deadline) => tokio::time::sleep_until(deadline).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(expired);
    let cancelled = || CodexBackendError::AppServer(McpError::Cancelled);
    let timed_out = || CodexBackendError::Timeout {
        timeout: timeout.unwrap_or_default(),
    };
    let startup = async {
        let config = super::app_server_config(&req.config, &req.env, &cwd)?;
        let mut overrides = req.launch.overrides(&cwd);
        let sandbox = map_sandbox_mode(if req.external_sandbox {
            &CodexSandboxMode::DangerFullAccess
        } else {
            &req.sandbox_mode
        });
        overrides.insert("sandbox_mode".into(), sandbox.into());
        CodexAppServer::spawn_with_interactions_and_custody(config, overrides, req.custody.clone())
            .await
            .map_err(CodexBackendError::AppServer)
    };
    // The spawn future has no suspension after the child is created. Cancelling a
    // busy-executable retry has no child; otherwise we retain the returned owner.
    let (server, messages) = tokio::select! {
        biased;
        Some(()) = cancel.recv() => return Err(cancelled()),
        _ = &mut expired => return Err(timed_out()),
        server = startup => server?,
    };
    let mut ready = false;
    let mut thread_id = None;
    let mut active_turn = None;
    let (scope_tx, scope_rx) = mpsc::unbounded_channel();
    let mut output = super::broker::Output::new(events.clone());
    let outcome = {
        let execution = async {
            server
                .initialize(
                    ClientInfo {
                        name: "agent_api".into(),
                        version: env!("CARGO_PKG_VERSION").into(),
                    },
                    serde_json::json!({"experimentalApi":true}),
                )
                .await
                .map_err(CodexBackendError::AppServer)?;
            ready = true;
            let source = match req.selector {
                Some(SessionSelectorV1::Id { id }) => Some(id),
                Some(SessionSelectorV1::Last) => Some(
                    super::select_last(&server, &cwd)
                        .await
                        .map_err(CodexBackendError::AppServer)?
                        .ok_or(CodexBackendError::ForkSelectionEmpty)?,
                ),
                None => None,
            };
            let (approval, sandbox) = if req.external_sandbox {
                (
                    Some(CodexApprovalPolicy::Never),
                    CodexSandboxMode::DangerFullAccess,
                )
            } else {
                (req.approval_policy, req.sandbox_mode)
            };
            let approval = effective_approval_policy(req.non_interactive, approval.as_ref());
            // A fork without extra folders keeps those of the session it comes from.
            // Codex takes a missing policy from whether the project is trusted, and this backend says so.
            // A resumed or forked session keeps its own policy.
            let hides_trust =
                approval.is_none() && source.is_none() && !req.launch.trusts_project();
            let native = if req.is_fork && req.add_dirs.is_empty() {
                None
            } else {
                Some(super::native_config::read(&server, &cwd, hides_trust).await?)
            };
            let roots = native
                .as_ref()
                .map(|native| native.workspace_roots(&cwd, &req.add_dirs))
                .transpose()?;
            let approval = match &native {
                Some(native) if hides_trust => native.default_approval(&cwd),
                _ => approval,
            };
            // The host's own model is for new and resumed sessions. A fork gets one only from the
            // request, and otherwise Codex takes it from the settings, not from the session.
            let model = match req.model_id {
                None if !req.is_fork => req.config.model,
                asked => asked,
            }
            .filter(|model| !model.trim().is_empty());
            // It beats what the server was started with, so the caller's settings would be lost.
            let settings = std::collections::BTreeMap::new();
            let asked = source.clone();
            let call = if req.is_fork {
                server
                    .thread_fork_v2(codex::mcp::ThreadForkParamsV2 {
                        thread_id: source.expect("fork source"),
                        cwd: Some(cwd.clone()),
                        model: model.clone(),
                        approval_policy: approval.clone(),
                        sandbox: Some(map_sandbox_mode(&sandbox).into()),
                        config: settings,
                        persist_extended_history: Some(true),
                        runtime_workspace_roots: roots,
                    })
                    .await
            } else if let Some(source) = source {
                server
                    .thread_resume_v2(codex::mcp::ThreadResumeParamsV2 {
                        thread_id: source,
                        cwd: Some(cwd.clone()),
                        model: model.clone(),
                        approval_policy: approval.clone(),
                        sandbox: Some(map_sandbox_mode(&sandbox).into()),
                        config: settings,
                        persist_extended_history: None,
                        runtime_workspace_roots: roots,
                    })
                    .await
            } else {
                server
                    .thread_start_v2(codex::mcp::ThreadStartParamsV2 {
                        cwd: Some(cwd.clone()),
                        model: model.clone(),
                        approval_policy: approval.clone(),
                        sandbox: Some(map_sandbox_mode(&sandbox).into()),
                        config: settings,
                        persist_extended_history: None,
                        runtime_workspace_roots: roots,
                    })
                    .await
            }
            .map_err(CodexBackendError::AppServer)?;
            let response = reply(call, super::SETUP_LIMIT)
                .await
                .map_err(|err| native_policy_error(err, &approval))
                .map_err(|err| match err {
                    CodexBackendError::AppServer(McpError::Rpc { ref message, .. })
                        if super::super::is_not_found_signal(message) =>
                    {
                        CodexBackendError::ForkSessionNotFound
                    }
                    other => other,
                })?;
            let selected = response
                .get("thread")
                .and_then(|thread| thread.get("id"))
                .and_then(serde_json::Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| {
                    CodexBackendError::AppServer(McpError::Server("invalid thread identity".into()))
                })?
                .to_string();
            // A fork is a new session and a resume is the one asked for. Anything else is not this run,
            // so nothing is remembered, reported or sent for it.
            if let Some(asked) = asked {
                match (req.is_fork, super::same_thread(&asked, &selected)) {
                    (true, true) => {
                        return Err(CodexBackendError::AppServer(McpError::Server(
                            "thread/fork did not return a distinct child".into(),
                        )));
                    }
                    (false, false) => return Err(CodexBackendError::ResumedOtherSession),
                    _ => {}
                }
            }
            // Reported at once: the turn may be refused, and Codex may say nothing more. The run
            // sends nothing before this, so there is room.
            install_thread_id(&req.handle_state, &selected);
            let _ = events.try_send(CodexBackendEvent::SessionIdentified(selected.clone()));
            if req.is_fork && selected.len() > super::super::SESSION_HANDLE_ID_BOUND_BYTES {
                return Err(CodexBackendError::AppServer(McpError::Server(
                    "thread/fork returned an oversized child identity".into(),
                )));
            }
            thread_id = Some(selected.clone());
            let _ = scope_tx.send(super::broker::Scope::Thread(selected.clone()));
            let call = server
                .turn_start_v3(codex::mcp::TurnStartParamsV3 {
                    thread_id: selected,
                    input: vec![codex::mcp::UserInputV2::text(req.prompt)],
                    approval_policy: approval.clone(),
                    cwd: Some(cwd),
                    model,
                    effort: req.launch.effort,
                    ..Default::default()
                })
                .await
                .map_err(CodexBackendError::AppServer)?;
            let accepted = reply(call, ACCEPTANCE_LIMIT)
                .await
                .map_err(|err| native_policy_error(err, &approval))?;
            let turn = accepted.get("turn").ok_or_else(|| {
                CodexBackendError::AppServer(McpError::Server("invalid turn lifecycle".into()))
            })?;
            let id = turn
                .get("id")
                .and_then(serde_json::Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| {
                    CodexBackendError::AppServer(McpError::Server("invalid turn lifecycle".into()))
                })?
                .to_string();
            if turn
                .get("items")
                .and_then(serde_json::Value::as_array)
                .is_none()
                || !matches!(
                    turn.get("status").and_then(serde_json::Value::as_str),
                    Some("inProgress" | "completed" | "failed" | "interrupted")
                )
            {
                return Err(CodexBackendError::AppServer(McpError::Server(
                    "invalid turn lifecycle".into(),
                )));
            }
            active_turn = Some(id.clone());
            let _ = scope_tx.send(super::broker::Scope::Turn(id));
            std::future::pending::<Result<super::broker::Finished, CodexBackendError>>().await
        };
        let handler = if req.non_interactive {
            None
        } else {
            req.interaction_handler
        };
        let ending = messages.ending();
        let interactions = super::broker::run(messages, scope_rx, handler, &mut output);
        tokio::pin!(execution, interactions);
        tokio::select! {
            biased;
            Some(())=cancel.recv()=>Err(cancelled()),
            _=&mut expired=>Err(timed_out()),
            // A call only finds the connection closed. Why it is comes with the messages.
            result=&mut execution=>result.map_err(|error| match (error, ending.error()) {
                (CodexBackendError::AppServer(McpError::ChannelClosed),Some(why))=>super::broker::ended(why),
                (error,_)=>error,
            }),
            result=&mut interactions=>result,
        }
    };
    let outcome = outcome.map_err(|error| super::during_start(error, ready));
    if outcome.is_err() {
        if let (Some(thread_id), Some(turn_id)) = (thread_id.as_deref(), active_turn.as_deref()) {
            super::turn::interrupt(&server, thread_id, turn_id).await;
        }
    }
    // Even cancellation during initialize/list/fork reaches explicit EOF + wait.
    // This retained process owner outlives the cancelled RPC future.
    let status = server.shutdown_and_wait().await;
    output.flush().await;
    let finished = match outcome {
        Ok(finished) => finished,
        Err(error) => return Err(super::with_cleanup_error(error, status.map(|_| ()))),
    };
    let status = status.map_err(CodexBackendError::AppServer)?;
    if !status.success() {
        return Err(CodexBackendError::AppServer(McpError::Server(
            super::super::failure::EXIT_FAILED.into(),
        )));
    }
    Ok(CodexBackendCompletion {
        status,
        final_text: finished.final_text,
        usage: finished.usage,
        failure: None,
    })
}

pub(super) async fn reply(
    mut call: codex::mcp::AppCallHandle,
    limit: Duration,
) -> Result<serde_json::Value, CodexBackendError> {
    tokio::time::timeout(limit, &mut call.response)
        .await
        .map_err(|_| CodexBackendError::AppServer(McpError::Timeout(limit)))?
        .map_err(|_| CodexBackendError::AppServer(McpError::ChannelClosed))?
        .map_err(CodexBackendError::AppServer)
}

fn native_policy_error(
    error: CodexBackendError,
    approval: &Option<serde_json::Value>,
) -> CodexBackendError {
    if approval.as_ref().and_then(serde_json::Value::as_str) == Some("on-failure") {
        if let CodexBackendError::AppServer(McpError::Rpc { message, .. }) = &error {
            if message.contains("unknown variant") {
                return CodexBackendError::AppServer(McpError::Server(
                    "native approval policy unsupported".into(),
                ));
            }
        }
    }
    error
}
