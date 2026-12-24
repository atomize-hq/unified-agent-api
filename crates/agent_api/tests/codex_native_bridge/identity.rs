//! Which session a managed run belongs to: when the caller learns it, and that it is the right one.
use super::*;
use agent_api::AgentWrapperEvent;
use serde_json::Value;

const HANDLE: &str = "agent_api.session.handle.v1";
const OVERSIZE: &str = "session handle id oversize";

fn handle(id: &str) -> Option<Value> {
    Some(json!({"schema":HANDLE,"session":{"id":id}}))
}
/// The events that name a session, and where in the stream they are.
fn handles(events: &[AgentWrapperEvent]) -> Vec<(usize, &AgentWrapperEvent)> {
    let named = |event: &AgentWrapperEvent| format!("{:?}", event.data).contains(HANDLE);
    events
        .iter()
        .enumerate()
        .filter(|(_, event)| named(event))
        .collect()
}
fn env(mut config: CodexBackendConfig, vars: &[(&str, &str)]) -> CodexBackendConfig {
    let vars = vars
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()));
    config.env.extend(vars);
    config
}
/// The server names `id`, and says exactly this once the turn is accepted.
fn answers_as(begin: Begin, id: &str) -> CodexBackendConfig {
    let script = json!([
        ["item/agentMessage/delta", {"threadId":id,"turnId":"turn","delta":"text"}],
        ["item/agentMessage/delta", {"threadId":id,"turnId":"turn","delta":"more"}],
        ["turn/completed", {"threadId":id,"turn":{"id":"turn","status":"completed","items":[]}}],
    ]);
    let script = script.to_string();
    env(
        config(begin, "scripted"),
        &[("NATIVE_CHILD", id), ("NATIVE_SCRIPT", &script)],
    )
}
async fn finish(
    config: CodexBackendConfig,
    request: AgentWrapperRunRequest,
) -> (
    Vec<AgentWrapperEvent>,
    Result<agent_api::AgentWrapperCompletion, AgentWrapperError>,
) {
    let run = CodexBackend::new(config)
        .run_control(request)
        .await
        .unwrap()
        .handle;
    tokio::join!(run.events.collect::<Vec<_>>(), run.completion)
}

#[tokio::test]
async fn the_session_is_named_once_and_before_anything_else_of_the_run() {
    for begin in Begin::ALL {
        for external in [false, true] {
            // Only a fork without native's own sandbox is managed.
            if external && !begin.is_fork() {
                continue;
            }
            let mut config = answers_as(begin, "owned");
            let mut request = request(begin);
            if external {
                config.allow_external_sandbox_exec = true;
                config = env(
                    config,
                    &[
                        ("NATIVE_POLICY", "\"never\""),
                        ("NATIVE_SANDBOX", "danger-full-access"),
                    ],
                );
                request
                    .extensions
                    .remove("backend.codex.exec.approval_policy");
                request.extensions.remove("agent_api.exec.non_interactive");
                let key = "agent_api.exec.external_sandbox.v1";
                request.extensions.insert(key.into(), json!(true));
            }
            let (events, completion) = finish(config, request).await;
            let completion = completion.unwrap_or_else(|err| panic!("{begin:?} {external}: {err}"));
            let named = handles(&events);
            assert_eq!(named.len(), 1, "{begin:?}: {events:?}");
            // The warning about the missing sandbox stays first.
            assert_eq!(named[0].0, usize::from(external), "{begin:?}: {events:?}");
            let event = named[0].1;
            assert_eq!(event.kind, AgentWrapperEventKind::Status);
            assert_eq!((&event.text, &event.message), (&None, &None));
            assert_eq!(event.data, handle("owned"));
            assert_eq!(completion.data, event.data, "{begin:?}");
            let text: String = events.iter().filter_map(|e| e.text.as_deref()).collect();
            assert_eq!(text, "textmore");
        }
    }
}

