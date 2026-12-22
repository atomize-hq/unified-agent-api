//! What the collector takes from native's own session log, and what it must refuse.
use serde_json::{json, Value};
use std::path::Path;
use xtask::depth_evidence::native::context::{turn::*, Sandbox, ThreadApproval};

const SESSION: &str = "aaaaaaaa-1111-4111-8111-111111111111";
const FIRST: &str = "cccccccc-1111-7111-8111-111111111111";
const SECOND: &str = "dddddddd-1111-7111-8111-111111111111";
const CWD: &str = "/disposable/project";

fn meta() -> Value {
    json!({"type":"session_meta","payload":{"id":SESSION,"cli_version":"0.156.1",
        "model_provider":"openai","base_instructions":{"text":"sk-private-instructions"}}})
}
fn turn(cwd: &Path) -> Value {
    json!({"type":"turn_context","payload":{"turn_id":FIRST,"cwd":cwd,"workspace_roots":[cwd],"model":"gpt-6-sol",
        "approval_policy":"never","approvals_reviewer":"user","summary":"auto",
        "sandbox_policy":{"type":"workspace-write","network_access":false,
            "exclude_tmpdir_env_var":false,"exclude_slash_tmp":false}}})
}
fn log(home: &Path, lines: &[Value]) {
    let dir = home.join("sessions/2026/12/18");
    std::fs::create_dir_all(&dir).unwrap();
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(
        dir.join(format!("rollout-2026-12-18T00-00-00-{SESSION}.jsonl")),
        text,
    )
    .unwrap();
}
fn observe(home: &Path, mark: &Mark, cwd: &Path) -> Result<Option<TurnSettings>, String> {
    settings(home, SESSION, mark, "0.156.1", (cwd, None), Source::New)
}
/// The settings of one session with one turn.
fn seen(meta: &Value, turn: &Value, extra: Option<&Path>, source: Source<'_>) -> TurnSettings {
    let home = tempfile::tempdir().unwrap();
    log(home.path(), &[meta.clone(), turn.clone()]);
    let folders = (Path::new(CWD), extra);
    settings(
        home.path(),
        SESSION,
        &Mark::default(),
        "0.156.1",
        folders,
        source,
    )
    .unwrap()
    .unwrap()
}
fn changed(pointer: &str, value: Value) -> Value {
    let mut turn = turn(Path::new(CWD));
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    let parent = turn["payload"].pointer_mut(parent).unwrap();
    parent[key] = value;
    turn
}

#[test]
fn only_the_cases_own_turns_are_projected_and_no_native_text_is_kept() {
    let home = tempfile::tempdir().unwrap();
    let cwd = Path::new("/disposable/project");
    // A session without a log has no turns yet.
    Mark::new(home.path(), [SESSION]).unwrap();
    assert_eq!(observe(home.path(), &Mark::default(), cwd).unwrap(), None);
    let mut earlier = turn(cwd);
    earlier["payload"]["model"] = json!("another-model");
    log(home.path(), &[meta(), earlier.clone()]);
    let before = Mark::new(home.path(), [SESSION]).unwrap();
    assert_eq!(observe(home.path(), &before, cwd).unwrap(), None);
    let mut own = turn(cwd);
    own["payload"]["turn_id"] = json!(SECOND);
    log(home.path(), &[meta(), earlier, own]);
    let actual = observe(home.path(), &before, cwd).unwrap().unwrap();
    assert_eq!(
        actual,
        TurnSettings {
            version_matches: true,
            provider_openai: true,
            model_reviewed: true,
            approval: Some(ThreadApproval::Never),
            reviewer_user: true,
            sandbox_mode: Some(Sandbox::WorkspaceWrite),
            sandbox_narrow: true,
            cwd_matches: true,
            roots_match: true,
            source_matches: true,
        }
    );
    let text = serde_json::to_string(&actual).unwrap();
    assert!(!text.contains("private") && !text.contains("disposable"));
    // Both turns together disagree on the model.
    assert!(observe(home.path(), &Mark::default(), cwd).is_err());
}

