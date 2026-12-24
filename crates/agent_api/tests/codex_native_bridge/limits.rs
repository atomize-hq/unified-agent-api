//! Where a managed run stops: its time limit, its published sizes, a failed start, and the exit of
//! its program. Every kind of session is held to the same limits.
use super::*;

const TIMEOUT: &str = "codex backend error: timeout (details redacted when unsafe)";

/// A failure is named once in the events too, in the same words.
async fn finish(backend: CodexBackend, request: AgentWrapperRunRequest) -> Result<(), String> {
    let run = backend.run(request).await.unwrap();
    let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
    let mut errors = events
        .into_iter()
        .filter(|event| event.kind == AgentWrapperEventKind::Error);
    let (error, more) = (errors.next(), errors.next());
    assert!(more.is_none(), "{more:?}");
    match completion {
        Ok(completion) => {
            assert!(completion.status.success() && error.is_none());
            Ok(())
        }
        Err(AgentWrapperError::Backend { message, .. }) => {
            assert_eq!(error.unwrap().message.as_ref(), Some(&message));
            Err(message)
        }
        Err(other) => panic!("unexpected error class: {other:?}"),
    }
}

#[tokio::test]
async fn the_configured_time_limit_applies_unless_the_request_names_its_own() {
    for begin in Begin::ALL {
        let mut limited = config(begin, "");
        limited.default_timeout = Some(Duration::from_millis(400));
        limited.env.extend([
            ("NATIVE_SLOW_METHOD".into(), "turn/start".into()),
            ("NATIVE_SLOW_MS".into(), "1500".into()),
        ]);
        let mut unnamed = request(begin);
        unnamed.timeout = None;
        let ended = finish(CodexBackend::new(limited), unnamed).await;
        assert_eq!(ended, Err(TIMEOUT.into()), "{begin:?}");

        for own in [Duration::from_secs(5), Duration::ZERO] {
            let mut limited = config(begin, "");
            limited.default_timeout = Some(Duration::from_millis(1));
            let mut named = request(begin);
            named.timeout = Some(own);
            let ended = finish(CodexBackend::new(limited), named).await;
            assert_eq!(ended, Ok(()), "{begin:?} {own:?}");
        }
    }
}

#[tokio::test]
async fn a_fork_never_sends_the_configured_model() {
    for begin in [Begin::ForkLast, Begin::ForkId] {
        let mut config = config(begin, "");
        config.model = Some("gpt-5-backend".into());
        config.env.insert("NATIVE_NO_MODEL".into(), "1".into());
        let ended = finish(CodexBackend::new(config), request(begin)).await;
        assert_eq!(ended, Ok(()), "{begin:?}");
    }
}

/// Native answering a fork with its source would continue the session the caller asked to keep.
#[tokio::test]
async fn a_fork_that_returns_its_source_starts_no_turn() {
    for begin in [Begin::ForkLast, Begin::ForkId] {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("methods");
        let mut config = config(begin, "");
        config.env.extend([
            ("NATIVE_CHILD".into(), begin.source().into()),
            ("NATIVE_METHOD_LOG".into(), log.display().to_string()),
        ]);
        let ended = finish(CodexBackend::new(config), request(begin)).await;
        assert_eq!(ended, Err("codex app-server rpc error".into()), "{begin:?}");
        let methods = std::fs::read_to_string(log).unwrap();
        assert!(methods.contains("thread/fork"), "{methods}");
        assert!(!methods.contains("turn/start"), "{begin:?}: {methods}");
    }
}

/// A program that cannot start, an answer without a session and a refused session are failures, each
/// reported without native's own words, and none is mistaken for a time limit or a missing session.
#[tokio::test]
async fn a_failed_start_is_reported_as_one_and_discloses_nothing() {
    let dir = tempfile::tempdir().unwrap();
    for begin in Begin::EACH_OPERATION {
        let mut absent = config(begin, "");
        absent.binary = Some(dir.path().join("absent"));
        for (what, config, expected) in [
            ("absent", absent, "codex app-server rpc error"),
            (
                "malformed",
                config(begin, "malformed_thread"),
                "codex app-server rpc error",
            ),
            (
                "refused",
                config(begin, "thread_fail"),
                "codex app-server rpc error",
            ),
        ] {
            let ended = finish(CodexBackend::new(config), request(begin)).await;
            assert_eq!(ended, Err(expected.into()), "{begin:?} {what}");
        }
    }
}

