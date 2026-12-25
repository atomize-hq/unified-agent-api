#![cfg(feature = "codex")]
use agent_api::{
    backends,
    backends::codex::{
        CodexBackend, CodexBackendConfig, CodexInteractionError, CodexInteractionReply,
    },
    AgentWrapperBackend, AgentWrapperError, AgentWrapperEventKind, AgentWrapperRunRequest,
};
use futures_util::StreamExt;
use serde_json::json;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

#[path = "codex_native_bridge/support.rs"]
mod support;
use support::{backend, config, request, Begin};

/// The server refuses any other request than the one that begins this kind of run.
async fn route(begins: [Begin; 2]) {
    for begin in begins {
        let run = backend(begin, "").run(request(begin)).await.unwrap();
        let events = tokio::spawn(run.events.collect::<Vec<_>>());
        let completion = run.completion.await.unwrap();
        assert!(completion.status.success());
        assert_eq!(completion.data.unwrap()["session"]["id"], "owned");
        let events = events.await.unwrap();
        let announced = events
            .iter()
            .filter(|e| {
                e.kind == AgentWrapperEventKind::Status
                    && e.data
                        .as_ref()
                        .is_some_and(|d| d["session"]["id"] == "owned")
            })
            .count();
        assert_eq!(announced, 1, "{begin:?}: {events:?}");
        assert!(
            events
                .iter()
                .any(|e| e.text.as_deref() == Some("native final")),
            "{begin:?}: {events:?}"
        );
    }
}
#[tokio::test]
async fn interactive_initial_uses_native_route() {
    route([Begin::Initial; 2]).await;
}
#[tokio::test]
async fn interactive_resume_uses_native_route() {
    route([Begin::ResumeLast, Begin::ResumeId]).await;
}
#[tokio::test]
async fn interactive_fork_uses_native_route() {
    route([Begin::ForkLast, Begin::ForkId]).await;
}