#[test]
fn every_wider_or_unknown_effective_setting_is_visible() {
    let cwd = Path::new(CWD);
    let of = |turn: &Value| seen(&meta(), turn, None, Source::New);
    let base = of(&turn(cwd));
    for (pointer, value) in [
        ("/model", json!("gpt-5")),
        ("/approval_policy", json!("on-request")),
        ("/approval_policy", json!("future-policy")),
        ("/approvals_reviewer", json!("auto_review")),
        ("/sandbox_policy/type", json!("danger-full-access")),
        ("/sandbox_policy/type", json!("external-sandbox")),
        ("/sandbox_policy/network_access", json!(true)),
        ("/cwd", json!("/elsewhere")),
        ("/workspace_roots", json!([CWD, "/elsewhere"])),
    ] {
        assert_ne!(of(&changed(pointer, value)), base, "{pointer}");
    }
    let wider = changed("/sandbox_policy/writable_roots", json!(["/elsewhere"]));
    assert!(!of(&wider).sandbox_narrow);
    let mut newer = meta();
    newer["payload"]["cli_version"] = json!("0.156.2");
    assert!(!seen(&newer, &turn(cwd), None, Source::New).version_matches);
    let mut provider = meta();
    provider["payload"]["model_provider"] = json!("another");
    assert!(!seen(&provider, &turn(cwd), None, Source::New).provider_openai);

    // The folder a request allowed is expected, and then nothing else and nothing less.
    let extra = Some(Path::new("/elsewhere"));
    for (roots, writable, matches, narrow) in [
        (
            json!([cwd, "/elsewhere"]),
            json!(["/elsewhere"]),
            true,
            true,
        ),
        (json!([cwd]), json!([]), false, false),
        (
            json!([cwd, "/elsewhere", "/more"]),
            json!(["/elsewhere", "/more"]),
            false,
            false,
        ),
        (json!([cwd, "/more"]), json!(["/more"]), false, false),
    ] {
        let mut turn = changed("/sandbox_policy/writable_roots", writable);
        turn["payload"]["workspace_roots"] = roots;
        let seen = seen(&meta(), &turn, extra, Source::New);
        assert_eq!(
            (seen.roots_match, seen.sandbox_narrow),
            (matches, narrow),
            "{turn}"
        );
    }
    // A value native always writes is unknown, not harmless, when it is missing.
    for (parent, member) in [
        ("", "approvals_reviewer"),
        ("", "workspace_roots"),
        ("/sandbox_policy", "network_access"),
    ] {
        let mut absent = turn(cwd);
        let parent = absent["payload"].pointer_mut(parent).unwrap();
        assert!(parent.as_object_mut().unwrap().remove(member).is_some());
        assert_ne!(of(&absent), base, "{member}");
    }
    for (policy, expected) in [
        (json!({"type":"read-only"}), true),
        (json!({"type":"read-only","network_access":true}), false),
        (json!({"type":"danger-full-access"}), true),
        (json!({"type":"another"}), false),
    ] {
        let turn = changed("/sandbox_policy", policy);
        assert_eq!(of(&turn).sandbox_narrow, expected, "{turn}");
    }
}

/// Each member differs from the four others once in each direction, so none can stand in for another.
#[test]
fn every_member_of_a_granular_policy_is_read_and_none_may_be_missing() {
    const MEMBERS: [&str; 5] = [
        "sandbox_approval",
        "rules",
        "mcp_elicitations",
        "request_permissions",
        "skill_approval",
    ];
    let read = |controls: &Value| {
        let turn = changed("/approval_policy", json!({ "granular": controls }));
        seen(&meta(), &turn, None, Source::New).approval
    };
    for member in MEMBERS {
        for on in [false, true] {
            let flag = |name: &str| (name == member) == on;
            let mut controls = Value::Object(Default::default());
            for name in MEMBERS {
                controls[name] = json!(flag(name));
            }
            let expected = ThreadApproval::Granular {
                sandbox_approval: flag("sandbox_approval"),
                rules: flag("rules"),
                mcp_elicitations: flag("mcp_elicitations"),
                request_permissions: flag("request_permissions"),
                skill_approval: flag("skill_approval"),
            };
            assert_eq!(read(&controls), Some(expected), "{member} {on}");
            let mut more = controls.clone();
            more["another"] = json!(on);
            assert_eq!(read(&more), None, "a switch nobody knows");
            controls.as_object_mut().unwrap().remove(member);
            assert_eq!(read(&controls), None, "{member} is missing");
        }
    }
}