/// How a run ends right after its session is known.
#[derive(Clone, Copy, Debug)]
enum Then {
    Cancelled,
    Expired,
    Refused,
    Disconnected,
}

/// Nothing follows from the name alone: the turn was never accepted and the run fails. The caller knows
/// the session all the same, before native says anything else.
#[tokio::test]
async fn the_session_stays_known_when_the_run_goes_no_further() {
    let mut attempts = Vec::new();
    for begin in Begin::ALL {
        for (then, switch, expected) in [
            (Then::Cancelled, "NATIVE_SILENT_METHOD", "cancelled"),
            (
                Then::Expired,
                "NATIVE_SILENT_METHOD",
                "codex backend error: timeout (details redacted when unsafe)",
            ),
            (
                Then::Refused,
                "NATIVE_REFUSE_AT",
                "codex app-server rpc error",
            ),
            (
                Then::Disconnected,
                "NATIVE_EXIT_AT",
                "codex app-server rpc error",
            ),
        ] {
            attempts.push(async move {
                let what = format!("{begin:?} {then:?}");
                let config = env(config(begin, ""), &[(switch, "turn/start")]);
                let mut request = request(begin);
                if matches!(then, Then::Expired) {
                    request.timeout = Some(Duration::from_millis(900));
                }
                let control = CodexBackend::new(config)
                    .run_control(request)
                    .await
                    .unwrap();
                let mut run = control.handle;
                let first = tokio::time::timeout(Duration::from_secs(5), run.events.next());
                let first = first.await.expect(&what).expect(&what);
                assert_eq!(first.kind, AgentWrapperEventKind::Status, "{what}");
                assert_eq!(first.data, handle("owned"), "{what}");
                if matches!(then, Then::Cancelled) {
                    control.cancel.cancel();
                }
                let (rest, completion) =
                    tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
                let Err(AgentWrapperError::Backend { message, .. }) = completion else {
                    panic!("{what}: {completion:?}");
                };
                assert_eq!(message.split(';').next(), Some(expected), "{what}");
                assert!(handles(&rest).is_empty(), "{what}: {rest:?}");
                let errors: Vec<_> = rest
                    .iter()
                    .filter(|event| event.kind == AgentWrapperEventKind::Error)
                    .filter_map(|event| event.message.as_deref())
                    .collect();
                // A cancelled run ends its stream at once and says so in its result only.
                let expected = match then {
                    Then::Cancelled => vec![],
                    _ => vec![message.as_str()],
                };
                assert_eq!(errors, expected, "{what}");
            });
        }
    }
    futures_util::future::join_all(attempts).await;
}

#[tokio::test]
async fn an_id_over_the_limit_is_left_out_with_one_warning() {
    let longest = "a".repeat(1024);
    let oversize = "a".repeat(1025);
    for begin in [Begin::Initial, Begin::ResumeId] {
        for id in [&longest, &oversize] {
            let mut config = answers_as(begin, id);
            let mut request = request(begin);
            if begin == Begin::ResumeId {
                config = env(config, &[("NATIVE_SOURCE", id)]);
                let key = "agent_api.session.resume.v1";
                let selector = json!({"selector":"id","id":id});
                request.extensions.insert(key.into(), selector);
            }
            let (events, completion) = finish(config, request).await;
            let reported = id.len() <= 1024;
            let expected = handle(id).filter(|_| reported);
            assert_eq!(completion.unwrap().data, expected, "{begin:?}");
            assert_eq!(handles(&events).len(), usize::from(reported), "{begin:?}");
            let warnings: Vec<_> = events
                .iter()
                .filter_map(|event| event.message.as_deref())
                .filter(|message| message.contains(OVERSIZE))
                .collect();
            assert_eq!(warnings.len(), usize::from(!reported), "{events:?}");
            if !reported {
                assert!(warnings[0].ends_with("len_bytes=1025"), "{warnings:?}");
                assert_eq!(events[0].message.as_deref(), Some(warnings[0]));
                assert!(!format!("{events:?}").contains(id.as_str()));
            }
        }
    }
}

