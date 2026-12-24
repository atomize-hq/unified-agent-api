use super::*;

#[tokio::test]
async fn completion_sender_selects_cancelled_error_but_waits_for_backend_exit() {
    let adapter = std::sync::Arc::new(ToyAdapter { fail_spawn: false });
    let cancel = HarnessCancelSignal::new();

    let term_calls = std::sync::Arc::new(AtomicUsize::new(0));
    let request_termination: RequestTerminationHook = {
        let term_calls = term_calls.clone();
        std::sync::Arc::new(move || {
            term_calls.fetch_add(1, Ordering::SeqCst);
        })
    };

    let (backend_done_tx, backend_done_rx) = oneshot::channel::<()>();
    let completion: DynBackendCompletionFuture<_, _> = Box::pin(async move {
        backend_done_rx.await.expect("backend completion released");
        Ok::<ToyCompletion, ToyBackendError>(ToyCompletion)
    });

    let (completion_tx, mut completion_rx) =
        oneshot::channel::<Result<AgentWrapperCompletion, AgentWrapperError>>();

    let task = tokio::spawn(send_completion_with_cancel(
        adapter,
        completion,
        cancel.clone(),
        Some(request_termination),
        completion_tx,
    ));

    cancel.cancel();

    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    assert!(matches!(
        Pin::new(&mut completion_rx).poll(&mut cx),
        Poll::Pending
    ));

    let _ = backend_done_tx.send(());
    let outcome = completion_rx.await.expect("completion sent");
    assert!(
        matches!(
            outcome,
            Err(AgentWrapperError::Backend { ref message, .. }) if message == "cancelled"
        ),
        "completion must resolve to the pinned cancelled error"
    );
    assert_eq!(term_calls.load(Ordering::SeqCst), 1);

    task.await.expect("completion task completes");
}

#[tokio::test]
async fn completion_sender_preserves_backend_outcome_when_completion_wins() {
    let adapter = std::sync::Arc::new(ToyAdapter { fail_spawn: false });
    let cancel = HarnessCancelSignal::new();

    let term_calls = std::sync::Arc::new(AtomicUsize::new(0));
    let request_termination: RequestTerminationHook = {
        let term_calls = term_calls.clone();
        std::sync::Arc::new(move || {
            term_calls.fetch_add(1, Ordering::SeqCst);
        })
    };

    let completion: DynBackendCompletionFuture<_, _> =
        Box::pin(async move { Ok::<ToyCompletion, ToyBackendError>(ToyCompletion) });

    let (completion_tx, completion_rx) =
        oneshot::channel::<Result<AgentWrapperCompletion, AgentWrapperError>>();

    let task = tokio::spawn(send_completion_with_cancel(
        adapter,
        completion,
        cancel.clone(),
        Some(request_termination),
        completion_tx,
    ));

    let outcome = completion_rx.await.expect("completion sent");
    assert!(
        outcome.is_ok(),
        "backend completion should win when ready first"
    );

    cancel.cancel();
    assert_eq!(term_calls.load(Ordering::SeqCst), 0);

    task.await.expect("completion task completes");
}

/// Starts a run whose program is over but whose last output is still to come, with a caller that
/// already stopped listening.
fn run_with_late_output() -> (
    HarnessCancelSignal,
    oneshot::Sender<()>,
    oneshot::Receiver<Result<AgentWrapperCompletion, AgentWrapperError>>,
) {
    let adapter = std::sync::Arc::new(ToyAdapter { fail_spawn: false });
    let cancel = HarnessCancelSignal::new();
    let (finish_tx, finish_rx) = oneshot::channel::<()>();
    let events = super::support::ControlledEndStream::<ToyEvent, ToyBackendError> {
        first: None,
        finish_rx,
    };
    let (tx, _) = mpsc::channel::<AgentWrapperEvent>(1);
    let events_read = tokio::spawn(pump_backend_events_with_cancel(
        adapter.clone(),
        Box::pin(events),
        tx,
        cancel.clone(),
        None,
    ));
    let (completion_tx, completion_rx) = oneshot::channel();
    tokio::spawn(send_completion_with_custody(
        adapter,
        Box::pin(async { Ok(ToyCompletion) }),
        events_read,
        cancel.clone(),
        None,
        None,
        None,
        completion_tx,
    ));
    (cancel, finish_tx, completion_rx)
}

#[tokio::test]
async fn a_success_waits_until_all_output_was_read_though_nobody_listens() {
    let (_cancel, finish, mut completion) = run_with_late_output();
    let early = tokio::time::timeout(Duration::from_millis(100), &mut completion).await;
    assert!(early.is_err(), "the last line can still change the result");
    finish.send(()).unwrap();
    assert!(completion.await.unwrap().is_ok());
}

#[tokio::test]
async fn a_cancel_does_not_wait_for_output_that_never_ends() {
    let (cancel, _finish, completion) = run_with_late_output();
    tokio::time::sleep(Duration::from_millis(50)).await;
    cancel.cancel();
    let outcome = tokio::time::timeout(Duration::from_secs(5), completion).await;
    assert!(matches!(
        outcome.expect("the cancel ends the wait").unwrap(),
        Err(AgentWrapperError::Backend { ref message, .. }) if message == "cancelled"
    ));
}
