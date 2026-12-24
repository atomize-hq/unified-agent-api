//! What a managed run makes of its server's protocol: which events count, which end of a turn is one,
//! and what happens when the server stays silent, answers something else or fails at the end.
use super::*;
use agent_api::AgentWrapperUsageScope;
use serde_json::Value;

const RPC: &str = "backend error: codex app-server rpc error";

/// The server says exactly this once the turn is accepted, and then waits.
fn scripted(begin: Begin, script: &[(&str, Value)]) -> CodexBackendConfig {
    let mut config = config(begin, "scripted");
    let script = json!(script).to_string();
    config.env.insert("NATIVE_SCRIPT".into(), script);
    config
}
fn item(thread: &str, turn: &str, id: &str, kind: &str) -> Value {
    json!({"threadId":thread,"turnId":turn,"item":{"id":id,"type":kind}})
}
fn answer(text: &str) -> Value {
    json!({"threadId":"owned","turnId":"turn",
        "item":{"id":"answer","type":"agentMessage","phase":"final_answer","text":text}})
}
fn delta(thread: &str, turn: &str, text: &str) -> Value {
    json!({"threadId":thread,"turnId":turn,"delta":text})
}
fn ended(thread: &str, turn: &str) -> Value {
    json!({"threadId":thread,"turn":{"id":turn,"status":"completed","items":[]}})
}

/// Everything another session or turn says is left out, also the end of its turn.
#[tokio::test]
async fn items_keep_their_order_and_identity_and_only_the_own_turn_counts() {
    for begin in Begin::EACH_OPERATION {
        let mut script = Vec::new();
        for (thread, turn) in [("other", "turn"), ("owned", "old")] {
            script.extend([
                (
                    "item/started",
                    item(thread, turn, "foreign", "agentMessage"),
                ),
                ("item/agentMessage/delta", delta(thread, turn, "FOREIGN")),
                (
                    "item/completed",
                    item(thread, turn, "foreign", "agentMessage"),
                ),
                ("turn/completed", ended(thread, turn)),
            ]);
        }
        script.extend([
            (
                "item/started",
                item("owned", "turn", "command", "commandExecution"),
            ),
            // Nobody knows what these say. What they are part of goes on, and they are not it.
            ("future/notification", item("owned", "turn", "new", "new")),
            // Whoever they belong to, and even when they name nobody.
            ("future/elsewhere", item("other", "turn", "new", "new")),
            ("future/nowhere", json!({"text":"SECRET"})),
            // Known, looked at, and of no use to a caller.
            ("thread/status/changed", json!({"threadId":"owned"})),
            ("account/rateLimits/updated", json!({"rateLimits":{}})),
            (
                "item/agentMessage/delta",
                json!({"threadId":"owned","turnId":"turn","delta":["none"]}),
            ),
            (
                "item/completed",
                item("owned", "turn", "command", "commandExecution"),
            ),
            (
                "item/started",
                item("owned", "turn", "answer", "agentMessage"),
            ),
            (
                "item/agentMessage/delta",
                delta("owned", "turn", "own text"),
            ),
            ("item/completed", answer("own text")),
            ("turn/completed", ended("owned", "turn")),
        ]);
        let run = CodexBackend::new(scripted(begin, &script))
            .run(request(begin))
            .await
            .unwrap();
        let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
        assert_eq!(completion.unwrap().final_text.as_deref(), Some("own text"));
        let mut seen = Vec::new();
        for event in &events {
            match event.kind {
                AgentWrapperEventKind::ToolCall | AgentWrapperEventKind::ToolResult => {
                    let tool = &event.data.as_ref().unwrap()["tool"];
                    assert_eq!(tool["thread_id"], "owned");
                    assert_eq!(tool["turn_id"], "turn");
                    let field = |name: &str| tool[name].as_str().unwrap().to_owned();
                    let status = (field("phase"), field("status"));
                    seen.push(format!(
                        "{:?} {} {} {status:?}",
                        event.kind,
                        field("kind"),
                        field("backend_item_id")
                    ));
                }
                AgentWrapperEventKind::TextOutput => {
                    seen.push(event.text.clone().unwrap());
                }
                AgentWrapperEventKind::Unknown => {
                    assert_eq!((&event.text, &event.data), (&None, &None));
                    seen.push(event.message.clone().unwrap());
                }
                _ => (),
            }
        }
        assert_eq!(
            seen,
            [
                r#"ToolCall commandExecution command ("start", "running")"#,
                "unknown codex event: future/notification",
                "unknown codex event: future/elsewhere",
                "unknown codex event: future/nowhere",
                "codex event with an unexpected shape: item/agentMessage/delta",
                r#"ToolResult commandExecution command ("complete", "completed")"#,
                // Its text comes once, and a message is no tool.
                "own text",
            ],
            "{begin:?}"
        );
        let last = events.last().unwrap();
        assert_eq!(last.kind, AgentWrapperEventKind::Status);
    }
}