/// Keeping the event stream holds the result back, also once the server itself has ended.
#[tokio::test]
async fn completion_waits_for_the_kept_event_stream() {
    for begin in Begin::EACH_OPERATION {
        let run = backend(begin, "")
            .run_control(request(begin))
            .await
            .unwrap();
        let (events, mut completion) = (run.handle.events, run.handle.completion);
        let ended = run.cancel.process_settlement().unwrap();
        tokio::time::timeout(Duration::from_secs(5), ended)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_millis(200), &mut completion)
            .await
            .expect_err("the result arrived before its events were read");
        assert!(!events.collect::<Vec<_>>().await.is_empty(), "{begin:?}");
        let result = tokio::time::timeout(Duration::from_secs(5), completion)
            .await
            .unwrap();
        assert!(result.unwrap().status.success(), "{begin:?}");
    }
}
/// The two requests differ in the type of their id and in what they propose. Each gets its own answer.
#[tokio::test]
async fn file_context_complete_original_and_ordered_for_two_typed_ids() {
    for begin in Begin::EACH_OPERATION {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        let backend = backend(begin, "file_two").with_interaction_handler(move |request| {
            assert_eq!(request.method, "item/fileChange/requestApproval");
            let id = request.params["itemId"].as_str().unwrap().to_owned();
            assert_eq!(
                request.params,
                json!({"threadId":"owned","turnId":"turn","itemId":id,"startedAtMs":0})
            );
            let context = request.item_context.unwrap();
            assert_eq!(context["id"], id);
            let diff = "@@ -1 +1 @@\n-old\n+新\n";
            let (second, decision) = match id.as_str() {
                "file" => ("second", "acceptForSession"),
                _ => ("for-second", "decline"),
            };
            assert_eq!(
                context["changes"],
                json!([
                    {"path":"秘密/é.txt","kind":{"type":"update","move_path":"新.txt"},"diff":diff},
                    {"path":second,"kind":{"type":"add"},"diff":"+line\n"}
                ])
            );
            seen.lock().unwrap().push(id);
            async move {
                Ok(CodexInteractionReply::Result(
                    json!({ "decision": decision }),
                ))
            }
        });
        let run = backend.run(request(begin)).await.unwrap();
        let events = tokio::spawn(run.events.collect::<Vec<_>>());
        assert!(run.completion.await.unwrap().status.success());
        assert_eq!(*asked.lock().unwrap(), ["file", "second"], "{begin:?}");
        let rendered = format!("{:?}", events.await.unwrap());
        assert!(!rendered.contains("秘密"));
        assert!(!rendered.contains("+新"));
    }
}
#[tokio::test]
async fn standalone_mcp_absent_null_and_early_reply_before_turn_ack() {
    for begin in Begin::EACH_OPERATION {
        for scenario in [
            "mcp_absent",
            "mcp_null",
            "mcp_early_absent",
            "mcp_early_null",
            "mcp_scoped",
        ] {
            let scenario = scenario.to_string();
            let expected = scenario.clone();
            let backend = backend(begin, &scenario).with_interaction_handler(move |request| {
                let expected = expected.clone();
                async move {
                    assert_eq!(request.method, "mcpServer/elicitation/request");
                    assert!(request.item_context.is_none());
                    if expected.contains("null") {
                        assert_eq!(request.params.get("turnId"), Some(&serde_json::Value::Null));
                    } else if !expected.contains("scoped") {
                        assert!(request.params.get("turnId").is_none());
                    }
                    Ok(CodexInteractionReply::Result(json!({"action":"decline"})))
                }
            });
            let run = backend.run(request(begin)).await.unwrap();
            drop(run.events);
            assert!(
                run.completion.await.unwrap().status.success(),
                "{begin:?} {scenario}"
            );
        }
    }
}
#[tokio::test]
async fn missing_malformed_oversize_wrong_scope_context_never_calls_host() {
    for begin in Begin::EACH_OPERATION {
        for scenario in [
            "file_missing",
            "file_missing_late",
            "file_prior_completed",
            "file_wrong_item",
            "file_context_thread",
            "file_context_turn",
            "mcp_early_thread_fail",
            "file_malformed",
            "file_wrong_turn",
            "file_oversize",
            "mcp_wrong_null",
        ] {
            let calls = Arc::new(AtomicUsize::new(0));
            let count = calls.clone();
            let backend = backend(begin, scenario).with_interaction_handler(move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                async {
                    panic!("invalid context reached host");
                    #[allow(unreachable_code)]
                    Ok(CodexInteractionReply::Unsupported)
                }
            });
            let run = backend.run(request(begin)).await.unwrap();
            drop(run.events);
            let err = run.completion.await.unwrap_err().to_string();
            // Native itself refuses the session in one case. In the others the wrapper refuses for an
            // application that was never asked.
            let refusal = match scenario {
                "mcp_early_thread_fail" => "backend error: codex app-server rpc error",
                _ => "backend error: approval required",
            };
            assert_eq!(err.split(';').next(), Some(refusal), "{begin:?} {scenario}");
            assert!(!err.contains("秘密"));
            assert!(!err.contains("private"));
            assert_eq!(calls.load(Ordering::SeqCst), 0, "{begin:?} {scenario}");
        }
    }
}
#[tokio::test]
async fn no_handler_and_host_failures_refuse_without_granting() {
    for begin in Begin::EACH_OPERATION {
        let run = backend(begin, "file").run(request(begin)).await.unwrap();
        drop(run.events);
        assert!(run
            .completion
            .await
            .unwrap_err()
            .to_string()
            .contains("approval required"));
        for mode in 0..5 {
            let backend = backend(begin, "file").with_interaction_handler(move |_| {
                if mode == 0 {
                    panic!("sync secret");
                }
                async move {
                    match mode {
                        1 => panic!("async secret"),
                        2 => Err(CodexInteractionError::new()),
                        3 => Ok(CodexInteractionReply::Result(
                            json!({"decision":"invented"}),
                        )),
                        _ => Ok(CodexInteractionReply::Unsupported),
                    }
                }
            });
            let run = backend.run(request(begin)).await.unwrap();
            drop(run.events);
            assert!(run
                .completion
                .await
                .unwrap_err()
                .to_string()
                .contains("approval required"));
        }
    }
}

