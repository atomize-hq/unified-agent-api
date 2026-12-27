//! Synthetic adapter fixture, never an upstream Codex executable.
use std::io::{self, Read, Write};
fn main() -> io::Result<()> {
    // Observe every invocation before argv/stdin validation or any other fixture behavior.
    if let Some(marker) = std::env::var_os("DEPTH_CORE_SPAWN_MARKER") {
        std::fs::write(marker, b"spawned")?;
    }
    let args: Vec<_> = std::env::args().collect();
    // The test of the sandbox before a run.
    if args.get(1).is_some_and(|arg| arg == "sandbox") {
        return Ok(());
    }
    assert!(args.iter().any(|a| a == "exec"));
    assert!(args.iter().any(|a| a == "--json"));
    let resumed = args.iter().position(|a| a == "resume");
    let session = resumed.map_or("new", |at| args[at + 1].as_str());
    assert_eq!(
        session,
        std::env::var("DEPTH_CORE_EXPECT_SESSION").unwrap_or("new".into())
    );
    // The prompt travels on stdin only: other users of the machine can read a command line.
    assert!(!args.iter().any(|a| a.contains("depth-core-prompt")));
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    assert_eq!(input.trim_end(), "depth-core-prompt");
    let mut out = io::stdout().lock();
    if let Ok(expected) = std::env::var("DEPTH_CORE_EXPECT_CWD") {
        assert_eq!(std::env::current_dir()?, std::path::PathBuf::from(expected));
        assert_eq!(
            std::env::var("DEPTH_CORE_CREDENTIAL").unwrap(),
            "SYNTHETIC_DEPTH_CREDENTIAL"
        );
        // Every channel a careless program leaks through, apart from its own answer.
        eprintln!("SYNTHETIC_DEPTH_CREDENTIAL");
        writeln!(out, "not json SYNTHETIC_DEPTH_CREDENTIAL")?;
        for leak in [
            serde_json::json!({"type":"depth.future.leak","value":"SYNTHETIC_DEPTH_CREDENTIAL"}),
            serde_json::json!({"type":"thread.started","secret":"SYNTHETIC_DEPTH_CREDENTIAL"}),
        ] {
            writeln!(out, "{leak}")?;
        }
    }
    writeln!(
        out,
        "{}",
        serde_json::json!({"type":"thread.started","thread_id":"0199bbbb-0000-7000-8000-000000000001"})
    )?;
    writeln!(
        out,
        "{}",
        serde_json::json!({"type":"depth.future.unknown","value":"fixture"})
    )?;
    let ids = |item: &str| serde_json::json!({"thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"depth-core-turn","item_id":item,"item_type":"command_execution"});
    if std::env::var_os("DEPTH_CORE_EXPECT_CWD").is_some() {
        let mut tool = ids("tool");
        tool["type"] = "item.completed".into();
        tool["content"] = serde_json::json!({"command":"SYNTHETIC_DEPTH_CREDENTIAL","stdout":"SYNTHETIC_DEPTH_CREDENTIAL","stderr":"SYNTHETIC_DEPTH_CREDENTIAL","exit_code":0});
        writeln!(out, "{tool}")?;
        // Codex reports a failure in five ways, each in words of its own.
        let message = serde_json::json!({"message":"SYNTHETIC_DEPTH_CREDENTIAL"});
        writeln!(
            out,
            r#"{{"type":"error","message":"SYNTHETIC_DEPTH_CREDENTIAL","code":"SYNTHETIC_DEPTH_CREDENTIAL"}}"#
        )?;
        for (kind, item, member) in [
            ("item.completed", "error", "content"),
            ("item.delta", "error", "delta"),
            ("item.failed", "agent_message", "error"),
            ("item.failed", "", "error"),
        ] {
            let mut failure = ids("failure");
            failure["type"] = kind.into();
            failure["item_type"] = item.into();
            if item.is_empty() {
                failure.as_object_mut().unwrap().remove("item_type");
            }
            failure[member] = message.clone();
            writeln!(out, "{failure}")?;
        }
    }
    let text = if std::env::var_os("DEPTH_CORE_LARGE").is_some() {
        let error = serde_json::json!({"type":"error","message":"m".repeat(8_192)});
        writeln!(out, "{error}")?;
        let mut tool = ids(&"i".repeat(70_000));
        tool["type"] = "item.completed".into();
        tool["content"] =
            serde_json::json!({"command":"true","stdout":"","stderr":"","exit_code":0});
        writeln!(out, "{tool}")?;
        "x".repeat(131_072)
    } else {
        "depth-result".into()
    };
    if let Some(i) = args.iter().position(|a| a == "--output-last-message") {
        std::fs::write(&args[i + 1], &text)?;
    }
    writeln!(
        out,
        "{}",
        serde_json::json!({"type":"item.completed","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"depth-core-turn","item":{"id":"m1","type":"agent_message","text":text}})
    )?;
    writeln!(
        out,
        "{}",
        serde_json::json!({"type":"turn.completed","thread_id":"0199bbbb-0000-7000-8000-000000000001","turn_id":"depth-core-turn","usage":{"input_tokens":1,"cached_input_tokens":0,"output_tokens":1}})
    )?;
    out.flush()
}
