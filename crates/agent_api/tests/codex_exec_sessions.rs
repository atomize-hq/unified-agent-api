#![cfg(all(unix, feature = "codex"))]
//! Which session a run belongs to, whatever kind of run it is, and what ends a run that nobody reads. The
//! programs are small scripts, so that each one says exactly one thing.
use std::{os::unix::fs::PermissionsExt, path::Path, time::Duration};

use agent_api::{
    backends::codex::{CodexBackend, CodexBackendConfig},
    AgentWrapperBackend, AgentWrapperRunRequest,
};
use futures_util::StreamExt;
use serde_json::{json, Value};

const RESUME: &str = "agent_api.session.resume.v1";
const FORK: &str = "agent_api.session.fork.v1";
const CHILD: &str = "UAA_CODEX_BINARY_CHILD";

/// Codex, which reads its prompt and then does `body`.
fn program(folder: &Path, body: &str) -> CodexBackendConfig {
    let binary = folder.join("codex");
    std::fs::write(&binary, format!("#!/bin/sh\ncat >/dev/null\n{body}\n")).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    CodexBackendConfig {
        binary: Some(binary),
        codex_home: Some(folder.join("home")),
        ..Default::default()
    }
}
/// A whole run in the session `id`.
fn in_session(id: &str) -> String {
    let usage = json!({"input_tokens": 1, "cached_input_tokens": 0, "output_tokens": 1});
    [
        json!({"type": "thread.started", "thread_id": id}),
        json!({"type": "turn.started"}),
        json!({"type": "turn.completed", "usage": usage}),
    ]
    .map(|line| format!("echo '{line}'"))
    .join("\n")
}
fn request(folder: &Path, from: Option<(&str, &str)>) -> AgentWrapperRunRequest {
    let selector = from.map(|(key, id)| (key.to_string(), json!({"selector": "id", "id": id})));
    AgentWrapperRunRequest {
        prompt: "hello".into(),
        working_dir: Some(folder.into()),
        timeout: Some(Duration::from_secs(20)),
        extensions: selector.into_iter().collect(),
        ..Default::default()
    }
}

#[tokio::test]
async fn an_id_over_the_limit_is_left_out_with_one_warning() {
    let folder = tempfile::tempdir().unwrap();
    for length in [1024, 1025] {
        let id = "a".repeat(length);
        let kept = length == 1024;
        for from in [None, Some((RESUME, id.as_str())), Some((FORK, "source"))] {
            let backend = CodexBackend::new(program(folder.path(), &in_session(&id)));
            let run = backend.run(request(folder.path(), from)).await.unwrap();
            let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
            let of = |data: &Option<Value>| {
                let data = data.as_ref()?;
                data["session"]["id"].as_str().map(str::to_string)
            };
            let named: Vec<_> = events.iter().filter_map(|event| of(&event.data)).collect();
            let expected = kept.then(|| id.clone());
            assert_eq!(of(&completion.unwrap().data), expected, "{from:?}");
            assert_eq!(named, Vec::from_iter(expected), "{from:?}");
            let messages = events.iter().filter_map(|event| event.message.as_deref());
            let warnings: Vec<_> = messages.filter(|text| text.contains("oversize")).collect();
            assert_eq!(warnings.len(), usize::from(!kept), "{from:?}: {events:?}");
            if !kept {
                assert!(warnings[0].ends_with("len_bytes=1025"), "{warnings:?}");
                assert!(!format!("{events:?}").contains(&id));
            }
        }
    }
}

