//! `codex app-server` as a run uses it before it starts: to list the sessions, or to ask which settings and
//! administrator limits apply.
use std::{
    env,
    io::{self, BufRead, Write},
    time::Duration,
};

/// The most recently updated session the list reports.
pub(super) const LAST_SESSION_ID: &str = "last-session";

/// The settings of the command line, with the profile that a run with a safety level asks for.
fn effective() -> serde_json::Value {
    let asked: Vec<String> = env::args().collect();
    let base = |base: &str| {
        asked
            .iter()
            .any(|arg| arg.contains(base))
            .then(|| base.to_string())
    };
    let base = base(":read-only").or_else(|| base(":workspace"));
    serde_json::json!({
        "default_permissions": "unified_agent_api",
        "permissions": {"unified_agent_api": {
            "extends": base, "network": null,
            "filesystem": {"/unified-agent-api/no-such-path": "deny"},
        }},
    })
}

pub(super) fn serve(out: &mut impl Write) -> io::Result<()> {
    let scenario = env::var("FAKE_CODEX_SCENARIO").unwrap_or_default();
    if let Ok(path) = env::var("FAKE_CODEX_LOOKUP_PID_FILE") {
        std::fs::write(path, std::process::id().to_string())?;
    }
    for line in io::stdin().lock().lines() {
        let request: serde_json::Value = serde_json::from_str(&line?)?;
        let (method, params) = (request["method"].as_str(), &request["params"]);
        if method == Some("exit") {
            break;
        }
        if request["id"].is_null() {
            continue;
        }
        let reply = match method {
            Some("initialize") if scenario == "resume_last_lookup_refuses" => serde_json::json!({
                "error": {"code": -32603, "message": "RAW-LOOKUP-SECRET"}
            }),
            Some("initialize") => {
                assert_eq!(params["capabilities"]["experimentalApi"], true);
                serde_json::json!({"result": {}})
            }
            Some("thread/list") => {
                let cwd = env::current_dir()?;
                assert_eq!(
                    std::fs::canonicalize(params["cwd"].as_str().unwrap_or_default())?,
                    std::fs::canonicalize(&cwd)?,
                    "only sessions of the run's own folder count"
                );
                assert_eq!(params["archived"], false);
                if let Ok(delay) = env::var("FAKE_CODEX_LOOKUP_DELAY_MS") {
                    std::thread::sleep(Duration::from_millis(delay.parse().unwrap_or_default()));
                }
                match scenario.as_str() {
                    "resume_last_lookup_hangs" => loop {
                        std::thread::sleep(Duration::from_secs(1));
                    },
                    "resume_last_lookup_fails" => serde_json::json!({
                        "error": {"code": -32603, "message": "RAW-LOOKUP-SECRET"}
                    }),
                    "resume_last_no_session" => {
                        serde_json::json!({"result": {"data": [], "nextCursor": null}})
                    }
                    "resume_last_lookup_names_an_option" => serde_json::json!({"result": {"data": [
                        {"id": "--last", "cwd": cwd, "createdAt": 1, "updatedAt": 3},
                    ], "nextCursor": null}}),
                    _ => serde_json::json!({"result": {"data": [
                        {"id": "elsewhere", "cwd": cwd.join("other"), "createdAt": 1, "updatedAt": 9},
                        {"id": "nowhere", "createdAt": 1, "updatedAt": 8},
                        {"id": "relative", "cwd": ".", "createdAt": 1, "updatedAt": 7},
                        {"id": "older-session", "cwd": cwd, "createdAt": 1, "updatedAt": 2},
                        {"id": LAST_SESSION_ID, "cwd": cwd, "createdAt": 1, "updatedAt": 3},
                    ], "nextCursor": null}}),
                }
            }
            Some("config/read") => serde_json::json!({"result": {"config": effective()}}),
            Some("configRequirements/read") => {
                if scenario == "question_hangs" {
                    std::thread::sleep(Duration::from_secs(60));
                }
                let limits = env::var("FAKE_CODEX_LIMITS").unwrap_or_else(|_| "null".into());
                let limits: serde_json::Value = serde_json::from_str(&limits)?;
                serde_json::json!({"result": {"requirements": limits}})
            }
            Some("shutdown") => serde_json::json!({"result": {}}),
            other => panic!("an unattended lookup must not send {other:?}"),
        };
        let mut reply = reply;
        reply["id"] = request["id"].clone();
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    if scenario == "resume_last_lookup_exits_badly" {
        std::process::exit(3);
    }
    Ok(())
}