#[cfg(unix)]
#[path = "codex_native_bridge/invalidation.rs"]
mod invalidation;
#[tokio::test]
async fn all_native_methods_preserve_structured_decisions() {
    for begin in Begin::EACH_OPERATION {
        for scenario in ["command", "permissions", "user_input"] {
            let backend = backend(begin, scenario).with_interaction_handler(|request| async move {
                assert!(request.item_context.is_none());
                let response = match request.method.as_str() {
                    "item/commandExecution/requestApproval" => {
                        json!({"decision":"acceptForSession"})
                    }
                    "item/permissions/requestApproval" => {
                        json!({"permissions":{"network":{"enabled":false}},"scope":"turn"})
                    }
                    "item/tool/requestUserInput" => json!({"answers":{"q":{"answers":["a","b"]}}}),
                    other => panic!("unexpected interaction {other}"),
                };
                Ok(CodexInteractionReply::Result(response))
            });
            let run = backend.run(request(begin)).await.unwrap();
            drop(run.events);
            assert!(run.completion.await.unwrap().status.success());
        }
    }
}
#[tokio::test]
async fn native_initial_resume_fork_policy_matrix_and_model_precedence() {
    // Between them the two full sets ask for both values of every switch.
    let granular = json!({"granular":{"sandbox_approval":true,"rules":false,"mcp_elicitations":true,"request_permissions":false,"skill_approval":false}});
    let opposite = json!({"granular":{"sandbox_approval":false,"rules":true,"mcp_elicitations":false,"request_permissions":true,"skill_approval":true}});
    for begin in Begin::ALL {
        for policy in [
            None,
            Some(json!("never")),
            Some(json!("untrusted")),
            Some(json!("on-request")),
            Some(granular.clone()),
            Some(opposite.clone()),
            Some(
                json!({"granular":{"sandbox_approval":false,"rules":true,"mcp_elicitations":false}}),
            ),
        ] {
            // Without one, a new session gets what Codex uses when nobody marked the folder. A resumed or
            // forked session keeps its own.
            let expected = match (&policy, begin) {
                (Some(policy), _) => policy.clone(),
                (None, Begin::Initial) => json!("on-request"),
                (None, _) => serde_json::Value::Null,
            };
            let mut config = config(begin, "");
            config
                .env
                .insert("NATIVE_POLICY".into(), expected.to_string());
            let backend = CodexBackend::new(config);
            let mut request = request(begin);
            request
                .extensions
                .remove("backend.codex.exec.approval_policy");
            if let Some(policy) = policy {
                request
                    .extensions
                    .insert("backend.codex.exec.approval_policy".into(), policy);
            }
            let run = backend.run(request).await.unwrap();
            drop(run.events);
            let completion = run.completion.await.unwrap();
            assert_eq!(completion.final_text.as_deref(), Some("native final"));
        }
    }
    for begin in Begin::ALL {
        for request_model in [None, Some("gpt-5.1-request")] {
            // Without a model in the request a fork is sent none, see `limits.rs`.
            if begin.is_fork() && request_model.is_none() {
                continue;
            }
            let mut config = config(begin, "");
            config.model = Some("gpt-5-backend".into());
            config.env.insert(
                "NATIVE_MODEL".into(),
                request_model.unwrap_or("gpt-5-backend").into(),
            );
            let mut request = request(begin);
            if let Some(model) = request_model {
                request
                    .extensions
                    .insert("agent_api.config.model.v1".into(), json!(model));
            }
            let run = CodexBackend::new(config).run(request).await.unwrap();
            drop(run.events);
            assert!(run.completion.await.unwrap().status.success());
        }
    }
}