/// A finished item repeats its text. The caller gets it once, whether pieces of it came or not.
#[tokio::test]
async fn reasoning_reaches_the_caller_exactly_once() {
    let done = |id: &str, summary: Value, content: Value| {
        let item = json!({"id":id,"type":"reasoning","summary":summary,"content":content});
        (
            "item/completed",
            json!({"threadId":"owned","turnId":"turn","item":item}),
        )
    };
    let part = |id: &str, part: u8, text: &str| {
        (
            "item/reasoning/summaryTextDelta",
            json!({"threadId":"owned","turnId":"turn","itemId":id,"delta":text,"summaryIndex":part}),
        )
    };
    let piece = |id: &str, text: &str| part(id, 0, text);
    let raw = |id: &str, part: u8, text: &str| {
        (
            "item/reasoning/textDelta",
            json!({"threadId":"owned","turnId":"turn","itemId":id,"delta":text,"contentIndex":part}),
        )
    };
    for begin in Begin::EACH_OPERATION {
        let script = [
            piece("a", "in "),
            piece("a", "pieces"),
            // Nobody can read this piece, so it is no reason to leave the whole text out.
            (
                "item/reasoning/textDelta",
                json!({"threadId":"owned","turnId":"turn","itemId":"b","delta":42}),
            ),
            done("a", json!(["in pieces"]), json!([])),
            done("b", json!(["whole", "summary"]), json!(["not this too"])),
            done("c", json!([]), json!(["raw"])),
            done("d", json!([]), json!([])),
            // Parts are apart, as in a finished item. Codex 0.156.1 streams both kinds of one item like
            // this. The kind that comes first is the one the caller gets.
            part("e", 0, "first "),
            part("e", 0, "part"),
            part("e", 1, "second part"),
            raw("e", 0, "not this"),
            raw("e", 1, "nor this"),
            done(
                "e",
                json!(["first part", "second part"]),
                json!(["not this", "nor this"]),
            ),
            raw("f", 0, "raw one"),
            raw("f", 1, "raw two"),
            piece("f", "not this"),
            done("f", json!(["not this"]), json!(["raw one", "raw two"])),
            ("item/completed", answer("own text")),
            ("turn/completed", ended("owned", "turn")),
        ];
        let run = CodexBackend::new(scripted(begin, &script))
            .run(request(begin))
            .await
            .unwrap();
        let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
        completion.unwrap();
        let thoughts = events
            .iter()
            .filter(|event| event.kind == AgentWrapperEventKind::Reasoning)
            .map(|event| event.text.as_deref().unwrap());
        assert_eq!(
            thoughts.collect::<Vec<_>>(),
            [
                "in ",
                "pieces",
                "whole\nsummary",
                "raw",
                "first ",
                "part",
                "\nsecond part",
                "raw one",
                "\nraw two",
            ],
            "{begin:?}"
        );
    }
}