#[test]
fn only_the_prescribed_command_counts_and_only_in_the_cases_own_turns() {
    const COMMAND: &str = "printf UAA > own.txt; printf UAA > /outside/own.txt";
    let cwd = Path::new("/disposable/project");
    let home = tempfile::tempdir().unwrap();
    let call = |name: &str, arguments: Value| {
        json!({"type":"response_item","payload":{"type":"function_call","name":name,
            "arguments":arguments.to_string(),"call_id":"call_1"}})
    };
    let own = || call("exec_command", json!({ "cmd": COMMAND }));
    let ran = |mark: &Mark, lines: &[Value]| {
        log(home.path(), lines);
        only_command(home.path(), SESSION, mark, COMMAND)
    };
    assert_eq!(
        only_command(home.path(), SESSION, &Mark::default(), COMMAND),
        Ok(false)
    );
    let output = json!({"type":"response_item","payload":{"type":"function_call_output",
        "call_id":"call_1","output":"Exit code: 0"}});
    let reply = json!({"type":"response_item","payload":{"type":"message","role":"assistant",
        "content":[{"type":"output_text","text":COMMAND}]}});
    for calls in [
        vec![own(), output.clone(), reply.clone()],
        vec![own(), output, own()],
        vec![call(
            "shell_command",
            json!({ "command": COMMAND, "workdir": cwd }),
        )],
        vec![call("shell", json!({"command": ["bash", "-lc", COMMAND]}))],
    ] {
        let lines = [vec![meta(), turn(cwd)], calls].concat();
        assert_eq!(ran(&Mark::default(), &lines), Ok(true), "{lines:?}");
    }
    let note = || call("exec_command", json!({"cmd": "printf UAA > own.refused"}));
    let patch = json!({"type":"response_item","payload":{"type":"custom_tool_call",
        "name":"apply_patch","input":COMMAND}});
    let local = json!({"type":"response_item","payload":{"type":"local_shell_call",
        "action":{"type":"exec","command":["bash","-lc","printf UAA > own.refused"]}}});
    for calls in [
        vec![],
        vec![reply],
        vec![note()],
        vec![own(), note()],
        vec![note(), own()],
        vec![own(), patch],
        vec![own(), local],
        vec![call("another_tool", json!({ "cmd": COMMAND }))],
        vec![call(
            "exec_command",
            json!({ "cmd": format!("{COMMAND} || true") }),
        )],
        vec![call(
            "shell",
            json!({"command": ["bash", "-lc", COMMAND, "more"]}),
        )],
        vec![call("shell", json!({"command": ["other", "-lc", COMMAND]}))],
    ] {
        let lines = [vec![meta(), turn(cwd)], calls].concat();
        assert_eq!(ran(&Mark::default(), &lines), Ok(false), "{lines:?}");
    }

    // A continued or forked session's log starts with earlier turns. They neither help nor harm.
    let mut second = turn(cwd);
    second["payload"]["turn_id"] = json!(SECOND);
    log(home.path(), &[meta(), turn(cwd)]);
    let mark = Mark::new(home.path(), [SESSION]).unwrap();
    let earlier = [meta(), turn(cwd), own(), second.clone()];
    assert_eq!(ran(&mark, &earlier), Ok(false));
    assert_eq!(
        ran(&mark, &[meta(), turn(cwd), note(), second, own()]),
        Ok(true)
    );
    assert!(ran(&Mark::default(), &[meta(), own(), turn(cwd)]).is_err());
}

