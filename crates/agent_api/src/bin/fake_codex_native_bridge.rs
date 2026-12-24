//! Pinned native protocol fixture. No model, network or credentials are used.
use serde_json::{json, Value};
use std::{
    env,
    io::{self, BufRead, Read, Write},
};
fn emit(out: &mut impl Write, value: Value) {
    writeln!(out, "{value}").unwrap();
    out.flush().unwrap();
}
/// Each proposed change names its own item, or the one run a test gave a name to.
fn context(id: &str) -> Value {
    let second = match env::var("NATIVE_TAG") {
        Ok(tag) => tag,
        Err(_) if id == "second" => "for-second".into(),
        Err(_) => "second".into(),
    };
    json!({"id":id,"type":"fileChange","status":"inProgress","changes":[{"path":"秘密/é.txt","kind":{"type":"update","move_path":"新.txt"},"diff":"@@ -1 +1 @@\n-old\n+新\n"},{"path":second,"kind":{"type":"add"},"diff":"+line\n"}]})
}
fn notification(out: &mut impl Write, method: &str, params: Value) {
    emit(out, json!({"method":method,"params":params}));
}
fn complete(out: &mut impl Write) {
    notification(
        out,
        "turn/completed",
        json!({"threadId":"owned","turn":{"id":"turn","status":"completed","items":[]}}),
    );
}
fn request(out: &mut impl Write, id: Value, method: &str, params: Value) {
    emit(out, json!({"id":id,"method":method,"params":params}));
}
fn mcp(scenario: &str) -> Value {
    let mut params = json!({"threadId":"owned","serverName":"example","mode":"url","message":"Native question","elicitationId":"e","url":"https://example.invalid/approve"});
    if scenario.contains("null") {
        params["turnId"] = Value::Null;
    }
    if scenario.contains("scoped") {
        params["turnId"] = json!("turn");
    }
    if scenario.contains("wrong") {
        params["threadId"] = json!("other");
    }
    params
}
fn source() -> String {
    env::var("NATIVE_SOURCE").unwrap_or("source".into())
}
/// The session every answer names.
fn child() -> String {
    env::var("NATIVE_CHILD").unwrap_or("owned".into())
}
/// Native gets the policy with the session and again with the turn, and both must be the caller's.
fn check_policy(params: &Value) {
    let expected = env::var("NATIVE_POLICY")
        .ok()
        .map(|value| serde_json::from_str::<Value>(&value).unwrap())
        .unwrap_or(json!("on-request"));
    let expected = Some(&expected).filter(|policy| !policy.is_null());
    assert_eq!(params.get("approvalPolicy"), expected);
}
fn is_begin(method: &str) -> bool {
    matches!(method, "thread/start" | "thread/resume" | "thread/fork")
}
fn main() {
    if let Ok(marker) = env::var("NATIVE_SPAWN_MARKER") {
        std::fs::write(marker, std::process::id().to_string()).unwrap();
    }
    assert!(
        env::args().any(|arg| arg == "app-server"),
        "native route required"
    );
    let scenario = env::var("NATIVE_SCENARIO").unwrap_or_default();
    let mut out = io::stdout().lock();
    let mut turn_ack = None;
    let mut responses = 0;
    let mut input = io::stdin().lock();
    let mut line = String::new();
    // A client that skips a step, repeats one or asks for another kind of session is refused here.
    let mut seen: Vec<String> = Vec::new();
    while input.read_line(&mut line).unwrap() != 0 {
        let msg: Value = serde_json::from_str(&line).unwrap();
        line.clear();
        let method = msg["method"].as_str().unwrap_or("");
        let named = |variable: &str| env::var(variable).is_ok_and(|name| name == method);
        let another = json!("another request");
        let id = if named("NATIVE_WRONG_ID") {
            &another
        } else {
            &msg["id"]
        };
        let params = &msg["params"];
        if named("NATIVE_SLOW_METHOD") {
            let wait = env::var("NATIVE_SLOW_MS").map_or(3500, |ms| ms.parse().unwrap());
            std::thread::sleep(std::time::Duration::from_millis(wait));
        }
        let before = |step: &str| seen.iter().filter(|m| *m == step).count();
        if matches!(method, "thread/start" | "thread/resume" | "thread/fork") {
            // 0.156.1 is ready once `initialize` is answered; no `initialized` notice is required.
            assert_eq!(before("initialize"), 1);
            assert_eq!(seen.iter().filter(|m| is_begin(m)).count(), 0);
            if let Ok(begin) = env::var("NATIVE_BEGIN") {
                assert_eq!(method, begin, "another kind of session was requested");
            }
        }
        if method == "turn/start" {
            assert_eq!(seen.iter().filter(|m| is_begin(m)).count(), 1);
            assert_eq!(before("turn/start"), 0);
        }
        seen.push(method.into());
        if let Ok(path) = env::var("NATIVE_METHOD_LOG") {
            std::fs::write(path, seen.join("\n")).unwrap();
        }
        if named("NATIVE_SILENT_METHOD") {
            continue;
        }
        // Asked while this request is still open. Native would answer it after the decision.
        if named("NATIVE_ASK_AT") {
            request(
                &mut out,
                json!(7),
                "item/fileChange/requestApproval",
                json!({"threadId":"owned","turnId":"turn","itemId":"file","startedAtMs":0,"reason":"SECRET"}),
            );
            continue;
        }
        if named("NATIVE_REFUSE_AT") {
            let error = json!({"code":-32600,"message":"SECRET"});
            emit(&mut out, json!({"id":id,"error":error}));
            continue;
        }
        // The connection ends instead of the answer, right after something else was said.
        if named("NATIVE_EXIT_AT") {
            notification(&mut out, "thread/started", json!({"threadId":"owned"}));
            break;
        }
        // Nobody can read what comes instead of the answer.
        if named("NATIVE_GARBLE_AT") {
            writeln!(out, "SECRET {{").unwrap();
            out.flush().unwrap();
            continue;
        }
        if env::var_os("NATIVE_NO_MODEL").is_some() {
            assert!(params["model"].is_null(), "a model was sent");
        }
        match method {
            "initialize" => emit(&mut out, json!({"id":id,"result":{"ready":true}})),
            "config/read" => {
                assert_eq!(params["includeLayers"], false);
                if let Ok(expected) = env::var("NATIVE_CWD") {
                    assert_eq!(params["cwd"], expected);
                    assert_eq!(
                        env::current_dir().unwrap().to_str(),
                        Some(expected.as_str())
                    );
                }
                let profile = env::var("NATIVE_PROFILE").ok();
                emit(
                    &mut out,
                    json!({"id":id,"result":{"config":{"default_permissions":profile,"sandbox_workspace_write":{"writable_roots":["/ambient"]}},"origins":{}}}),
                );
            }
            "configRequirements/read" => emit(
                &mut out,
                json!({"id":id,"result":{"requirements":if env::var("NATIVE_ALLOWED_PROFILE").is_ok(){json!({"allowedPermissionProfiles":{"workspace":true}})}else{Value::Null}}}),
            ),
            "thread/list" => emit(
                &mut out,
                json!({"id":id,"result":{"data":[
                    {"id":"older","cwd":params["cwd"],"createdAt":1,"updatedAt":1},
                    {"id":"of-another-folder","cwd":"/","createdAt":1,"updatedAt":8},
                    {"id":"of-no-folder","createdAt":1,"updatedAt":9},
                    {"id":source(),"cwd":params["cwd"],"createdAt":1,"updatedAt":2}
                ],"nextCursor":null}}),
            ),
            "thread/start" | "thread/resume" | "thread/fork" => {
                if method != "thread/start" {
                    assert_eq!(params["threadId"], source());
                }
                if env::var_os("NATIVE_NO_ROLLOUT").is_some() {
                    let id_text = params["threadId"].as_str().unwrap_or_default();
                    emit(
                        &mut out,
                        json!({"id":id,"error":{"code":-32600,"message":format!("no rollout found for thread id {id_text}")}}),
                    );
                    continue;
                }
                if let Ok(expected) = env::var("NATIVE_ROOTS") {
                    assert_eq!(
                        params["runtimeWorkspaceRoots"],
                        serde_json::from_str::<Value>(&expected).unwrap()
                    );
                }
                if let Ok(expected) = env::var("NATIVE_SANDBOX") {
                    assert_eq!(params["sandbox"], expected);
                }
                if let Ok(expected) = env::var("NATIVE_EXPECT_HOME") {
                    assert_eq!(env::var("CODEX_HOME").unwrap(), expected);
                    assert!(
                        std::path::Path::new(&expected).is_dir(),
                        "native requires an existing configured home"
                    );
                }
                if let Ok(expected) = env::var("NATIVE_EXPECT_ENV") {
                    assert_eq!(env::var("ENV_PROBE").unwrap(), expected);
                }
                assert!(params.get("approvalsReviewer").is_none());
                if let Ok(path) = env::var("NATIVE_POLICY_LOG") {
                    std::fs::write(path, params["approvalPolicy"].to_string()).unwrap();
                }
                if scenario == "policy_reject" {
                    emit(
                        &mut out,
                        json!({"id":id,"error":{"code":-32600,"message":"unknown variant on-failure SECRET"}}),
                    );
                    continue;
                }
                check_policy(params);
                if let Ok(model) = env::var("NATIVE_MODEL") {
                    assert_eq!(params["model"], model);
                    assert_eq!(params["config"]["model_reasoning_effort"], "medium");
                }
                if scenario.contains("mcp_early") {
                    request(
                        &mut out,
                        json!("mcp"),
                        "mcpServer/elicitation/request",
                        mcp(&scenario),
                    );
                }
                if scenario.contains("thread_fail") {
                    emit(
                        &mut out,
                        json!({"id":id,"error":{"code":-32000,"message":"private"}}),
                    );
                } else if scenario == "malformed_thread" {
                    emit(&mut out, json!({"id":id,"result":{"thread":{"private":1}}}));
                } else {
                    emit(
                        &mut out,
                        json!({"id":id,"result":{"thread":{"id":child()}}}),
                    );
                }
            }
            "turn/start" => {
                assert_eq!(params["threadId"], child());
                check_policy(params);
                let ack = json!({"id":id,"result":{"turn":{"id":"turn","status":"inProgress","items":[]}}});
                if scenario.contains("mcp") {
                    turn_ack = Some(ack);
                    if !scenario.contains("early") {
                        request(
                            &mut out,
                            json!("mcp"),
                            "mcpServer/elicitation/request",
                            mcp(&scenario),
                        );
                    }
                    if scenario.contains("resolved")
                        || scenario.contains("terminal")
                        || scenario.contains("closed")
                        || scenario.contains("replacement")
                        || scenario.contains("disconnect")
                    {
                        gate();
                        if scenario.contains("closed") {
                            notification(&mut out, "thread/closed", json!({"threadId":"owned"}));
                        } else if scenario.contains("disconnect") {
                            break;
                        } else {
                            if scenario.contains("resolved") {
                                notification(
                                    &mut out,
                                    "serverRequest/resolved",
                                    json!({"threadId":"owned","requestId":"mcp"}),
                                );
                            }
                            emit(&mut out, turn_ack.take().unwrap());
                            complete(&mut out);
                        }
                    }
                    if scenario.contains("scoped") {
                        emit(&mut out, turn_ack.take().unwrap());
                    }
                } else if scenario == "queued_completion" {
                    emit(&mut out, ack);
                    queued_completion(&mut out, &mut input);
                } else if scenario.starts_with("file") {
                    if scenario.contains("output") {
                        emit(&mut out, ack.clone());
                        for _ in 0..if scenario.contains("overflow") {
                            1000
                        } else {
                            48
                        } {
                            notification(
                                &mut out,
                                "item/agentMessage/delta",
                                json!({"threadId":"owned","turnId":"turn","delta":"text"}),
                            );
                        }
                    }
                    let mut item = context("file");
                    if scenario.contains("combined") {
                        item["changes"][0]["diff"] = json!("");
                        let delivery = json!({"method":"item/fileChange/requestApproval","params":{"threadId":"owned","turnId":"turn","itemId":"file","startedAtMs":0},"item_context":item});
                        let length = 1024 * 1024 - delivery.to_string().len()
                            + usize::from(scenario.contains("over"));
                        item["changes"][0]["diff"] = json!("a".repeat(length));
                    }
                    if scenario.contains("count") {
                        let count = if scenario.contains("17") { 17 } else { 16 };
                        for index in 1..count {
                            notification(
                                &mut out,
                                "item/started",
                                json!({"threadId":"owned","turnId":"turn","item":context(&format!("extra-{index}"))}),
                            );
                        }
                    }
                    if scenario.contains("aggregate") {
                        item["changes"][0]["diff"] = json!("a".repeat(1024 * 1024 - 1024));
                        for index in 1..16 {
                            let mut extra = item.clone();
                            extra["id"] = json!(format!("extra-{index}"));
                            notification(
                                &mut out,
                                "item/started",
                                json!({"threadId":"owned","turnId":"turn","item":extra}),
                            );
                        }
                    }
                    if scenario.contains("oversize") {
                        item["changes"][0]["diff"] = json!("s".repeat(1024 * 1024));
                    }
                    if scenario.contains("malformed") {
                        item["changes"][0]["kind"] = json!("update");
                    }
                    if !scenario.contains("missing") {
                        notification(
                            &mut out,
                            "item/started",
                            json!({"threadId":if scenario.contains("context_thread"){"other"}else{"owned"},"turnId":if scenario.contains("context_turn"){"old"}else{"turn"},"item":item}),
                        );
                    }
                    if scenario.contains("prior_completed") {
                        notification(
                            &mut out,
                            "item/completed",
                            json!({"threadId":"owned","turnId":"turn","item":context("file")}),
                        );
                    }
                    request(
                        &mut out,
                        json!(7),
                        "item/fileChange/requestApproval",
                        json!({"threadId":"owned","turnId":if scenario.contains("wrong_turn"){"other"}else{"turn"},"itemId":if scenario.contains("wrong_item"){"other"}else{"file"},"startedAtMs":0}),
                    );
                    if scenario.contains("missing_late") {
                        notification(
                            &mut out,
                            "item/started",
                            json!({"threadId":"owned","turnId":"turn","item":context("file")}),
                        );
                    }
                    if scenario == "file_two" {
                        notification(
                            &mut out,
                            "item/started",
                            json!({"threadId":"owned","turnId":"turn","item":context("second")}),
                        );
                        request(
                            &mut out,
                            json!("7"),
                            "item/fileChange/requestApproval",
                            json!({"threadId":"owned","turnId":"turn","itemId":"second","startedAtMs":0}),
                        );
                    }
                    emit(&mut out, ack);
                    if scenario == "file_flood" {
                        // More than the client queues, and little enough to be written at once.
                        for _ in 0..120 {
                            notification(
                                &mut out,
                                "item/agentMessage/delta",
                                json!({"threadId":"owned","turnId":"turn","delta":"text"}),
                            );
                        }
                    }
                    if scenario.contains("drift")
                        || scenario == "file_completed"
                        || scenario.contains("resolved")
                        || scenario.contains("identical")
                        || scenario.contains("terminal")
                        || scenario.contains("disconnect")
                        || scenario.contains("closed")
                        || scenario.contains("replacement")
                    {
                        gate();
                        if scenario.contains("replacement") {
                            let mut replacement = context("file");
                            replacement["changes"][0]["diff"] = json!("changed");
                            notification(
                                &mut out,
                                "item/started",
                                json!({"threadId":"owned","turnId":"turn","item":replacement}),
                            );
                        }
                        if scenario.contains("drift") {
                            notification(
                                &mut out,
                                "item/fileChange/patchUpdated",
                                json!({"threadId":"owned","turnId":"turn","itemId":"file","changes":[]}),
                            );
                        }
                        if scenario == "file_completed" {
                            notification(
                                &mut out,
                                "item/completed",
                                json!({"threadId":"owned","turnId":"turn","item":context("file")}),
                            );
                        }
                        if scenario.contains("identical") {
                            notification(
                                &mut out,
                                "item/started",
                                json!({"threadId":"owned","turnId":"turn","item":context("file")}),
                            );
                        }
                        if scenario.contains("terminal") {
                            complete(&mut out);
                        }
                        if scenario.contains("disconnect") {
                            break;
                        }
                        if scenario.contains("closed") {
                            notification(&mut out, "thread/closed", json!({"threadId":"owned"}));
                        }
                        if scenario.contains("identical") {
                            request(
                                &mut out,
                                json!("gate"),
                                "mcpServer/elicitation/request",
                                mcp("mcp_null"),
                            );
                        }
                        if scenario.contains("resolved") {
                            notification(
                                &mut out,
                                "serverRequest/resolved",
                                json!({"threadId":"owned","requestId":7}),
                            );
                            complete(&mut out);
                        }
                    }
                } else if scenario == "scripted" {
                    emit(&mut out, ack);
                    // One environment value cannot hold many large messages.
                    let script = env::var("NATIVE_SCRIPT").unwrap();
                    let script = script.replace("LARGE-TEXT", &"s".repeat(1_000_000));
                    let script: Vec<(String, Value)> = serde_json::from_str(&script).unwrap();
                    for (method, params) in script {
                        notification(&mut out, &method, params);
                    }
                } else if scenario.starts_with("raw") {
                    emit(&mut out, ack);
                    let lines = env::var("NATIVE_SCRIPT").unwrap();
                    let lines: Vec<String> = serde_json::from_str(&lines).unwrap();
                    if scenario == "raw_deaf" {
                        deaf(&lines[0]);
                    }
                    for line in lines {
                        // One environment value cannot hold a message over the limit.
                        let line = line.replace("OVER-THE-LIMIT", &"s".repeat(1024 * 1024));
                        writeln!(out, "{line}").unwrap();
                        out.flush().unwrap();
                    }
                    if scenario == "raw_disconnect" {
                        break;
                    }
                } else if scenario == "oversized" {
                    emit(&mut out, ack);
                    oversized(&mut out);
                } else if matches!(scenario.as_str(), "command" | "permissions" | "user_input") {
                    emit(&mut out, ack);
                    let mut parameters =
                        json!({"threadId":"owned","turnId":"turn","itemId":"item","startedAtMs":0});
                    let method = match scenario.as_str() {
                        "command" => {
                            parameters["command"] = json!("printf secret");
                            "item/commandExecution/requestApproval"
                        }
                        "permissions" => {
                            parameters["cwd"] = json!("/workspace");
                            parameters["permissions"] = json!({"network":{"enabled":true}});
                            "item/permissions/requestApproval"
                        }
                        _ => {
                            parameters.as_object_mut().unwrap().remove("startedAtMs");
                            parameters["isBlocking"] = json!(true);
                            parameters["questions"] =
                                json!([{"id":"q","header":"Choose","question":"Which?"}]);
                            "item/tool/requestUserInput"
                        }
                    };
                    request(&mut out, json!(7), method, parameters);
                } else {
                    emit(&mut out, ack);
                    notification(
                        &mut out,
                        "item/agentMessage/delta",
                        json!({"threadId":"owned","turnId":"turn","delta":"native final"}),
                    );
                    notification(
                        &mut out,
                        "item/completed",
                        json!({"threadId":"owned","turnId":"turn","item":{"id":"answer","type":"agentMessage","phase":if scenario=="phase_commentary"{json!("commentary")}else if scenario=="phase_legacy"{Value::Null}else{json!("final_answer")},"text":"native final"}}),
                    );
                    complete(&mut out);
                }
            }
            "" => {
                if let Ok(path) = env::var("NATIVE_REPLY_LOG") {
                    let mut log = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(path)
                        .unwrap();
                    writeln!(log, "{msg}").unwrap();
                }
                if id == &json!("gate") {
                    assert_eq!(msg["result"], json!({"action":"decline"}));
                    continue;
                }
                if msg.get("error").is_some() {
                    continue;
                }
                responses += 1;
                if scenario.contains("mcp") {
                    assert_eq!(id, &json!("mcp"));
                    assert_eq!(msg["result"], json!({"action":"decline"}));
                    if let Some(ack) = turn_ack.take() {
                        emit(&mut out, ack);
                    }
                } else if scenario == "permissions" {
                    assert_eq!(
                        msg["result"],
                        json!({"permissions":{"network":{"enabled":false}},"scope":"turn"})
                    );
                } else if scenario == "user_input" {
                    assert_eq!(
                        msg["result"],
                        json!({"answers":{"q":{"answers":["a","b"]}}})
                    );
                } else {
                    assert!(id == &json!(7) || id == &json!("7"));
                    // Two requests that differ only in the type of their id get their own answers.
                    let decision = match env::var("NATIVE_DECISION") {
                        Ok(decision) => decision,
                        Err(_) if id == &json!("7") => "decline".into(),
                        Err(_) => "acceptForSession".into(),
                    };
                    assert_eq!(msg["result"], json!({ "decision": decision }));
                }
                if let Ok(tag) = env::var("NATIVE_TAG") {
                    notification(
                        &mut out,
                        "item/agentMessage/delta",
                        json!({"threadId":"owned","turnId":"turn","delta":tag}),
                    );
                }
                if scenario == "file_written" {
                    notification(
                        &mut out,
                        "item/completed",
                        json!({"threadId":"owned","turnId":"turn","item":context("file")}),
                    );
                }
                if scenario != "file_two" || responses == 2 {
                    complete(&mut out);
                }
            }
            "turn/interrupt" | "shutdown" => {
                if let (true, Ok(path)) = (method != "shutdown", env::var("NATIVE_INTERRUPT_LOG")) {
                    std::fs::write(path, params.to_string()).unwrap();
                }
                emit(&mut out, json!({"id":id,"result":{}}));
            }
            "exit" => break,
            "initialized" => {}
            other => panic!("unexpected method {other}"),
        }
    }
    if let Ok(marker) = env::var("NATIVE_EXIT_MARKER") {
        std::thread::sleep(std::time::Duration::from_millis(300));
        std::fs::write(marker, b"exiting").unwrap();
    }
    if let Ok(status) = env::var("NATIVE_EXIT_STATUS") {
        std::process::exit(status.parse().unwrap());
    }
}
/// One value over every published limit, in each place native may put one.
fn oversized(out: &mut impl Write) {
    let own = |extra: Value| {
        let mut params = json!({"threadId":"owned","turnId":"turn"});
        let fields = extra.as_object().unwrap().clone();
        params.as_object_mut().unwrap().extend(fields);
        params
    };
    let text = "é".repeat(70_000);
    notification(out, "item/agentMessage/delta", own(json!({"delta":text})));
    let command = json!({"id":"i".repeat(70_000),"type":"commandExecution"});
    notification(out, "item/started", own(json!({"item":command})));
    let message = "SECRET".repeat(2_000);
    notification(
        out,
        "error",
        own(json!({"error":{"message":message},"willRetry":true})),
    );
    let answer = json!({"id":"answer","type":"agentMessage","phase":"final_answer","text":text});
    notification(out, "item/completed", own(json!({"item":answer})));
    complete(out);
}
/// Says one more thing and no longer listens, so whatever it is told fails to arrive.
#[cfg(unix)]
fn deaf(line: &str) {
    use std::{os::unix::process::CommandExt, process::Command};
    let script = r#"printf '%s\n' "$1"; exec sleep 1"#;
    let mut shell = Command::new("/bin/sh");
    shell.args(["-c", script, "deaf", line]);
    panic!("{}", shell.stdin(std::process::Stdio::null()).exec());
}
#[cfg(not(unix))]
fn deaf(_: &str) {
    panic!("unix-only process fixture");
}
#[cfg(unix)]
fn gate() {
    use std::{io::Read, os::unix::net::UnixStream};
    let mut stream = UnixStream::connect(env::var("NATIVE_GATE").unwrap()).unwrap();
    stream.write_all(b"ready").unwrap();
    let mut byte = [0];
    stream.read_exact(&mut byte).unwrap();
}
#[cfg(not(unix))]
fn gate() {
    panic!("gate fixtures require Unix");
}

