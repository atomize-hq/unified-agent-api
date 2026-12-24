//! Which processes one attempt owns, and how the harness stops, waits for and reports them.
use std::sync::Arc;

use crate::{
    backend_harness::BackendAttemptCustody, AgentWrapperError,
    AgentWrapperProcessTerminationObservation,
};

fn observation(
    value: codex::ProcessTerminationObservation,
) -> AgentWrapperProcessTerminationObservation {
    AgentWrapperProcessTerminationObservation {
        process_id: value.process_id,
        status: value.status,
        recovery_status: value.recovery_status,
    }
}

pub(super) fn exec(custody: &codex::ExecProcessCustody) -> BackendAttemptCustody {
    let (cancel, settle, observed, admission) = (
        custody.clone(),
        custody.clone(),
        custody.clone(),
        custody.clone(),
    );
    BackendAttemptCustody {
        observe_closed_before_any_spawn: Some(Arc::new(move || {
            admission.observed_closed_before_any_spawn()
        })),
        request_termination: Arc::new(move || cancel.request_termination()),
        observe_processes: Some(Arc::new(move || {
            let ended = observed.observed_process_terminations();
            ended.into_iter().map(observation).collect()
        })),
        settle: Arc::new(move || {
            let settle = settle.clone();
            Box::pin(async move {
                settle
                    .settle()
                    .await
                    .map_err(|_| AgentWrapperError::Backend {
                        message: "codex process settlement failed".to_string(),
                        reason: crate::AgentWrapperErrorReason::Other,
                    })
            })
        }),
    }
}

/// `stop` ends the app server: an owner with a running turn interrupts it before closing stdin.
pub(super) fn app_server(
    custody: &codex::mcp::McpProcessCustody,
    stop: impl Fn() + Send + Sync + 'static,
) -> BackendAttemptCustody {
    let (settle, observed, admission) = (custody.clone(), custody.clone(), custody.clone());
    BackendAttemptCustody {
        observe_closed_before_any_spawn: Some(Arc::new(move || {
            admission.observed_closed_before_any_spawn()
        })),
        request_termination: Arc::new(stop),
        observe_processes: Some(Arc::new(move || {
            let ended = observed.observed_process_terminations();
            ended.into_iter().map(observation).collect()
        })),
        settle: Arc::new(move || {
            let settle = settle.clone();
            Box::pin(async move {
                settle
                    .settle()
                    .await
                    .map_err(|_| AgentWrapperError::Backend {
                        message: "codex MCP process settlement failed".to_string(),
                        reason: crate::AgentWrapperErrorReason::Other,
                    })
            })
        }),
    }
}

/// One attempt that starts processes in two places: `first` lists the sessions, `then` runs.
/// Both are stopped, waited for and reported; a failure in either fails the settlement.
pub(super) fn joined(
    first: BackendAttemptCustody,
    then: BackendAttemptCustody,
) -> BackendAttemptCustody {
    let stop = (first.request_termination, then.request_termination);
    let settle = (first.settle, then.settle);
    let observed = (first.observe_processes, then.observe_processes);
    let admission = (
        first.observe_closed_before_any_spawn,
        then.observe_closed_before_any_spawn,
    );
    BackendAttemptCustody {
        request_termination: Arc::new(move || {
            (stop.0)();
            (stop.1)();
        }),
        settle: Arc::new(move || {
            let both = ((settle.0)(), (settle.1)());
            Box::pin(async move {
                // Neither starts anything more by now, so waiting in turn hides no failure.
                let first = both.0.await;
                first.and(both.1.await)
            })
        }),
        observe_processes: observed.0.zip(observed.1).map(|(first, then)| {
            Arc::new(move || first().into_iter().chain(then()).collect()) as Arc<_>
        }),
        observe_closed_before_any_spawn: admission
            .0
            .zip(admission.1)
            .map(|(first, then)| Arc::new(move || first() && then()) as Arc<_>),
    }
}