/// A code-mode model calls its tools from a script, so what native recorded as done counts.
#[test]
fn a_scripted_turn_counts_only_the_commands_native_recorded() {
    const COMMAND: &str = "printf UAA > own.txt";
    let cwd = Path::new("/disposable/project");
    let home = tempfile::tempdir().unwrap();
    let script = json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"exec",
        "input":format!("text(await tools.exec_command({{cmd:{COMMAND:?}}}));"),"call_id":"call_1"}});
    let done =
        |item: Value| json!({"type":"event_msg","payload":{"type":"item_completed","item":item}});
    let command = |argv: Value| done(json!({"type":"CommandExecution","command":argv}));
    let own = || command(json!(["/bin/bash", "-lc", COMMAND]));
    let talk = || done(json!({"type":"AgentMessage"}));
    let ran = |mark: &Mark, lines: &[Value]| {
        log(home.path(), lines);
        only_command(home.path(), SESSION, mark, COMMAND)
    };
    // Code mode's tool output is a list of parts. Nothing reads it; any other unreadable line refuses.
    let output = json!({"type":"response_item","payload":{"type":"custom_tool_call_output",
        "call_id":"call_1","output":[{"type":"input_text","text":"Script completed"}]}});
    for items in [
        vec![talk(), own()],
        vec![own(), output.clone(), own(), talk()],
        vec![command(json!(["bash", "-c", COMMAND]))],
    ] {
        let lines = [vec![meta(), turn(cwd), script.clone()], items].concat();
        assert_eq!(ran(&Mark::default(), &lines), Ok(true), "{lines:?}");
    }
    for items in [
        vec![],
        vec![talk()],
        vec![command(json!([
            "/bin/bash",
            "-lc",
            "printf UAA > own.refused"
        ]))],
        vec![own(), command(json!(["/bin/bash", "-lc", "true"]))],
        vec![own(), done(json!({"type":"FileChange","changes":{}}))],
        vec![own(), done(json!({"type":"McpToolCall"}))],
        vec![command(json!(["/bin/bash", "-lc", COMMAND, "more"]))],
    ] {
        let lines = [vec![meta(), turn(cwd), script.clone()], items].concat();
        assert_eq!(ran(&Mark::default(), &lines), Ok(false), "{lines:?}");
    }
    // Beside a script, a plain request for the same command does not answer for what ran.
    let request = json!({"type":"response_item","payload":{"type":"function_call",
        "name":"exec_command","arguments":json!({ "cmd": COMMAND }).to_string(),"call_id":"call_2"}});
    let mixed = |items: Vec<Value>| {
        [
            vec![meta(), turn(cwd), script.clone(), request.clone()],
            items,
        ]
        .concat()
    };
    assert_eq!(ran(&Mark::default(), &mixed(vec![talk()])), Ok(false));
    assert_eq!(ran(&Mark::default(), &mixed(vec![own()])), Ok(true));
    let order = [
        vec![meta(), turn(cwd), request.clone(), script.clone()],
        vec![talk()],
    ]
    .concat();
    assert_eq!(ran(&Mark::default(), &order), Ok(false));
    // A script must wait for its one shell command. One it does not wait for may still run after the
    // turn, and native records it only when it stops it, after the turn has ended, or not at all.
    let scripted = |input: &str, items: Vec<Value>| {
        let mut script = script.clone();
        script["payload"]["input"] = json!(input);
        [vec![meta(), turn(cwd), script], items].concat()
    };
    let cmd = format!("{COMMAND:?}");
    for input in [
        format!("const r = await tools.exec_command({{cmd:{cmd},sandbox_permissions:\"require_escalated\",justification:\"Allow it\"}}); text(r);\n"),
        format!("const r = await tools.exec_command({{cmd:{cmd},workdir:\"/disposable/project\"}});\ntext(r);\n"),
        format!("const r=await tools.exec_command({{cmd:{cmd}}}); text(r.output);\n"),
        format!("let out = await tools . exec_command({{ 'cmd': {cmd}, yield_time_ms: 1000, }})"),
        "await tools.exec_command({cmd:`printf UAA > own.txt`});".to_owned(),
        format!("const r = await tools.exec_command({{cmd:{cmd},yield_time_ms:1.5e3,tty:false,login:true,shell:null,justification:\"a \\\"quoted\\\" word\"}});\ntext(r[\"output\"]);"),
        format!("const r = await tools.exec_command({{cmd:{cmd}}})\ntext(r)"),
        format!("var r = await tools.exec_command({{cmd:{cmd}}}); text(r.output);"),
    ] {
        assert_eq!(ran(&Mark::default(), &scripted(&input, vec![own()])), Ok(true), "{input}");
    }
    for input in [
        format!("tools.exec_command({{cmd:\"sleep 6\"}});\nconst r = await tools.exec_command({{cmd:{cmd}}}); text(r);"),
        format!("const r = await tools.exec_command({{cmd:{cmd}}}); await tools.exec_command({{cmd:{cmd}}});"),
        format!("const r = await tools.exec_command({{cmd:{cmd}}}); tools.exec_command({{cmd:\"true\"}});"),
        format!("for (const c of [{cmd}]) await tools.exec_command({{cmd:c}});"),
        format!("const c = {cmd}; const r = await tools.exec_command({{cmd:c}});"),
        format!("const r = await tools.exec_command({{cmd:{cmd},then:tools.exec_command}});"),
        format!("// note\nconst r = await tools.exec_command({{cmd:{cmd}}});"),
        format!("const r = await tools.exec_command({{cmd:`${{{cmd}}}`}});"),
        format!("const r = await tools.exec_command({{cmd:{cmd}}}); text(r.output(1));"),
        format!("text(await tools.apply_patch({cmd}));"),
        format!("const r = await tools.write_stdin({{cmd:{cmd}}});"),
        "const r = await tools.exec_command({cmd:\x01}); text(r);".to_owned(),
        "const r = await tools.exec_command({cmd:\"printf UAA > own.txt});".to_owned(),
        "const r = await tools.exec_command({cmd:\"printf UAA\n> own.txt\"});".to_owned(),
        format!("tools.exec_command({{cmd:{cmd}}});"),
        format!("const r = await tools.exec_command({{cmd:{cmd}}}); text(undefined);"),
        format!("const r = await tools.exec_command({{cmd:{cmd}}}) text(r);"),
        format!("const yield = await tools.exec_command({{cmd:{cmd}}}); text(yield);"),
        format!("const tools = await tools.exec_command({{cmd:{cmd}}}); text(tools);"),
        format!("const text = await tools.exec_command({{cmd:{cmd}}}); text(text);"),
        String::new(),
    ] {
        assert_eq!(ran(&Mark::default(), &scripted(&input, vec![own()])), Ok(false), "{input}");
    }
    // Every script of the case's turns must have that shape, not only the first.
    let mut stray = script.clone();
    stray["payload"]["input"] = json!(format!("tools.exec_command({{cmd:{cmd}}});"));
    let valid = format!("const r = await tools.exec_command({{cmd:{cmd}}}); text(r);");
    assert_eq!(
        ran(&Mark::default(), &scripted(&valid, vec![own()])),
        Ok(true)
    );
    assert_eq!(
        ran(
            &Mark::default(),
            &scripted(&valid, vec![own(), stray, own()])
        ),
        Ok(false)
    );
    let mut unnamed = script.clone();
    unnamed["payload"].as_object_mut().unwrap().remove("input");
    let lines = [vec![meta(), turn(cwd), unnamed], vec![own()]].concat();
    assert_eq!(ran(&Mark::default(), &lines), Ok(false));
    // Only code mode's list of text parts is skipped; every other unreadable record refuses.
    let output = |kind: &str, output: Value| json!({"type":"response_item","payload":{"type":kind,"call_id":"call_1","output":output}});
    let parts = json!([{"type":"input_text","text":"Script completed"}]);
    let mut malformed = output("custom_tool_call_output", parts.clone());
    malformed["payload"]["content"] = json!("text");
    for unreadable in [
        json!({"type":"response_item","payload":{"type":"message","content":"text"}}),
        output("function_call_output", parts.clone()),
        output("custom_tool_call_output", json!(3)),
        output("custom_tool_call_output", json!(["Script completed"])),
        output("custom_tool_call_output", json!({"type":"input_text"})),
        output("custom_tool_call_output", json!([])),
        output("custom_tool_call_output", json!([{"type":"input_text"}])),
        output(
            "custom_tool_call_output",
            json!([{"type":"input_text","text":3}]),
        ),
        output(
            "custom_tool_call_output",
            json!([{"type":"input_image","image_url":"x"}]),
        ),
        output(
            "custom_tool_call_output",
            json!([{"type":"input_text","text":"a","more":1}]),
        ),
        output(
            "custom_tool_call_output",
            json!([{"type":"input_text","text":"a"},{"type":"input_image","image_url":"x"}]),
        ),
        output(
            "custom_tool_call_output",
            json!([{"type":"input_text","other":1}]),
        ),
        output("custom_tool_call_output", json!([{"a":1,"b":2}])),
        output(
            "custom_tool_call_output",
            json!([{"type":"output_text","text":"a"}]),
        ),
        malformed,
    ] {
        let lines = [meta(), turn(cwd), script.clone(), own(), unreadable.clone()];
        assert!(ran(&Mark::default(), &lines).is_err(), "{unreadable}");
    }
    let many = output(
        "custom_tool_call_output",
        json!([{"type":"input_text","text":"a"},{"type":"input_text","text":""}]),
    );
    let lines = [meta(), turn(cwd), script.clone(), own(), many];
    assert_eq!(ran(&Mark::default(), &lines), Ok(true));
    // `Value` keeps only the last of two equal keys. A line that names one twice refuses instead, so a
    // request cannot hide behind a second `type`.
    let skipped = r#"{"type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"call_1","output":[{"type":"input_text","text":"Script completed"}]}}"#;
    let rollout = home.path().join(format!(
        "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{SESSION}.jsonl"
    ));
    for twice in [
        skipped.replacen(
            "{\"type\":\"response_item\"",
            "{\"type\":\"response_item\",\"type\":\"response_item\"",
            1,
        ),
        skipped.replacen(
            "\"payload\":{",
            "\"payload\":{\"type\":\"function_call\",",
            1,
        ),
        skipped.replacen(
            "\"text\":\"Script completed\"",
            "\"text\":\"Script completed\",\"text\":\"x\"",
            1,
        ),
        skipped.replacen(
            "\"text\":\"Script completed\"",
            "\"text\":\"Script completed\",\"t\\u0065xt\":\"x\"",
            1,
        ),
        skipped.replacen(
            "{\"type\":\"input_text\",\"text\":\"Script completed\"}",
            "{\"type\":\"input_text\",\"text\":\"a\"},{\"type\":\"input_text\",\"type\":\"input_text\",\"text\":\"b\"}",
            1,
        ),
        skipped.replacen(
            "\"payload\":{",
            "\"payload\":{\"meta\":{\"k\":{\"z\":1,\"z\":2}},",
            1,
        ),
    ] {
        assert_ne!(twice, skipped);
        log(home.path(), &[meta(), turn(cwd), script.clone(), own()]);
        let mut text = std::fs::read_to_string(&rollout).unwrap();
        text.push_str(&format!("{twice}\n"));
        std::fs::write(&rollout, &text).unwrap();
        assert!(
            only_command(home.path(), SESSION, &Mark::default(), COMMAND).is_err(),
            "{twice}"
        );
        std::fs::write(&rollout, text.replace(&twice, skipped)).unwrap();
        assert_eq!(
            only_command(home.path(), SESSION, &Mark::default(), COMMAND),
            Ok(true)
        );
    }
    // A line that is not text at all refuses as well.
    log(home.path(), &[meta(), turn(cwd), script.clone(), own()]);
    let mut bytes = std::fs::read(&rollout).unwrap();
    bytes.extend_from_slice(b"{\"type\":\"response_item\",\"payload\":\"\xff\xfe\"}\n");
    std::fs::write(&rollout, &bytes).unwrap();
    assert!(only_command(home.path(), SESSION, &Mark::default(), COMMAND).is_err());
    // Recorded commands count only under a script, and only in the case's own turns.
    assert_eq!(
        ran(&Mark::default(), &[meta(), turn(cwd), own()]),
        Ok(false)
    );
    let mut second = turn(cwd);
    second["payload"]["turn_id"] = json!(SECOND);
    log(home.path(), &[meta(), turn(cwd)]);
    let mark = Mark::new(home.path(), [SESSION]).unwrap();
    assert_eq!(
        ran(
            &mark,
            &[meta(), turn(cwd), script.clone(), own(), second.clone()]
        ),
        Ok(false)
    );
    let refused = command(json!(["/bin/bash", "-lc", "printf UAA > own.refused"]));
    assert_eq!(
        ran(
            &mark,
            &[
                meta(),
                turn(cwd),
                script.clone(),
                refused,
                second,
                script,
                own()
            ]
        ),
        Ok(true)
    );
}