#[tokio::test]
async fn exact_combined_delivery_and_context_count_bounds() {
    for begin in Begin::EACH_OPERATION {
        for (scenario, success) in [
            ("file_combined_exact", true),
            ("file_combined_over", false),
            ("file_count_16", true),
            ("file_count_17", false),
            ("file_aggregate", false),
        ] {
            let calls = Arc::new(AtomicUsize::new(0));
            let count = calls.clone();
            let backend = backend(begin, scenario).with_interaction_handler(move |_| {
                let count = count.clone();
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    Ok(CodexInteractionReply::Result(
                        json!({"decision":"acceptForSession"}),
                    ))
                }
            });
            let run = backend.run(request(begin)).await.unwrap();
            drop(run.events);
            let completion = run.completion.await;
            let failure = completion.err().map(|error| error.to_string());
            let reason = failure.as_deref().and_then(|error| error.split(';').next());
            let expected = (!success).then_some("backend error: approval required");
            assert_eq!(reason, expected, "{begin:?} {scenario}: {failure:?}");
            assert_eq!(calls.load(Ordering::SeqCst), usize::from(success));
        }
    }
}
#[tokio::test]
async fn native_roots_cwd_home_env_sandbox_preserve_existing_settings() {
    for begin in Begin::ALL {
        for profile in ["legacy", "default", "requirement"] {
            for sandbox in ["workspace-write", "read-only", "danger-full-access"] {
                let dir = tempfile::tempdir().unwrap();
                let extra = dir.path().join("extra");
                std::fs::create_dir(&extra).unwrap();
                let home = dir.path().join("home");
                let cwd = dir.path().to_path_buf();
                let mut roots = vec![cwd.display().to_string(), extra.display().to_string()];
                if profile == "legacy" {
                    roots.push("/ambient".into());
                }
                let mut config = config(begin, "");
                config.allow_external_sandbox_exec = true;
                config.codex_home = Some(home.clone());
                config.default_working_dir = Some(cwd.clone());
                config.env.extend([
                    ("NATIVE_ROOTS".into(), json!(roots).to_string()),
                    ("NATIVE_CWD".into(), cwd.display().to_string()),
                    ("NATIVE_SANDBOX".into(), sandbox.into()),
                    ("NATIVE_EXPECT_HOME".into(), home.display().to_string()),
                    ("NATIVE_EXPECT_ENV".into(), "request".into()),
                    ("ENV_PROBE".into(), "backend".into()),
                ]);
                if profile == "default" {
                    config
                        .env
                        .insert("NATIVE_PROFILE".into(), "workspace".into());
                }
                if profile == "requirement" {
                    config
                        .env
                        .insert("NATIVE_ALLOWED_PROFILE".into(), "true".into());
                }
                let backend = CodexBackend::new(config);
                let mut request = request(begin);
                request.env.insert("ENV_PROBE".into(), "request".into());
                request.extensions.insert(
                    "agent_api.exec.add_dirs.v1".into(),
                    json!({"dirs":["extra", "extra"]}),
                );
                request
                    .extensions
                    .insert("backend.codex.exec.sandbox_mode".into(), json!(sandbox));
                let run = backend.run(request).await.unwrap();
                drop(run.events);
                assert!(run.completion.await.unwrap().status.success());
            }
        }
    }
}

#[tokio::test]
async fn current_roots_are_supplied_without_add_dirs_and_request_home_wins() {
    for begin in Begin::ALL {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_path_buf();
        let home = cwd.join("request-home");
        std::fs::create_dir(&home).unwrap();
        let mut config = config(begin, "");
        config.codex_home = Some(cwd.join("configured-home"));
        config.default_working_dir = Some(cwd.clone());
        // A fork that asks for no folders keeps its source's, so none are sent for it.
        let roots = if begin.is_fork() {
            serde_json::Value::Null
        } else {
            json!([cwd.display().to_string(), "/ambient"])
        };
        config.env.extend([
            (
                "CODEX_HOME".into(),
                cwd.join("backend-env-home").display().to_string(),
            ),
            ("NATIVE_ROOTS".into(), roots.to_string()),
            ("NATIVE_EXPECT_HOME".into(), home.display().to_string()),
        ]);
        let backend = CodexBackend::new(config);
        let mut request = request(begin);
        request
            .env
            .insert("CODEX_HOME".into(), home.display().to_string());
        let run = backend.run(request).await.unwrap();
        drop(run.events);
        assert!(run.completion.await.unwrap().status.success());
    }
}
#[tokio::test]
async fn granular_invalid_fields_and_noninteractive_contradictions_are_rejected() {
    // Each is one change away from a valid policy: one required member is missing or no boolean, or
    // one more member is unknown or no boolean.
    let valid = json!({"sandbox_approval":true,"rules":true,"mcp_elicitations":true});
    let mut policies = Vec::new();
    for required in ["sandbox_approval", "rules", "mcp_elicitations"] {
        let mut without = valid.clone();
        without.as_object_mut().unwrap().remove(required);
        let mut other = valid.clone();
        other[required] = json!("secret");
        policies.extend([without, other]);
    }
    for (member, value) in [
        ("unknown", json!("secret")),
        ("unknown", json!(true)),
        ("skill_approval", json!(1)),
        ("request_permissions", json!(null)),
    ] {
        let mut more = valid.clone();
        more[member] = value;
        policies.push(more);
    }
    for begin in Begin::ALL {
        for policy in &policies {
            let policy = json!({ "granular": policy });
            let mut request = request(begin);
            request
                .extensions
                .insert("backend.codex.exec.approval_policy".into(), policy);
            let err = match backend(begin, "").run(request).await {
                Ok(_) => panic!("malformed granular accepted"),
                Err(error) => error,
            };
            assert!(!err.to_string().contains("secret"));
        }
        let mut request = request(begin);
        request
            .extensions
            .insert("agent_api.exec.non_interactive".into(), json!(true));
        request.extensions.insert(
            "backend.codex.exec.approval_policy".into(),
            json!({"granular":{"sandbox_approval":true,"rules":true,"mcp_elicitations":true}}),
        );
        assert!(backend(begin, "").run(request).await.is_err());
    }
}