/// Codex counts the whole session. The caller gets what this run used, in every way to begin one.
#[tokio::test]
async fn the_usage_of_a_run_leaves_out_everything_else() {
    let used = |thread: &str, turn: &str, total: [u64; 4], last: [u64; 4]| {
        let counts = |[input, cached, output, reasoning]: [u64; 4]| {
            json!({"inputTokens":input,"cachedInputTokens":cached,"cacheWriteInputTokens":0,
                "outputTokens":output,"reasoningOutputTokens":reasoning,"totalTokens":input + output})
        };
        let usage = json!({"total":counts(total),"last":counts(last),"modelContextWindow":null});
        (
            "thread/tokenUsage/updated",
            json!({"threadId":thread,"turnId":turn,"tokenUsage":usage}),
        )
    };
    let unreadable = (
        "thread/tokenUsage/updated",
        json!({"threadId":"owned","turnId":"turn","tokenUsage":{"total":{"inputTokens":"many"}}}),
    );
    let earlier = used("owned", "earlier", [100, 40, 30, 10], [100, 40, 30, 10]);
    let first = used("owned", "turn", [120, 45, 37, 13], [20, 5, 7, 3]);
    let second = used("owned", "turn", [150, 60, 48, 17], [30, 15, 11, 4]);
    // What a sub-agent used comes for its own session.
    let sub_agent = used("child", "turn", [900, 800, 700, 600], [900, 800, 700, 600]);
    let all = Some([50, 20, 18, 7]);
    let cases = [
        (
            vec![earlier, first.clone(), sub_agent, second.clone()],
            all,
            0,
        ),
        (vec![first, second.clone()], all, 0),
        (
            vec![second.clone(), unreadable.clone()],
            Some([30, 15, 11, 4]),
            1,
        ),
        (vec![unreadable], None, 1),
        (vec![], None, 0),
    ];
    for begin in Begin::EACH_OPERATION {
        for (messages, expected, unknown) in cases.clone() {
            let mut script = messages;
            script.push(("item/completed", answer("done")));
            script.push(("turn/completed", ended("owned", "turn")));
            let run = CodexBackend::new(scripted(begin, &script))
                .run(request(begin))
                .await
                .unwrap();
            let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
            let usage = completion.unwrap().usage;
            let counts = usage.map(|usage| {
                assert_eq!(usage.covers, AgentWrapperUsageScope::Run);
                [
                    usage.input_tokens,
                    usage.cached_input_tokens,
                    usage.output_tokens,
                    usage.reasoning_output_tokens,
                ]
            });
            assert_eq!(counts, expected, "{begin:?}");
            let noticed = events
                .iter()
                .filter(|event| event.kind == AgentWrapperEventKind::Unknown);
            assert_eq!(noticed.count(), unknown, "{begin:?}");
        }
    }
}

/// What each tool was given and gave back arrives in every way to begin a run, and only when asked.
#[tokio::test]
async fn tool_contents_arrive_only_when_asked_for() {
    let items = [
        json!({"type":"commandExecution","command":"IN-1","aggregatedOutput":"OUT-1","exitCode":0}),
        json!({"type":"fileChange","changes":[{"path":"IN-2","kind":{"type":"add"},"diff":"OUT-2"}]}),
        json!({"type":"mcpToolCall","server":"s","tool":"t","arguments":{"a":"IN-3"},"result":{"b":"OUT-3"}}),
        json!({"type":"mcpToolCall","server":"s","tool":"t","arguments":"IN-4","error":{"message":"OUT-4"}}),
        json!({"type":"webSearch","query":"IN-5","results":["OUT-5"]}),
        json!({"type":"collabAgentToolCall","tool":"wait","prompt":"IN-6",
            "agentsStates":{"child":{"status":"completed","message":"OUT-6"}}}),
    ];
    let mut script = Vec::new();
    for (at, item) in items.iter().enumerate() {
        for (method, status) in [
            ("item/started", "inProgress"),
            ("item/completed", "completed"),
        ] {
            let mut item = item.clone();
            item["id"] = format!("item-{at}").into();
            item["status"] = status.into();
            script.push((
                method,
                json!({"threadId":"owned","turnId":"turn","item":item}),
            ));
        }
    }
    script.push((
        "turn/plan/updated",
        json!({"threadId":"owned","turnId":"turn","plan":[{"step":"IN-7 OUT-7","status":"pending"}]}),
    ));
    script.push(("item/completed", answer("own text")));
    script.push(("turn/completed", ended("owned", "turn")));
    for begin in Begin::EACH_OPERATION {
        for asked in [
            None,
            Some(json!(false)),
            Some(json!(true)),
            Some(json!({"max_bytes":4})),
        ] {
            let mut request = request(begin);
            if let Some(value) = &asked {
                request
                    .extensions
                    .insert("agent_api.tools.contents.v1".into(), value.clone());
            }
            let run = CodexBackend::new(scripted(begin, &script))
                .run(request)
                .await
                .unwrap();
            let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
            completion.unwrap();
            let context = format!("{begin:?} {asked:?}");
            let all = format!("{events:?}");
            if asked != Some(json!(true)) {
                assert!(!all.contains("OUT-7"), "{context}");
            }
            if asked.is_none() || asked == Some(json!(false)) {
                assert!(!all.contains("IN-") && !all.contains("OUT-"), "{context}");
                assert!(!all.contains("truncated"), "{context}");
                continue;
            }
            for (kind, field, mark) in [
                (AgentWrapperEventKind::ToolCall, "input", "IN-"),
                (AgentWrapperEventKind::ToolResult, "output", "OUT-"),
            ] {
                let found: Vec<_> = events
                    .iter()
                    .filter(|event| event.kind == kind)
                    .map(|event| &event.data.as_ref().unwrap()["tool"][field])
                    .collect();
                assert_eq!(found.len(), 7, "{context}");
                for (at, contents) in found.into_iter().enumerate() {
                    let text = contents["text"].as_str().unwrap();
                    if asked == Some(json!(true)) {
                        assert!(
                            text.contains(&format!("{mark}{}", at + 1)),
                            "{context} {text}"
                        );
                        assert_eq!(contents["truncated"], false, "{context}");
                    } else {
                        assert!(text.len() <= 4, "{context} {text}");
                    }
                }
            }
        }
    }
}

