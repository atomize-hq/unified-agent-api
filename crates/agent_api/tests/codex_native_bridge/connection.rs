//! What a managed run says when its connection ends, when native asks for too much, and when native
//! asks a question nobody can answer.
use super::*;
use agent_api::AgentWrapperErrorReason as Reason;
use serde_json::Value;

const RPC: &str = "codex app-server rpc error";
const REFUSED: &str = "approval required";
const TIMEOUT: &str = "codex backend error: timeout (details redacted when unsafe)";

type Calls = Arc<AtomicUsize>;
type Answer = fn() -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Value, CodexInteractionError>> + Send>,
>;

/// An application that never answers.
const SILENT: Answer = || Box::pin(std::future::pending());

struct Ended {
    text: String,
    /// The reason, without what a failed cleanup adds to it.
    reason: String,
    unclean: bool,
    /// The same as a value that code can look at.
    kind: Reason,
    methods: Vec<String>,
    /// Everything native was told about its own requests.
    replies: String,
}

/// The run fails, and says why once in its events and in the same words in its result.
async fn failed(
    mut backend: CodexBackendConfig,
    handler: Option<(Answer, Calls)>,
    request: AgentWrapperRunRequest,
) -> Ended {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).display().to_string();
    backend.env.extend([
        ("NATIVE_METHOD_LOG".into(), path("methods")),
        ("NATIVE_REPLY_LOG".into(), path("replies")),
    ]);
    let mut backend = CodexBackend::new(backend);
    if let Some((answer, calls)) = handler {
        backend = backend.with_interaction_handler(move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            let answer = answer();
            async move { answer.await.map(CodexInteractionReply::Result) }
        });
    }
    // This entry point also waits for the program's own end, and reports when that went wrong.
    let run = backend.run_control(request).await.unwrap().handle;
    let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
    let Err(AgentWrapperError::Backend {
        message,
        reason: kind,
    }) = completion
    else {
        panic!("{completion:?}");
    };
    let errors: Vec<_> = events
        .iter()
        .filter(|event| event.kind == AgentWrapperEventKind::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{events:?}");
    assert_eq!(errors[0].message.as_ref(), Some(&message));
    assert_eq!(events.last(), Some(errors[0]), "{events:?}");
    assert!(!format!("{events:?}{message}").contains("SECRET"));
    let (reason, cleanup) = message.split_once("; ").unwrap_or((&message, ""));
    assert!(
        ["", "codex app-server cleanup failed (transport)"].contains(&cleanup),
        "{message}"
    );
    let read = |name: &str| std::fs::read_to_string(path(name)).unwrap_or_default();
    Ended {
        text: events.iter().filter_map(|e| e.text.as_deref()).collect(),
        reason: reason.to_owned(),
        unclean: !cleanup.is_empty(),
        kind,
        methods: read("methods").lines().map(str::to_owned).collect(),
        replies: read("replies"),
    }
}
fn env(begin: Begin, key: &str, value: impl Into<String>) -> CodexBackendConfig {
    let mut config = config(begin, "");
    config.env.insert(key.into(), value.into());
    config
}
/// Native prints exactly these lines once the turn is accepted.
fn raw(begin: Begin, scenario: &str, lines: &[String]) -> CodexBackendConfig {
    let mut config = env(begin, "NATIVE_SCRIPT", json!(lines).to_string());
    config.env.insert("NATIVE_SCENARIO".into(), scenario.into());
    config
}

/// Two parts of the run notice the same end, in either order. Which one is first changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_lost_before_the_turn_is_a_failure_of_the_protocol() {
    let mut attempts = Vec::new();
    for begin in Begin::ALL {
        for step in begin.steps() {
            for _ in 0..4 {
                attempts.push(async move {
                    let ended =
                        failed(env(begin, "NATIVE_EXIT_AT", step), None, request(begin)).await;
                    let expected = match step {
                        "initialize" => ("codex app-server handshake failed", Reason::NotStarted),
                        _ => (RPC, Reason::Crashed),
                    };
                    let found = (ended.reason.as_str(), ended.kind);
                    assert_eq!(found, expected, "{begin:?} {step}");
                    assert_eq!(ended.methods.last().unwrap(), step, "{begin:?}");
                });
            }
        }
    }
    futures_util::future::join_all(attempts).await;
}