#[tokio::test]
async fn final_text_uses_completed_native_message_phase() {
    for begin in Begin::EACH_OPERATION {
        for (scenario, expected) in [
            ("phase_commentary", None),
            ("phase_legacy", Some("native final")),
        ] {
            let run = backend(begin, scenario).run(request(begin)).await.unwrap();
            drop(run.events);
            assert_eq!(
                run.completion.await.unwrap().final_text.as_deref(),
                expected
            );
        }
    }
}
#[cfg(unix)]
#[tokio::test]
async fn identical_context_repeat_preserves_pending_snapshot() {
    use std::{
        io::{Read, Write},
        os::unix::net::UnixListener,
        sync::Mutex,
    };
    use tokio::sync::oneshot;
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("gate");
    let listener = UnixListener::bind(&socket).unwrap();
    let _wake = support::WakeGate(socket.clone());
    let gate = tokio::task::spawn_blocking(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut ready = [0; 5];
        stream.read_exact(&mut ready).unwrap();
        stream
    });
    let (ready_tx, ready_rx) = oneshot::channel();
    let ready = Arc::new(Mutex::new(Some(ready_tx)));
    let (observed_tx, observed_rx) = oneshot::channel();
    let observed = Arc::new(Mutex::new(Some(observed_tx)));
    let (reply_tx, reply_rx) = oneshot::channel::<()>();
    let reply = Arc::new(Mutex::new(Some(reply_rx)));
    let begin = Begin::Initial;
    let mut config = config(begin, "file_identical");
    config
        .env
        .insert("NATIVE_GATE".into(), socket.display().to_string());
    let backend = CodexBackend::new(config).with_interaction_handler(move |request| {
        let ready = ready.clone();
        let observed = observed.clone();
        let reply = reply.clone();
        async move {
            if request.method == "mcpServer/elicitation/request" {
                let _ = observed.lock().unwrap().take().unwrap().send(());
                return Ok(CodexInteractionReply::Result(json!({"action":"decline"})));
            }
            let receiver = reply.lock().unwrap().take().unwrap();
            let _ = ready.lock().unwrap().take().unwrap().send(());
            receiver.await.unwrap();
            Ok(CodexInteractionReply::Result(
                json!({"decision":"acceptForSession"}),
            ))
        }
    });
    let run = backend.run(request(begin)).await.unwrap();
    drop(run.events);
    tokio::time::timeout(Duration::from_secs(3), ready_rx)
        .await
        .unwrap()
        .unwrap();
    let mut gate = gate.await.unwrap();
    gate.write_all(b"x").unwrap();
    tokio::time::timeout(Duration::from_secs(3), observed_rx)
        .await
        .unwrap()
        .unwrap();
    reply_tx.send(()).unwrap();
    assert!(run.completion.await.unwrap().status.success());
}