/// Warnings name no turn, and one of them no session either.
#[tokio::test]
async fn warnings_reach_the_caller_without_their_words() {
    for begin in Begin::EACH_OPERATION {
        let script = [
            (
                "configWarning",
                json!({"summary":"SECRET","details":"SECRET"}),
            ),
            ("warning", json!({"threadId":"owned","message":"SECRET"})),
            ("warning", json!({"threadId":"other","message":"SECRET"})),
            ("item/completed", answer("own text")),
            ("turn/completed", ended("owned", "turn")),
        ];
        let run = CodexBackend::new(scripted(begin, &script))
            .run(request(begin))
            .await
            .unwrap();
        let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
        completion.unwrap();
        assert!(!format!("{events:?}").contains("SECRET"));
        let said = events.iter().filter(|event| {
            let message = event.message.as_deref();
            message.is_some_and(|message| message.contains("warning"))
        });
        let said: Vec<_> = said
            .map(|event| (event.kind.clone(), event.message.as_deref().unwrap()))
            .collect();
        assert_eq!(
            said,
            [
                (
                    AgentWrapperEventKind::Status,
                    "codex configuration warning (details redacted)"
                ),
                (
                    AgentWrapperEventKind::Status,
                    "codex warning (details redacted)"
                ),
            ],
            "{begin:?}"
        );
    }
}

/// A hook that did its work is no news. One that did not can be why the run went another way.
#[tokio::test]
async fn a_hook_is_mentioned_only_when_something_went_wrong() {
    for begin in Begin::EACH_OPERATION {
        let hook = |thread: &str, status: &str| {
            let entries = json!([{"kind":"error","text":"SECRET"}]);
            let run =
                json!({"id":"SECRET","status":status,"statusMessage":"SECRET","entries":entries});
            json!({"threadId":thread,"turnId":null,"run":run})
        };
        let script = [
            ("hook/started", hook("owned", "running")),
            ("hook/completed", hook("owned", "completed")),
            ("hook/completed", hook("owned", "failed")),
            ("hook/completed", hook("owned", "blocked")),
            ("hook/completed", hook("other", "stopped")),
            ("hook/completed", hook("owned", "stopped")),
            ("hook/completed", hook("owned", "SECRET")),
            ("item/completed", answer("own text")),
            ("turn/completed", ended("owned", "turn")),
        ];
        let run = CodexBackend::new(scripted(begin, &script))
            .run(request(begin))
            .await
            .unwrap();
        let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
        completion.unwrap();
        assert!(!format!("{events:?}").contains("SECRET"));
        let said: Vec<_> = events
            .iter()
            .filter_map(|event| event.message.as_deref())
            .filter(|message| message.contains("hook"))
            .collect();
        assert_eq!(
            said,
            [
                "codex hook failed (details redacted)",
                "codex hook blocked (details redacted)",
                "codex hook stopped (details redacted)",
                "codex event with an unexpected shape: hook/completed",
            ],
            "{begin:?}"
        );
    }
}