#[cfg(unix)]
fn queued_completion(out: &mut impl Write, input: &mut impl BufRead) {
    use std::os::unix::net::UnixStream;
    request(
        out,
        json!("large"),
        "mcpServer/elicitation/request",
        mcp(""),
    );
    let mut prefix = [0];
    // A >700KiB result has begun writing. Stop consuming stdin, so the one writer
    // cannot reach the subsequent file decision until the two socket gates open.
    input.read_exact(&mut prefix).unwrap();
    assert_eq!(prefix[0], b'{');
    notification(
        out,
        "item/started",
        json!({"threadId":"owned","turnId":"turn","item":context("file")}),
    );
    request(
        out,
        json!(7),
        "item/fileChange/requestApproval",
        json!({"threadId":"owned","turnId":"turn","itemId":"file","startedAtMs":0}),
    );
    let mut gate = UnixStream::connect(env::var("NATIVE_GATE").unwrap()).unwrap();
    gate.write_all(b"ready").unwrap();
    let mut release = [0];
    gate.read_exact(&mut release).unwrap();
    notification(
        out,
        "item/completed",
        json!({"threadId":"owned","turnId":"turn","item":context("file")}),
    );
    request(
        out,
        json!("processed"),
        "mcpServer/elicitation/request",
        mcp(""),
    );
    gate.read_exact(&mut release).unwrap();
    let mut rest = String::new();
    input.read_line(&mut rest).unwrap();
    let large: Value = serde_json::from_str(&format!("{{{rest}")).unwrap();
    assert_eq!(large["id"], "large");
    assert_eq!(
        large["result"]["content"]["opaque"].as_str().unwrap().len(),
        720_000
    );
    rest.clear();
    input.read_line(&mut rest).unwrap();
    let next: Value = serde_json::from_str(&rest).unwrap();
    std::fs::write(env::var("NATIVE_REPLY_LOG").unwrap(), next.to_string()).unwrap();
    if next.get("method").is_some() {
        emit(out, json!({"id":next["id"],"result":{}}));
    } else {
        assert!(next["id"] == json!(7) || next["id"] == json!("processed"));
        complete(out);
    }
}
#[cfg(not(unix))]
fn queued_completion(_: &mut impl Write, _: &mut impl BufRead) {
    panic!("unix-only synchronization fixture")
}