#[tokio::test]
async fn oversized_native_output_is_cut_at_the_published_limits() {
    for begin in Begin::EACH_OPERATION {
        let run = backend(begin, "oversized")
            .run(request(begin))
            .await
            .unwrap();
        let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
        let text: Vec<_> = events.iter().filter_map(|e| e.text.as_deref()).collect();
        // Text is split, never lost, and never inside a character.
        assert!(text.len() > 1 && text.iter().all(|t| t.len() <= 65_536));
        assert_eq!(text.concat(), "é".repeat(70_000), "{begin:?}");
        let tool = events
            .iter()
            .find(|e| e.kind == AgentWrapperEventKind::ToolCall)
            .expect("the oversized tool event is still reported");
        assert_eq!(
            tool.data,
            Some(json!({"dropped":{"reason":"oversize"}})),
            "{begin:?}"
        );
        for event in &events {
            assert!(event.message.as_ref().map_or(true, |m| m.len() <= 4_096));
            let data = event.data.as_ref().map(|d| d.to_string().len());
            assert!(data.map_or(true, |length| length <= 65_536));
        }
        // Native's own message is never passed on, only that it tries again.
        let notices: Vec<_> = events.iter().filter_map(|e| e.message.as_deref()).collect();
        let retry = "codex app-server retrying after error (details redacted)";
        assert_eq!(notices, [retry], "{begin:?}");
        assert!(!format!("{events:?}").contains("SECRET"), "{begin:?}");
        let answer = completion.unwrap().final_text.unwrap();
        assert!(answer.len() <= 65_536 && answer.ends_with("(truncated)"));
    }
}

/// Nobody reads the events, so a fixed number is kept and the program waits. The time limit still ends
/// it, before anybody reads.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn unread_output_is_kept_up_to_a_fixed_number_of_events() {
    for begin in Begin::EACH_OPERATION {
        let dir = tempfile::tempdir().unwrap();
        let pid = dir.path().join("pid");
        let mut config = config(begin, "file_output_overflow");
        config
            .env
            .insert("NATIVE_SPAWN_MARKER".into(), pid.display().to_string());
        let mut limited = request(begin);
        limited.timeout = Some(Duration::from_secs(1));
        let run = CodexBackend::new(config)
            .with_interaction_handler(|_| async {
                Ok(CodexInteractionReply::Result(
                    json!({"decision":"acceptForSession"}),
                ))
            })
            .run(limited)
            .await
            .unwrap();
        // Only a program whose exit was read leaves the process table.
        let ended = async {
            loop {
                tokio::time::sleep(Duration::from_millis(20)).await;
                match std::fs::read_to_string(&pid) {
                    Ok(pid) if !std::path::Path::new("/proc").join(&pid).exists() => break,
                    _ => (),
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(4), ended)
            .await
            .expect("the program went on while nobody read its output");
        let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
        assert_eq!(
            completion.unwrap_err().to_string(),
            format!("backend error: {TIMEOUT}"),
            "{begin:?}"
        );
        // Three buffers of 32 events lie between the program and the reader.
        let kept = events.iter().filter(|e| e.text.is_some()).count();
        assert!((1..=96).contains(&kept), "{begin:?}: {kept}");
    }
}

/// The program needs a moment to end after its last output. No result arrives before its exit is read,
/// also when nobody reads the events.
#[tokio::test]
async fn a_result_follows_the_exit_of_its_program() {
    for begin in Begin::EACH_OPERATION {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("exiting");
        let mut config = config(begin, "");
        config
            .env
            .insert("NATIVE_EXIT_MARKER".into(), marker.display().to_string());
        let run = CodexBackend::new(config)
            .run_control(request(begin))
            .await
            .unwrap();
        drop(run.handle.events);
        let settlement = run.cancel.process_settlement().unwrap();
        assert!(run.handle.completion.await.unwrap().status.success());
        assert!(marker.exists(), "{begin:?}: the program was still running");
        let observed = futures_util::FutureExt::now_or_never(settlement)
            .expect("the exit was read before the result arrived");
        let waits = observed.observations.unwrap();
        assert_eq!(waits.len(), 1);
        assert!(waits[0].status.is_some_and(|status| status.success()));
    }
}