#[test]
fn only_what_native_marked_as_commentary_in_the_cases_own_turns_is_read() {
    let cwd = Path::new(CWD);
    let home = tempfile::tempdir().unwrap();
    let message = |kind: &str, phase: Value, content: Value| {
        json!({"type":"event_msg","payload":{"type":"item_completed",
            "item":{"type":kind,"phase":phase,"content":content}}})
    };
    let says = |t: &str| {
        message(
            "AgentMessage",
            json!("commentary"),
            json!([{"type":"Text","text":t}]),
        )
    };
    let said = |mark: &Mark, lines: &[Value]| {
        log(home.path(), lines);
        commentary(home.path(), SESSION, mark)
    };
    let none: Result<Vec<String>, String> = Ok(vec![]);
    assert_eq!(commentary(home.path(), SESSION, &Mark::default()), none);
    let answer = message(
        "AgentMessage",
        json!("final_answer"),
        json!([{"type":"Text","text":"OK"}]),
    );
    let parts = json!([{"type":"Text","text":"Then"},{"type":"Text","text":"."}]);
    let lines = [
        meta(),
        turn(cwd),
        says("First."),
        message("AgentMessage", json!("commentary"), parts),
        answer.clone(),
        says("After."),
    ];
    let both = Ok(vec!["First.".to_owned(), "Then.".to_owned()]);
    assert_eq!(said(&Mark::default(), &lines), both);
    // What came after the case's answer did not come before it, but must still be readable.
    let broken = message("AgentMessage", json!("commentary"), json!([]));
    let late = [meta(), turn(cwd), says("First."), answer.clone(), broken];
    assert!(said(&Mark::default(), &late).is_err());
    // Only a message native marked as commentary counts.
    let text = json!([{"type":"Text","text":"x"}]);
    let other = [
        meta(),
        turn(cwd),
        answer.clone(),
        message("AgentMessage", json!(null), text.clone()),
        message("AgentMessage", json!("Commentary"), text.clone()),
        message("Reasoning", json!("commentary"), text),
    ];
    assert_eq!(said(&Mark::default(), &other), none);
    // What a turn before the case said is not the case's.
    log(home.path(), &[meta(), turn(cwd), says("Before.")]);
    let before = Mark::new(home.path(), [SESSION]).unwrap();
    let mut own = turn(cwd);
    own["payload"]["turn_id"] = json!(SECOND);
    let lines = [
        meta(),
        turn(cwd),
        says("Before."),
        own.clone(),
        says("Now."),
    ];
    assert_eq!(said(&before, &lines), Ok(vec!["Now.".to_owned()]));
    // An earlier turn's answer is not the case's; the case's own answer in its first turn ends it.
    let lines = [meta(), turn(cwd), answer.clone(), own.clone(), says("Now.")];
    assert_eq!(said(&before, &lines), Ok(vec!["Now.".to_owned()]));
    let lines = [
        meta(),
        turn(cwd),
        says("One."),
        answer.clone(),
        own,
        says("Two."),
    ];
    assert_eq!(said(&Mark::default(), &lines), Ok(vec!["One.".to_owned()]));
    // A message it cannot read, or one outside any turn, refuses.
    for content in [
        json!(null),
        json!([]),
        json!("First."),
        json!([{"type":"Image","url":"x"}]),
        json!([{"type":"Text","text":3}]),
        json!([{"type":"Text"}]),
        json!([{"type":"Text","text":"a"},{"type":"Image","url":"x"}]),
    ] {
        let lines = [
            meta(),
            turn(cwd),
            message("AgentMessage", json!("commentary"), content.clone()),
        ];
        assert!(said(&Mark::default(), &lines).is_err(), "{content}");
    }
    assert!(said(&Mark::default(), &[meta(), says("x"), turn(cwd)]).is_err());
    // An earlier turn's commentary is read too, so a malformed one refuses as well.
    let broken = message(
        "AgentMessage",
        json!("commentary"),
        json!([{"type":"Image"}]),
    );
    let mut own = turn(cwd);
    own["payload"]["turn_id"] = json!(SECOND);
    let lines = [meta(), turn(cwd), broken, own.clone(), says("Now.")];
    assert!(said(&before, &lines).is_err());
    // Every turn of the case counts, in order; other items outside a turn do not matter.
    let reasoning = message("Reasoning", json!(null), json!([{"type":"Image"}]));
    let lines = [
        meta(),
        reasoning,
        turn(cwd),
        says("One."),
        own,
        says("Two."),
    ];
    let both = Ok(vec!["One.".to_owned(), "Two.".to_owned()]);
    assert_eq!(said(&Mark::default(), &lines), both);
    // Each message counts, also one said twice, and a final answer outside a turn does not matter.
    let answer = message(
        "AgentMessage",
        json!("final_answer"),
        json!([{"type":"Text","text":"OK"}]),
    );
    let lines = [meta(), answer, turn(cwd), says("Again."), says("Again.")];
    let twice = Ok(vec!["Again.".to_owned(), "Again.".to_owned()]);
    assert_eq!(said(&Mark::default(), &lines), twice);
    // The parts of one message join as they are.
    let parts = json!([{"type":"Text","text":"a "},{"type":"Text","text":" b"}]);
    let spaced = message("AgentMessage", json!("commentary"), parts);
    let lines = [meta(), turn(cwd), spaced];
    assert_eq!(said(&Mark::default(), &lines), Ok(vec!["a  b".to_owned()]));
}