#[tokio::test]
async fn a_connection_lost_during_the_turn_keeps_what_was_said_before() {
    let said = json!({"method":"item/agentMessage/delta",
        "params":{"threadId":"owned","turnId":"turn","delta":"before"}});
    for begin in Begin::EACH_OPERATION {
        let lost = raw(begin, "raw_disconnect", &[said.to_string()]);
        let ended = failed(lost, None, request(begin)).await;
        assert_eq!(
            (ended.text.as_str(), ended.reason.as_str(), ended.kind),
            ("before", RPC, Reason::Crashed)
        );
    }
}

/// A line nobody can read ends the connection. Codex still ran, so this is no crash, and the call that
/// waits for its answer may be the first to notice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_broken_line_before_the_turn_is_not_called_a_crash() {
    let mut attempts = Vec::new();
    for begin in Begin::ALL {
        for step in begin.steps() {
            for _ in 0..4 {
                attempts.push(async move {
                    let config = env(begin, "NATIVE_GARBLE_AT", step);
                    let ended = failed(config, None, request(begin)).await;
                    let expected = match step {
                        "initialize" => Reason::NotStarted,
                        _ => Reason::Other,
                    };
                    assert_eq!(ended.kind, expected, "{begin:?} {step}");
                });
            }
        }
    }
    futures_util::future::join_all(attempts).await;
}

/// Codex says why a turn failed in one of two messages. Its words can hold a key, so the caller gets
/// words of ours.
#[tokio::test]
async fn a_failure_codex_explains_has_its_own_reason_and_words() {
    let sign_in = "unexpected status 401 Unauthorized: Incorrect API key provided: SECRET";
    let model = r#"{"error":{"code":"model_not_found","message":"SECRET"}}"#;
    for begin in Begin::EACH_OPERATION {
        for (text, code, words, kind) in [
            (sign_in, "other", "sign-in refused", Reason::SignIn),
            (
                "SECRET",
                "usageLimitExceeded",
                "usage limit reached",
                Reason::UsageLimit,
            ),
            (
                model,
                "other",
                "model rejected by runtime",
                Reason::RejectedModel,
            ),
            ("SECRET", "serverOverloaded", RPC, Reason::Other),
        ] {
            let error = json!({"message":text,"codexErrorInfo":code});
            for message in [
                json!({"method":"error","params":{"threadId":"owned","turnId":"turn",
                    "willRetry":false,"error":error}}),
                json!({"method":"turn/completed","params":{"threadId":"owned",
                    "turn":{"id":"turn","status":"failed","items":[],"error":error}}}),
            ] {
                let run = raw(begin, "raw", &[message.to_string()]);
                let ended = failed(run, None, request(begin)).await;
                assert_eq!(ended.kind, kind, "{begin:?}: {message}");
                assert!(ended.reason.contains(words), "{}", ended.reason);
            }
        }
    }
}

/// What went wrong stays the reason when stopping the program goes wrong as well.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_cleanup_is_reported_beside_the_reason() {
    let question = json!({"id":7,"method":"mcpServer/elicitation/request","params":{
        "threadId":"owned","serverName":"example","mode":"url","message":"SECRET",
        "elicitationId":"e","url":"https://example.invalid/"}});
    let decline: Answer = || Box::pin(async { Ok(json!({"action":"decline"})) });
    let mut attempts = Vec::new();
    for begin in Begin::EACH_OPERATION {
        for (answer, expected) in [
            (Some(decline), RPC),
            (None, REFUSED),
            (Some(SILENT), TIMEOUT),
        ] {
            let config = raw(begin, "raw_deaf", &[question.to_string()]);
            let mut request = request(begin);
            request.timeout = Some(Duration::from_millis(600));
            attempts.push(async move {
                let ended = failed(
                    config,
                    answer.map(|answer| (answer, Calls::default())),
                    request,
                )
                .await;
                assert_eq!(
                    (ended.reason.as_str(), ended.unclean),
                    (expected, true),
                    "{begin:?}"
                );
            });
        }
    }
    futures_util::future::join_all(attempts).await;
}