/// Codex takes a session id in several spellings and reports one. Another id is another session.
#[tokio::test]
async fn one_session_is_recognised_in_every_spelling_codex_takes() {
    let id = "0199aaaa-1111-7111-8111-11111111111f";
    let other = "0199aaaa-1111-7111-8111-11111111111e";
    let folder = tempfile::tempdir().unwrap();
    for asked in [
        id.to_string(),
        id.to_uppercase(),
        id.replace('-', ""),
        format!("{{{id}}}"),
        format!("urn:uuid:{id}"),
    ] {
        for (key, answered, failure) in [
            (RESUME, id, None),
            (RESUME, other, Some("codex resumed a different session")),
            // A fork that names its source is no new session, however the source was written.
            (
                FORK,
                id,
                Some("codex continued the session instead of forking it"),
            ),
            (FORK, other, None),
        ] {
            let backend = CodexBackend::new(program(folder.path(), &in_session(answered)));
            let request = request(folder.path(), Some((key, &asked)));
            let run = backend.run(request).await.unwrap();
            let (events, completion) = tokio::join!(run.events.collect::<Vec<_>>(), run.completion);
            let what = format!("{key} {asked} {answered}");
            let named = events.iter().filter(|event| event.data.is_some()).count();
            assert_eq!(named, usize::from(failure.is_none()), "{what}: {events:?}");
            let ended = completion.map(drop).map_err(|error| error.to_string());
            let expected = failure.map(|message| format!("backend error: {message}"));
            assert_eq!(ended.err(), expected, "{what}");
        }
    }
}

/// The program writes for ever and nobody reads. Cancelling and the time limit both end it before anybody
/// does, and only a limited number of events was kept.
#[tokio::test]
async fn a_run_that_nobody_reads_can_still_be_ended() {
    let folder = tempfile::tempdir().unwrap();
    let item = json!({"type": "item.completed",
        "item": {"id": "m", "type": "agent_message", "text": "x".repeat(1_000)}});
    let body = format!("{}\nexec yes '{item}'", in_session("s"));
    for from in [None, Some((RESUME, "s")), Some((FORK, "source"))] {
        for cancelled in [true, false] {
            let mut request = request(folder.path(), from);
            if !cancelled {
                request.timeout = Some(Duration::from_secs(1));
            }
            let backend = CodexBackend::new(program(folder.path(), &body));
            let run = backend.run_control(request).await.unwrap();
            if cancelled {
                tokio::time::sleep(Duration::from_millis(600)).await;
                run.cancel.cancel();
            }
            let gone = run.cancel.process_settlement().unwrap();
            let gone = tokio::time::timeout(Duration::from_secs(5), gone)
                .await
                .expect("the program went on while nobody read its output");
            assert_eq!(gone.observations.unwrap().len(), 1);
            let ended = async {
                tokio::join!(run.handle.events.collect::<Vec<_>>(), run.handle.completion)
            };
            let (events, completion) = tokio::time::timeout(Duration::from_secs(5), ended)
                .await
                .unwrap();
            let said = completion.unwrap_err().to_string();
            let wanted = if cancelled { "cancelled" } else { "timeout" };
            assert!(said.contains(wanted), "{from:?}: {said}");
            assert!((1..1_000).contains(&events.len()), "{}", events.len());
        }
    }
}

/// The host picks the program, or the variable of its own process does. What a run sets for the program
/// never changes that.
#[tokio::test]
async fn the_ambient_program_is_used_only_when_the_host_names_none() {
    let Ok(explicit) = std::env::var(CHILD) else {
        // The variable belongs to a whole process, so another one gets it.
        let folder = tempfile::tempdir().unwrap();
        let binary = program(folder.path(), &in_session("s")).binary.unwrap();
        let binary = binary.to_str().unwrap();
        for (explicit, ambient) in [("", binary), (binary, "/no/ambient/codex")] {
            let test = "the_ambient_program_is_used_only_when_the_host_names_none";
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test, "--nocapture"])
                .env(CHILD, explicit)
                .env("CODEX_BINARY", ambient)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    for from in [None, Some((RESUME, "s"))] {
        let backend = CodexBackend::new(CodexBackendConfig {
            binary: (!explicit.is_empty()).then(|| explicit.clone().into()),
            codex_home: Some(folder.path().into()),
            env: [("CODEX_BINARY".into(), "/not/the/selected/one".into())].into(),
            ..Default::default()
        });
        let run = backend.run(request(folder.path(), from)).await.unwrap();
        drop(run.events);
        assert!(run.completion.await.unwrap().status.success());
    }
}
