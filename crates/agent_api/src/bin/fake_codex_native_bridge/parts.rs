//! Parts of the stand-in that need more than one message.
use super::*;

/// What the administrator allows.
pub(super) fn requirements() -> Value {
    if let Ok(policies) = env::var("NATIVE_ALLOWED_POLICIES") {
        let policies: Value = serde_json::from_str(&policies).unwrap();
        json!({ "allowedApprovalPolicies": policies })
    } else if env::var("NATIVE_ALLOWED_PROFILE").is_ok() {
        json!({"allowedPermissionProfiles":{"workspace":true}})
    } else {
        Value::Null
    }
}

/// One value over every published limit, in each place native may put one.
pub(super) fn oversized(out: &mut impl Write) {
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
pub(super) fn deaf(line: &str) {
    use std::{os::unix::process::CommandExt, process::Command};
    let script = r#"printf '%s\n' "$1"; exec sleep 1"#;
    let mut shell = Command::new("/bin/sh");
    shell.args(["-c", script, "deaf", line]);
    panic!("{}", shell.stdin(std::process::Stdio::null()).exec());
}
#[cfg(not(unix))]
pub(super) fn deaf(_: &str) {
    panic!("unix-only process fixture");
}
#[cfg(unix)]
pub(super) fn gate() {
    use std::{io::Read, os::unix::net::UnixStream};
    let mut stream = UnixStream::connect(env::var("NATIVE_GATE").unwrap()).unwrap();
    stream.write_all(b"ready").unwrap();
    let mut byte = [0];
    stream.read_exact(&mut byte).unwrap();
}
#[cfg(not(unix))]
pub(super) fn gate() {
    panic!("gate fixtures require Unix");
}

#[cfg(unix)]
pub(super) fn queued_completion(out: &mut impl Write, input: &mut impl BufRead) {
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
pub(super) fn queued_completion(_: &mut impl Write, _: &mut impl BufRead) {
    panic!("unix-only synchronization fixture")
}