/// The client reports these three the same way as a lost connection. They stay refusals, and output that
/// makes no sense does not become one.
#[tokio::test]
async fn refused_requests_and_exceeded_limits_stay_refusals() {
    let ask = |id: usize, method: &str| {
        json!({"id":id,"method":method,"params":{"threadId":"owned","serverName":"example",
            "mode":"url","message":"SECRET","elicitationId":"e","url":"https://example.invalid/"}})
        .to_string()
    };
    let questions = |count| (0..count).map(|id| ask(id, "mcpServer/elicitation/request"));
    let large = json!({"method":"future/large","params":"OVER-THE-LIMIT"});
    for begin in Begin::EACH_OPERATION {
        for (what, lines, expected, asked) in [
            (
                "a seventeenth question",
                questions(17).collect(),
                REFUSED,
                16,
            ),
            (
                "an unknown question",
                vec![ask(1, "item/unknown/ask")],
                REFUSED,
                0,
            ),
            ("an oversized message", vec![large.to_string()], REFUSED, 0),
            ("no JSON", vec!["SECRET {".to_string()], RPC, 0),
            (
                "no message",
                vec![json!({"params":"SECRET"}).to_string()],
                RPC,
                0,
            ),
        ] {
            let calls = Arc::new(AtomicUsize::new(0));
            let handler = Some((SILENT, calls.clone()));
            let ended = failed(raw(begin, "raw", &lines), handler, request(begin)).await;
            assert_eq!(ended.reason, expected, "{begin:?}: {what}");
            // The client closed the connection, so nothing crashed.
            assert_eq!(ended.kind, Reason::Other, "{begin:?}: {what}");
            assert!(calls.load(Ordering::SeqCst) <= asked, "{begin:?}: {what}");
            assert!(!ended.replies.contains("\"result\""), "{begin:?}: {what}");
        }
    }
}

/// Native asks before it answers. The answer would name the session and the turn the question belongs
/// to, and it never comes.
#[tokio::test]
async fn a_question_nobody_can_answer_is_refused_at_once_whatever_is_still_open() {
    let mut attempts = Vec::new();
    for begin in Begin::ALL {
        for step in begin.steps() {
            // An unattended fork is managed too. It never asks the application, also when there is one.
            for unattended in [false, true] {
                if unattended && !begin.is_fork() {
                    continue;
                }
                attempts.push(async move {
                    let mut config = env(begin, "NATIVE_ASK_AT", step);
                    let mut request = request(begin);
                    let calls = Arc::new(AtomicUsize::new(0));
                    if unattended {
                        let policy = "backend.codex.exec.approval_policy";
                        request.extensions.remove(policy);
                        let key = "agent_api.exec.non_interactive".into();
                        request.extensions.insert(key, json!(true));
                        config
                            .env
                            .insert("NATIVE_POLICY".into(), "\"never\"".into());
                    }
                    let handler = unattended.then(|| (SILENT, calls.clone()));
                    let ended = failed(config, handler, request).await;
                    let what = format!("{begin:?} {step} unattended={unattended}");
                    assert_eq!(ended.reason, REFUSED, "{what}");
                    assert_eq!(ended.methods.last().unwrap(), step, "{what}");
                    // The refusal and the end of the input race. Native reads one of them, never a grant.
                    for reply in ended.replies.lines() {
                        let reply: Value = serde_json::from_str(reply).unwrap();
                        assert_eq!((&reply["id"], &reply["result"]), (&json!(7), &Value::Null));
                        assert_eq!(reply["error"]["code"], -32601, "{what}");
                    }
                    assert_eq!(calls.load(Ordering::SeqCst), 0, "{what}");
                });
            }
        }
    }
    futures_util::future::join_all(attempts).await;
}

/// With an application the question waits for the session and the turn native itself confirms. The names
/// in the question are not taken for them.
#[tokio::test]
async fn an_early_question_never_reaches_the_application_before_its_scope_is_known() {
    let mut attempts = Vec::new();
    for begin in Begin::EACH_OPERATION {
        for step in [begin.method(), "turn/start"] {
            attempts.push(async move {
                let calls = Arc::new(AtomicUsize::new(0));
                let mut request = request(begin);
                request.timeout = Some(Duration::from_millis(900));
                let config = env(begin, "NATIVE_ASK_AT", step);
                let ended = failed(config, Some((SILENT, calls.clone())), request).await;
                assert_eq!(ended.reason, TIMEOUT, "{begin:?} {step}");
                assert_eq!(ended.methods.last().unwrap(), step, "{begin:?}");
                assert_eq!(calls.load(Ordering::SeqCst), 0, "{begin:?} {step}");
            });
        }
    }
    futures_util::future::join_all(attempts).await;
}