#[tokio::test]
async fn legacy_on_failure_is_forwarded_and_actual_native_rejection_is_truthful() {
    for begin in Begin::EACH_OPERATION {
        for rejects in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("policy");
            let scenario = if rejects { "policy_reject" } else { "" };
            let mut config = config(begin, scenario);
            config.env.extend([
                ("NATIVE_POLICY".into(), json!("on-failure").to_string()),
                ("NATIVE_POLICY_LOG".into(), log.display().to_string()),
            ]);
            let backend = CodexBackend::new(config);
            let mut request = request(begin);
            request.extensions.insert(
                "backend.codex.exec.approval_policy".into(),
                json!("on-failure"),
            );
            let run = backend.run(request).await.unwrap();
            drop(run.events);
            let completion = run.completion.await;
            assert_eq!(std::fs::read_to_string(log).unwrap(), "\"on-failure\"");
            if rejects {
                assert_eq!(
                    completion.unwrap_err().to_string(),
                    "backend error: codex native approval policy unsupported (details redacted)"
                );
            } else {
                assert!(completion.unwrap().status.success());
            }
        }
    }
}

/// Both connections use the same ids at the same time. Each has its own proposal, answer and output.
#[tokio::test]
async fn overlapping_native_ids_on_two_owned_connections_remain_independent() {
    for begin in Begin::EACH_OPERATION {
        let barrier = Arc::new(tokio::sync::Barrier::new(3));
        let start = |tag: &'static str, decision: &'static str| {
            let barrier = barrier.clone();
            let mut config = config(begin, "file");
            config.env.extend([
                ("NATIVE_TAG".into(), tag.into()),
                ("NATIVE_DECISION".into(), decision.into()),
            ]);
            let calls = Arc::new(AtomicUsize::new(0));
            let count = calls.clone();
            let backend = CodexBackend::new(config).with_interaction_handler(move |request| {
                let barrier = barrier.clone();
                count.fetch_add(1, Ordering::SeqCst);
                async move {
                    assert_eq!(request.params["itemId"], "file");
                    let changes = &request.item_context.unwrap()["changes"];
                    assert_eq!(changes[1]["path"], tag);
                    barrier.wait().await;
                    Ok(CodexInteractionReply::Result(
                        json!({ "decision": decision }),
                    ))
                }
            });
            async move {
                let run = backend.run(request(begin)).await.unwrap();
                let (events, completion) =
                    tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
                assert!(completion.unwrap().status.success(), "{begin:?} {tag}");
                assert_eq!(calls.load(Ordering::SeqCst), 1);
                let text: String = events.into_iter().filter_map(|e| e.text).collect();
                assert_eq!(text, tag, "{begin:?}");
            }
        };
        let both = async { tokio::time::timeout(Duration::from_secs(3), barrier.wait()).await };
        let (_, _, both) = tokio::join!(
            start("for-a", "acceptForSession"),
            start("for-b", "decline"),
            both
        );
        both.unwrap();
    }
}
#[tokio::test]
async fn handler_registration_alone_keeps_unattended_exec_route() {
    let backend = CodexBackend::new(CodexBackendConfig {
        binary: Some(env!("CARGO_BIN_EXE_fake_codex_stream_exec_scenarios_agent_api").into()),
        ..Default::default()
    })
    .with_interaction_handler(|_| async {
        panic!("unattended run called host");
        #[allow(unreachable_code)]
        Ok(CodexInteractionReply::Unsupported)
    });
    let run = backend
        .run(AgentWrapperRunRequest {
            prompt: "hello".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    drop(run.events);
    assert!(run.completion.await.unwrap().status.success());
}

#[path = "codex_native_bridge/environment.rs"]
mod environment;

#[cfg(unix)]
#[path = "codex_native_bridge/queued_reply.rs"]
mod queued_reply;

#[path = "codex_native_bridge/connection.rs"]
mod connection;
#[path = "codex_native_bridge/default_approval.rs"]
mod default_approval;
#[path = "codex_native_bridge/identity.rs"]
mod identity;
#[path = "codex_native_bridge/left_behind.rs"]
mod left_behind;
#[path = "codex_native_bridge/limits.rs"]
mod limits;
#[path = "codex_native_bridge/policy_validation.rs"]
mod policy_validation;
#[path = "codex_native_bridge/protocol.rs"]
mod protocol;
#[path = "codex_native_bridge/setup.rs"]
mod setup;
#[path = "codex_native_bridge/slow_reader.rs"]
mod slow_reader;