fn select(begin: Begin, id: &str) -> AgentWrapperRunRequest {
    let mut request = request(begin);
    let key = match begin.is_fork() {
        true => "agent_api.session.fork.v1",
        false => "agent_api.session.resume.v1",
    };
    let by_id = json!({"selector":"id","id":id});
    request.extensions.entry(key.into()).and_modify(|selector| {
        if selector["selector"] == "id" {
            *selector = by_id;
        }
    });
    request
}

/// The caller asked for one session and native opened another. Nothing of the other one is used, not
/// even the question it already asked, and nothing else is tried.
#[tokio::test]
async fn a_resume_that_opens_another_session_stops_before_using_it() {
    for begin in [Begin::ResumeId, Begin::ResumeLast] {
        for scenario in ["", "mcp_early_absent"] {
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("methods");
            let vars = [
                ("NATIVE_SOURCE", "asked-for"),
                ("NATIVE_METHOD_LOG", log.to_str().unwrap()),
            ];
            let asked = Arc::new(AtomicUsize::new(0));
            let count = asked.clone();
            let run = CodexBackend::new(env(config(begin, scenario), &vars))
                .with_interaction_handler(move |_| {
                    count.fetch_add(1, Ordering::SeqCst);
                    async { Ok(CodexInteractionReply::Result(json!({"action":"decline"}))) }
                })
                .run_control(select(begin, "asked-for"))
                .await
                .unwrap()
                .handle;
            let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
            let Err(AgentWrapperError::Backend { message, .. }) = completion else {
                panic!("{begin:?} {scenario}: {completion:?}");
            };
            assert_eq!(message, "codex resumed a different session", "{begin:?}");
            assert_eq!(events.len(), 1, "{begin:?}: {events:?}");
            assert_eq!(events[0].kind, AgentWrapperEventKind::Error);
            assert_eq!(events[0].message.as_ref(), Some(&message));
            assert_eq!(asked.load(Ordering::SeqCst), 0, "{begin:?} {scenario}");
            let methods = std::fs::read_to_string(log).unwrap();
            let mut steps = begin.steps();
            steps.pop();
            assert_eq!(
                methods.lines().collect::<Vec<_>>(),
                steps,
                "{begin:?}: no turn follows"
            );
        }
    }
}

/// Native takes a session id in several spellings and reports one. Another id is another session.
#[tokio::test]
async fn one_session_is_recognised_in_every_spelling_native_takes() {
    let id = "0199aaaa-1111-7111-8111-11111111111f";
    let other = "0199aaaa-1111-7111-8111-11111111111e";
    for asked in [
        id.to_string(),
        id.to_uppercase(),
        id.replace('-', ""),
        format!("{{{id}}}"),
        format!("urn:uuid:{id}"),
    ] {
        for (begin, answer, expected) in [
            (Begin::ResumeId, id, None),
            (
                Begin::ResumeId,
                other,
                Some("codex resumed a different session"),
            ),
            // A fork that names its source is no new session, however the source was written.
            (Begin::ForkId, id, Some("codex app-server rpc error")),
            (Begin::ForkId, other, None),
        ] {
            let config = env(answers_as(begin, answer), &[("NATIVE_SOURCE", &asked)]);
            let (events, completion) = finish(config, select(begin, &asked)).await;
            let what = format!("{begin:?} {asked} {answer}");
            let failure = completion.as_ref().err().map(ToString::to_string);
            let expected_error = expected.map(|message| format!("backend error: {message}"));
            assert_eq!(failure, expected_error, "{what}");
            let reported = handle(answer).filter(|_| expected.is_none());
            assert_eq!(
                handles(&events).len(),
                usize::from(expected.is_none()),
                "{what}"
            );
            assert_eq!(completion.ok().and_then(|run| run.data), reported, "{what}");
        }
    }
}
