//! A caller that reads its events late. Codex waits for it, nothing is lost, and everything that ends a
//! run still ends it while nobody reads.
use super::*;
use serde_json::Value;

type Script = Vec<(String, Value)>;

fn scripted(begin: Begin, script: &Script) -> CodexBackendConfig {
    let mut config = config(begin, "scripted");
    let script = json!(script).to_string();
    config.env.insert("NATIVE_SCRIPT".into(), script);
    config
}
fn pieces(count: usize) -> Script {
    let piece =
        |at| json!({"threadId":"owned","turnId":"turn","itemId":"answer","delta":format!("{at} ")});
    (0..count)
        .map(|at| ("item/agentMessage/delta".into(), piece(at)))
        .collect()
}
/// The last two messages of a turn: its answer, and its end.
fn ending(text: &str) -> Script {
    let item = json!({"id":"answer","type":"agentMessage","phase":"final_answer","text":text});
    let turn = json!({"id":"turn","status":"completed","items":[]});
    vec![
        (
            "item/completed".into(),
            json!({"threadId":"owned","turnId":"turn","item":item}),
        ),
        (
            "turn/completed".into(),
            json!({"threadId":"owned","turn":turn}),
        ),
    ]
}
/// Long enough for every queue between the program and the caller to fill.
async fn read_late() {
    tokio::time::sleep(Duration::from_millis(700)).await;
}

#[tokio::test]
async fn a_slow_caller_gets_every_event_in_order_and_a_success() {
    for begin in Begin::EACH_OPERATION {
        for count in [20, 120, 400] {
            let text: String = (0..count).map(|at| format!("{at} ")).collect();
            let script = [pieces(count), ending(&text)].concat();
            let run = CodexBackend::new(scripted(begin, &script))
                .run(request(begin))
                .await
                .unwrap();
            read_late().await;
            let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
            let completion =
                completion.unwrap_or_else(|error| panic!("{begin:?} {count}: {error}"));
            assert!(completion.status.success());
            assert_eq!(completion.final_text.as_deref(), Some(text.as_str()));
            let got: Vec<_> = events.iter().filter_map(|e| e.text.as_deref()).collect();
            assert_eq!(got.len(), count, "{begin:?}");
            assert_eq!(got.concat(), text, "{begin:?}");
        }
    }
}

/// Small events fill the queues first. The large ones then wait in the connection, which holds fewer of
/// them than it has places for.
#[tokio::test]
async fn a_slow_caller_gets_every_event_also_when_each_message_is_large() {
    // Only a name without digits is passed on.
    let name = |at: u8| {
        format!(
            "future/{}{}",
            (b'a' + at / 26) as char,
            (b'a' + at % 26) as char
        )
    };
    for begin in Begin::EACH_OPERATION {
        let large = |at| {
            (
                name(at),
                json!({"threadId":"owned","turnId":"turn","text":"LARGE-TEXT"}),
            )
        };
        let script = [pieces(80), (0..40).map(large).collect(), ending("done")].concat();
        let run = CodexBackend::new(scripted(begin, &script))
            .run(request(begin))
            .await
            .unwrap();
        read_late().await;
        read_late().await;
        let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
        completion.unwrap_or_else(|error| panic!("{begin:?}: {error}"));
        let got: Vec<_> = events
            .iter()
            .filter(|event| event.kind == AgentWrapperEventKind::Unknown)
            .map(|event| event.message.clone().unwrap())
            .collect();
        let wanted: Vec<_> = (0..40)
            .map(|at| format!("unknown codex event: {}", name(at)))
            .collect();
        assert_eq!(got, wanted, "{begin:?}");
    }
}

/// Dropping the events is no slow reading: the run goes on to its own end.
#[tokio::test]
async fn a_run_without_a_reader_finishes_when_its_events_are_dropped() {
    for begin in Begin::EACH_OPERATION {
        let script = [pieces(400), ending("done")].concat();
        let run = CodexBackend::new(scripted(begin, &script))
            .run(request(begin))
            .await
            .unwrap();
        read_late().await;
        drop(run.events);
        let completion = run.completion.await.unwrap();
        assert_eq!(completion.final_text.as_deref(), Some("done"), "{begin:?}");
    }
}

#[tokio::test]
async fn cancel_ends_a_run_that_nobody_reads() {
    for begin in Begin::EACH_OPERATION {
        let script = [pieces(400), ending("done")].concat();
        let run = CodexBackend::new(scripted(begin, &script))
            .run_control(request(begin))
            .await
            .unwrap();
        read_late().await;
        let events = run.handle.events;
        run.cancel.cancel();
        // The program is gone before anybody reads.
        let ended = run.cancel.process_settlement().unwrap();
        tokio::time::timeout(Duration::from_secs(4), ended)
            .await
            .expect("the program went on after the cancel");
        let (events, completion) = tokio::join!(events.collect::<Vec<_>>(), run.handle.completion);
        assert_eq!(
            completion.unwrap_err().to_string(),
            "backend error: cancelled",
            "{begin:?}"
        );
        assert!(events.len() <= 32, "{begin:?}: {}", events.len());
    }
}

/// The question was asked before the flood. Its answer still goes out, and Codex waits for nothing else.
#[tokio::test]
async fn an_answer_goes_out_while_nobody_reads() {
    for begin in Begin::EACH_OPERATION {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("replies");
        let mut config = config(begin, "file_flood");
        config
            .env
            .insert("NATIVE_REPLY_LOG".into(), log.display().to_string());
        let run = CodexBackend::new(config)
            .with_interaction_handler(|_| async {
                read_late().await;
                Ok(CodexInteractionReply::Result(
                    json!({"decision":"acceptForSession"}),
                ))
            })
            .run(request(begin))
            .await
            .unwrap();
        let answered = async {
            while !std::fs::read_to_string(&log).is_ok_and(|log| log.contains("acceptForSession")) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(4), answered)
            .await
            .expect("the answer waited for the reader");
        let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
        completion.unwrap_or_else(|error| panic!("{begin:?}: {error}"));
        let got = events.iter().filter(|event| event.text.is_some()).count();
        assert_eq!(got, 120, "{begin:?}");
    }
}