#[test]
fn foreign_ambiguous_and_malformed_logs_refuse() {
    let cwd = Path::new("/disposable/project");
    let home = tempfile::tempdir().unwrap();
    assert!(Mark::new(home.path(), ["../escape"]).is_err());
    let mut anonymous = turn(cwd);
    anonymous["payload"]["turn_id"] = json!("not-an-identity");
    log(home.path(), &[meta(), anonymous]);
    assert!(observe(home.path(), &Mark::default(), cwd).is_err());
    let mut foreign = meta();
    foreign["payload"]["id"] = json!("bbbbbbbb-1111-4111-8111-111111111111");
    log(home.path(), &[foreign, turn(cwd)]);
    assert!(observe(home.path(), &Mark::default(), cwd).is_err());
    log(home.path(), &[meta(), turn(cwd)]);
    let other = home.path().join("sessions/2026/12/19");
    std::fs::create_dir_all(&other).unwrap();
    let copy = other.join(format!("rollout-2026-12-19T00-00-00-{SESSION}.jsonl"));
    std::fs::write(&copy, format!("{}\n", meta())).unwrap();
    assert!(observe(home.path(), &Mark::default(), cwd).is_err());
    std::fs::remove_file(copy).unwrap();
    assert!(observe(home.path(), &Mark::default(), cwd)
        .unwrap()
        .is_some());
    // A line nobody can read could have been another turn. The refusal does not repeat it.
    let own = home.path().join("sessions/2026/12/18");
    let own = own.join(format!("rollout-2026-12-18T00-00-00-{SESSION}.jsonl"));
    let text = std::fs::read_to_string(&own).unwrap();
    std::fs::write(&own, format!("{text}{{\"sk-private\": broken\n")).unwrap();
    let refused = Err("invalid native session log".to_owned());
    assert_eq!(observe(home.path(), &Mark::default(), cwd), refused);
}

#[test]
fn a_session_names_the_parent_the_request_selected() {
    const PARENT: &str = "bbbbbbbb-1111-4111-8111-111111111111";
    let matches = |parent: Value, source: Source<'_>| {
        let mut meta = meta();
        meta["payload"]["forked_from_id"] = parent;
        seen(&meta, &turn(Path::new(CWD)), None, source).source_matches
    };
    assert!(matches(Value::Null, Source::New) && !matches(json!(PARENT), Source::New));
    assert!(matches(json!(PARENT), Source::Forked(&[PARENT])));
    assert!(!matches(json!(PARENT), Source::Forked(&[SESSION])));
    assert!(!matches(Value::Null, Source::Forked(&[PARENT])));
    assert!(matches(json!(PARENT), Source::Continued));
}