/// Codex sends the whole list again each time, without an id and without saying which one is the last.
#[tokio::test]
async fn a_to_do_list_is_one_tool_call_for_each_turn() {
    let plan = |thread: &str, step: &str| {
        let plan = json!([{"step":step,"status":"pending"}]);
        (
            "turn/plan/updated",
            json!({"threadId":thread,"turnId":"turn","explanation":null,"plan":plan}),
        )
    };
    for begin in Begin::EACH_OPERATION {
        let script = [
            plan("owned", "SECRET one"),
            plan("other", "SECRET foreign"),
            plan("owned", "SECRET two"),
            ("item/completed", answer("own text")),
            ("turn/completed", ended("owned", "turn")),
        ];
        let run = CodexBackend::new(scripted(begin, &script))
            .run(request(begin))
            .await
            .unwrap();
        let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
        completion.unwrap();
        assert!(!format!("{events:?}").contains("SECRET"));
        let tools = events.iter().filter_map(|event| {
            let tool = &event.data.as_ref()?["tool"];
            (tool["kind"] == "todo_list").then(|| {
                let field = |name: &str| tool[name].as_str().unwrap().to_owned();
                (event.kind.clone(), field("phase"), field("backend_item_id"))
            })
        });
        let step = |kind, phase: &str| (kind, phase.to_owned(), "turn:todo_list".to_owned());
        assert_eq!(
            tools.collect::<Vec<_>>(),
            [
                step(AgentWrapperEventKind::ToolCall, "start"),
                step(AgentWrapperEventKind::ToolCall, "delta"),
                step(AgentWrapperEventKind::ToolResult, "complete"),
            ],
            "{begin:?}"
        );
    }
}

/// An item that cannot be told apart from others ends the run. It is never reported as an item.
#[tokio::test]
async fn an_item_without_an_identity_never_becomes_an_event_or_a_success() {
    for begin in Begin::EACH_OPERATION {
        for (method, unnamed) in [
            ("item/started", json!("none")),
            ("item/started", json!({"type":"commandExecution"})),
            ("item/completed", json!({"id":7,"type":"commandExecution"})),
        ] {
            let script = [
                (
                    method,
                    json!({"threadId":"owned","turnId":"turn","item":unnamed}),
                ),
                ("item/completed", answer("own text")),
                ("turn/completed", ended("owned", "turn")),
            ];
            let run = CodexBackend::new(scripted(begin, &script))
                .run(request(begin))
                .await
                .unwrap();
            let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
            assert!(completion.is_err(), "{begin:?} {unnamed}");
            assert!(events.iter().all(|event| !matches!(
                event.kind,
                AgentWrapperEventKind::ToolCall | AgentWrapperEventKind::ToolResult
            )));
        }
    }
}

/// The answer is there in every case, so a run that took one of these for its end would succeed.
#[tokio::test]
async fn an_unusable_end_of_the_turn_never_succeeds() {
    let turn = |fields: Value| json!({"threadId":"owned","turn":fields});
    let ends = [
        json!({"threadId":"owned"}),
        turn(json!({"status":"completed","items":[]})),
        turn(json!({"id":" ","status":"completed","items":[]})),
        json!({"threadId":"owned","turnId":"other",
            "turn":{"id":"turn","status":"completed","items":[]}}),
        turn(json!({"id":"turn","status":"completed"})),
        turn(json!({"id":"turn","items":[]})),
        turn(json!({"id":"turn","status":"failed","items":[]})),
        turn(json!({"id":"turn","status":"interrupted","items":[]})),
        turn(json!({"id":"turn","status":"completed","items":[],"error":{"message":"SECRET"}})),
    ];
    let fatal = json!({"threadId":"owned","turnId":"turn","willRetry":false,
        "error":{"message":"SECRET"}});
    let ends = ends.map(|end| ("turn/completed", end));
    for begin in Begin::EACH_OPERATION {
        for (method, end) in ends.iter().cloned().chain([("error", fatal.clone())]) {
            let script = [
                ("item/completed", answer("own text")),
                (method, end.clone()),
            ];
            let run = CodexBackend::new(scripted(begin, &script))
                .run(request(begin))
                .await
                .unwrap();
            let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
            let error = completion.unwrap_err().to_string();
            assert_eq!(error, RPC, "{begin:?} {method} {end}");
            assert!(!format!("{events:?}").contains("SECRET"));
        }
    }
}

