//! What the client does with a server that asks, sends too much, or stops making sense.
use super::super::test_support::{prelude::*, *};
use super::super::*;

/// A server that answers `initialize`, reads one call into `call`, and then runs `body`.
async fn answering(body: &str) -> (tempfile::TempDir, CodexAppServer) {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("app-server");
    let script = format!(
        r#"#!/usr/bin/env python3
import json,os,sys
def send(value): print(json.dumps(value,separators=(',',':')),flush=True)
def read(): return json.loads(sys.stdin.readline())
send({{'id':read()['id'],'result':{{}}}})
call=read()
{body}
"#
    );
    fs::write(&binary, script).unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = test_config(binary);
    let replies = dir.path().join("replies").into_os_string();
    config.env.push(("REPLIES".into(), replies));
    let server = CodexAppServer::start(config, test_client()).await.unwrap();
    (dir, server)
}

async fn resume(server: &CodexAppServer) -> Result<Value, McpError> {
    let thread_id = "t".into();
    let call = server
        .thread_resume(ThreadResumeParams { thread_id })
        .await
        .unwrap();
    time::timeout(Duration::from_secs(3), call.response)
        .await
        .expect("no call stays pending")
        .unwrap()
}

#[tokio::test]
async fn a_request_from_codex_is_refused_and_never_read_as_an_answer() {
    for (id, method, expected) in [
        // The same id as the client's own call, as a number and as a text.
        ("call['id']", "item/fileChange/requestApproval", "approval"),
        ("str(call['id'])", "execCommandApproval", "approval"),
        ("'λ'", "unknown/request", "client interaction"),
    ] {
        let (dir, server) = answering(&format!(
            r#"
send({{'id':{id},'method':'{method}','params':{{'threadId':'do not echo'}},'result':{{'taken':True}}}})
reply=read()
assert reply['id']=={id}
open(os.environ['REPLIES'],'w').write(json.dumps(reply))
for line in sys.stdin: pass
"#
        ))
        .await;
        assert_eq!(
            resume(&server).await.unwrap_err().to_string(),
            format!("server reported an error: {expected} required")
        );
        assert!(server.shutdown_and_wait().await.unwrap().success());
        let reply = fs::read_to_string(dir.path().join("replies")).unwrap();
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(reply["error"]["code"], -32601, "{method}");
        assert!(reply.get("result").is_none(), "{method}");
    }
}

#[tokio::test]
async fn a_line_of_exactly_one_mebibyte_is_read_and_a_longer_one_ends_the_calls() {
    for extra in [0, 1] {
        let (_dir, server) = answering(&format!(
            r#"
answer={{'id':call['id'],'result':{{'padding':''}}}}
answer['result']['padding']='x'*(1048576-len(json.dumps(answer,separators=(',',':')))+{extra})
send(answer)
for line in sys.stdin: pass
"#
        ))
        .await;
        let answer = resume(&server).await;
        if extra == 0 {
            assert!(answer.unwrap()["padding"].as_str().unwrap().len() > 1_000_000);
        } else {
            assert_eq!(
                answer.unwrap_err().to_string(),
                "transport task failed: invalid or oversized app-server frame"
            );
        }
        server.shutdown_and_wait().await.unwrap();
    }
}

#[tokio::test]
async fn an_unreadable_line_or_a_closed_connection_ends_the_calls() {
    let failed = "transport task failed: ";
    for (body, expected) in [
        (
            "print('not json do not echo',flush=True)",
            format!("{failed}malformed app-server JSON"),
        ),
        (
            "send(['neither','call','nor','answer'])",
            format!("{failed}malformed app-server message"),
        ),
        (
            "sys.stdout.buffer.write(b'\\xff\\n');sys.stdout.flush()",
            format!("{failed}invalid or oversized app-server frame"),
        ),
        (
            "sys.exit()",
            "transport channel closed unexpectedly".to_string(),
        ),
    ] {
        let (_dir, server) = answering(&format!("{body}\nfor line in sys.stdin: pass")).await;
        assert_eq!(resume(&server).await.unwrap_err().to_string(), expected);
        server.shutdown_and_wait().await.unwrap();
    }
}
