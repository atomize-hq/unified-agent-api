//! `codex app-server` as a run uses it before it starts: to list the sessions, or to ask which settings and
//! administrator limits apply.
use std::{
    env,
    io::{self, BufRead, Write},
    time::Duration,
};

/// The most recently updated session the list reports.
pub(super) const LAST_SESSION_ID: &str = "0199bbbb-0000-7000-8000-000000001a57";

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
                serde_json::json!({"result": {"codexHome": env::var("CODEX_HOME").unwrap_or_else(|_| "/not-there".into())}})
            }
            Some("thread/list") => {
                let cwd = env::current_dir()?;
                assert_eq!(
                    std::fs::canonicalize(params["cwd"].as_str().unwrap_or_default())?,
                    std::fs::canonicalize(&cwd)?,
                    "only sessions of the run's own folder count"
                );
                assert_eq!(params["archived"], false);
                assert_eq!(params["sortKey"], "updated_at");
                assert_eq!(params["limit"], 100);
                assert_eq!(params["modelProviders"], serde_json::json!([]));
                assert_eq!(
                    params["sourceKinds"],
                    serde_json::json!([
                        "cli",
                        "vscode",
                        "exec",
                        "appServer",
                        "subAgent",
                        "subAgentReview",
                        "subAgentCompact",
                        "subAgentThreadSpawn",
                        "subAgentOther",
                        "unknown"
                    ]),
                    "without them Codex leaves out the sessions of exec"
                );
                let first = params["cursor"].is_null();
                if let Some(delay) = env::var("FAKE_CODEX_LOOKUP_DELAY_MS")
                    .ok()
                    .filter(|_| first)
                {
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
                    "resume_last_lookup_repeats_a_page" => {
                        serde_json::json!({"result": {"data": [], "nextCursor": "again"}})
                    }
                    _ if first => serde_json::json!({"result": {"data": [
                        {"id": "elsewhere", "cwd": cwd.join("other"), "createdAt": 1, "updatedAt": 9},
                        {"id": "nowhere", "createdAt": 1, "updatedAt": 8},
                        {"id": "relative", "cwd": ".", "createdAt": 1, "updatedAt": 7},
                        {"id": "0199bbbb-0000-7000-8000-0000000001de", "cwd": cwd, "createdAt": 1, "updatedAt": 3},
                    ], "nextCursor": "second"}}),
                    _ => {
                        assert_eq!(params["cursor"], "second");
                        serde_json::json!({"result": {"data": [
                            {"id": LAST_SESSION_ID, "cwd": cwd, "createdAt": 2, "updatedAt": 3},
                            {"id": "0199bbbb-0000-7000-8000-0000000001d0", "cwd": cwd, "createdAt": 3, "updatedAt": 2},
                        ], "nextCursor": null}})
                    }
                }
            }
            Some("config/read") => {
                assert_eq!(request["params"]["includeLayers"], true);
                serde_json::json!({"result": {"config": effective(), "layers": []}})
            }
            Some("configRequirements/read") => {
                if scenario == "question_hangs" {
                    std::thread::sleep(Duration::from_secs(60));
                }
                let limits = env::var("FAKE_CODEX_LIMITS").unwrap_or_else(|_| "null".into());
                let limits: serde_json::Value = serde_json::from_str(&limits)?;
                serde_json::json!({"result": {"requirements": limits}})
            }
            Some("hooks/list") => serde_json::json!({"result": {"data": []}}),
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