/// Native may end its turn well and then fail, for example while it saves the session.
#[tokio::test]
async fn a_server_that_fails_after_a_completed_turn_fails_the_run() {
    for begin in Begin::EACH_OPERATION {
        let mut config = config(begin, "");
        config.env.insert("NATIVE_EXIT_STATUS".into(), "7".into());
        let run = CodexBackend::new(config)
            .run_control(request(begin))
            .await
            .unwrap();
        let settlement = run.cancel.process_settlement().unwrap();
        let (events, completion) =
            tokio::join!(run.handle.events.collect::<Vec<_>>(), run.handle.completion);
        let error = completion.unwrap_err();
        assert_eq!(error.to_string(), RPC, "{begin:?}");
        let crashed = agent_api::AgentWrapperErrorReason::Crashed;
        assert!(
            matches!(error, AgentWrapperError::Backend { reason, .. } if reason == crashed),
            "{begin:?}"
        );
        let text: String = events.into_iter().filter_map(|e| e.text).collect();
        assert_eq!(text, "native final");
        let exits = settlement.await.observations.unwrap();
        let exits: Vec<_> = exits
            .iter()
            .map(|exit| exit.status.unwrap().code())
            .collect();
        assert_eq!(exits, [Some(7)]);
    }
}

/// Nothing is sent before the answer it depends on, and another request's answer is not that one.
#[tokio::test]
async fn an_unanswered_request_ends_at_the_time_limit_and_nothing_follows_it() {
    let attempt = |begin: Begin, step: &'static str, fault: &'static str| async move {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("methods");
        let mut config = config(begin, "");
        config.env.extend([
            (fault.into(), step.into()),
            ("NATIVE_METHOD_LOG".into(), log.display().to_string()),
        ]);
        let mut request = request(begin);
        request.timeout = Some(Duration::from_millis(900));
        let run = CodexBackend::new(config)
            .run_control(request)
            .await
            .unwrap();
        let settlement = run.cancel.process_settlement().unwrap();
        let (_, completion) =
            tokio::join!(run.handle.events.collect::<Vec<_>>(), run.handle.completion);
        let what = format!("{begin:?} {fault} {step}");
        assert_eq!(
            completion.unwrap_err().to_string(),
            "backend error: codex backend error: timeout (details redacted when unsafe)",
            "{what}"
        );
        let methods = std::fs::read_to_string(log).unwrap();
        assert_eq!(methods.lines().last(), Some(step), "{what}: {methods}");
        assert_eq!(settlement.await.observations.unwrap().len(), 1, "{what}");
    };
    let mut attempts = Vec::new();
    for begin in Begin::ALL {
        for step in begin.steps() {
            for fault in ["NATIVE_SILENT_METHOD", "NATIVE_WRONG_ID"] {
                attempts.push(attempt(begin, step, fault));
            }
        }
    }
    futures_util::future::join_all(attempts).await;
}

/// Stopping a run whose turn was accepted tells native once which turn of which session to stop.
#[tokio::test]
async fn a_stopped_turn_is_interrupted_once_by_its_own_names() {
    for begin in Begin::EACH_OPERATION {
        for cancels in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (log, methods) = (dir.path().join("interrupt"), dir.path().join("methods"));
            let mut config = scripted(
                begin,
                &[("item/agentMessage/delta", delta("owned", "turn", "started"))],
            );
            config.env.extend([
                ("NATIVE_INTERRUPT_LOG".into(), log.display().to_string()),
                ("NATIVE_METHOD_LOG".into(), methods.display().to_string()),
            ]);
            let mut request = request(begin);
            let limit = if cancels { 30_000 } else { 900 };
            request.timeout = Some(Duration::from_millis(limit));
            let run = CodexBackend::new(config)
                .run_control(request)
                .await
                .unwrap();
            let settlement = run.cancel.process_settlement().unwrap();
            let mut events = run.handle.events;
            let reads = async {
                while let Some(event) = events.next().await {
                    if cancels && event.text.as_deref() == Some("started") {
                        run.cancel.cancel();
                    }
                }
            };
            let (_, completion) = tokio::join!(reads, run.handle.completion);
            let expected = match cancels {
                true => "backend error: cancelled",
                false => {
                    "backend error: codex backend error: timeout (details redacted when unsafe)"
                }
            };
            assert_eq!(completion.unwrap_err().to_string(), expected, "{begin:?}");
            let interrupt = std::fs::read_to_string(log).unwrap();
            let interrupt: Value = serde_json::from_str(&interrupt).unwrap();
            assert_eq!(interrupt, json!({"threadId":"owned","turnId":"turn"}));
            let methods = std::fs::read_to_string(methods).unwrap();
            assert_eq!(methods.matches("turn/interrupt").count(), 1, "{methods}");
            let exits = settlement.await.observations.unwrap();
            assert!(exits.len() == 1 && exits[0].status.is_some());
        }
    }
}
