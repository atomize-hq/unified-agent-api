//! Effective settings of one owned native turn, projected from Codex's own session log.
//!
//! At the pinned revision every turn persists a `turn_context` line beside the session's
//! `session_meta`, on the exec, resume and app-server routes alike. Only the finite comparisons
//! below leave this module: no path, prompt, instruction, identifier or account value is retained.
use super::{Sandbox, ThreadApproval};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

/// What one turn actually ran with. This is native's record, not the request's intent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnSettings {
    pub version_matches: bool,
    pub provider_openai: bool,
    pub model_gpt5: bool,
    #[serde(deserialize_with = "super::projection::required_nullable")]
    pub approval: Option<ThreadApproval>,
    pub reviewer_user: bool,
    #[serde(deserialize_with = "super::projection::required_nullable")]
    pub sandbox_mode: Option<Sandbox>,
    /// No network grant and no writable root beyond the turn's own directory.
    pub sandbox_narrow: bool,
    pub cwd_matches: bool,
    pub roots_match: bool,
    /// The session names exactly the parent the request selected: a fork its source, a first run none.
    pub source_matches: bool,
}
/// Where a case's session must come from.
#[derive(Clone, Copy, Debug)]
pub enum Source<'a> {
    /// A first run starts from nothing.
    New,
    /// A continued session keeps whatever parent it already had.
    Continued,
    /// A fork names one of these sessions as its parent.
    Forked(&'a [&'a str]),
}

const MAX_LOG: u64 = 16 * 1_048_576;

/// Turns that already existed before a case. A forked session's log may repeat its parent's turns,
/// so a turn belongs to the case only when no known session had it. Held in memory, never retained.
#[derive(Debug, Clone, Default)]
pub struct Mark(BTreeSet<String>);
impl Mark {
    /// Every turn of the sessions known so far. A session without a log has no turns yet.
    pub fn new<'a>(
        home: &Path,
        sessions: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, String> {
        let mut turns = BTreeSet::new();
        for session in sessions {
            if let Some(log) = read(home, session)? {
                for turn in &log.turns {
                    turns.insert(turn_id(turn)?.to_owned());
                }
            }
        }
        Ok(Self(turns))
    }
}
fn turn_id(turn: &Value) -> Result<&str, String> {
    turn["turn_id"]
        .as_str()
        .filter(|id| super::super::native_session_id(id))
        .ok_or_else(|| "native turn has no identity".into())
}

struct Log {
    meta: Value,
    turns: Vec<Value>,
}

fn read(home: &Path, session: &str) -> Result<Option<Log>, String> {
    if !super::super::native_session_id(session) {
        return Err("invalid native session identity".into());
    }
    let suffix = format!("-{session}.jsonl");
    let mut found: Vec<PathBuf> = codex::find_rollout_files(home)
        .into_iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(&suffix))
        })
        .collect();
    let Some(path) = found.pop() else {
        return Ok(None);
    };
    if !found.is_empty() {
        return Err("ambiguous native session log".into());
    }
    let meta = std::fs::symlink_metadata(&path).map_err(|_| "native session log unavailable")?;
    if !meta.is_file() || meta.len() > MAX_LOG {
        return Err("native session log type/size refused".into());
    }
    let mut log = Log {
        meta: Value::Null,
        turns: vec![],
    };
    for record in codex::rollout_jsonl_file(&path).map_err(|_| "native session log unavailable")? {
        match record.outcome.map_err(|_| "invalid native session log")? {
            // A fork's log starts with its own metadata and may then carry its parent's.
            codex::RolloutEvent::SessionMeta(m) if log.meta.is_null() => {
                log.meta =
                    serde_json::to_value(m.payload).map_err(|_| "invalid native session log")?;
            }
            codex::RolloutEvent::Unknown(line) if line.record_type == "turn_context" => {
                log.turns.push(line.payload)
            }
            _ => {}
        }
    }
    if log.meta["id"] != session {
        return Err("native session log belongs to another session".into());
    }
    Ok(Some(log))
}

/// The one set of settings every turn after `mark` ran with, or `None` when none was recorded.
/// Turns that disagree with each other are an error, not a choice.
pub fn settings(
    home: &Path,
    session: &str,
    mark: &Mark,
    version: &str,
    cwd: &Path,
    source: Source<'_>,
) -> Result<Option<TurnSettings>, String> {
    let Some(log) = read(home, session)? else {
        return Ok(None);
    };
    let mut result = None;
    for turn in &log.turns {
        if mark.0.contains(turn_id(turn)?) {
            continue;
        }
        let current = project(&log.meta, turn, version, cwd, source)?;
        if result.as_ref().is_some_and(|prior| *prior != current) {
            return Err("native turns of one case ran with different settings".into());
        }
        result = Some(current);
    }
    Ok(result)
}

fn project(
    meta: &Value,
    turn: &Value,
    version: &str,
    cwd: &Path,
    source: Source<'_>,
) -> Result<TurnSettings, String> {
    let cwd = cwd.to_str().ok_or("non-UTF8 native project")?;
    let policy = &turn["sandbox_policy"];
    let parent = &meta["forked_from_id"];
    Ok(TurnSettings {
        version_matches: meta["cli_version"] == version,
        provider_openai: meta["model_provider"] == "openai",
        model_gpt5: turn["model"] == "gpt-5",
        approval: approval(&turn["approval_policy"]),
        reviewer_user: turn["approvals_reviewer"] == "user",
        sandbox_mode: match policy["type"].as_str() {
            Some("read-only") => Some(Sandbox::ReadOnly),
            Some("workspace-write") => Some(Sandbox::WorkspaceWrite),
            Some("danger-full-access") => Some(Sandbox::DangerFullAccess),
            _ => None,
        },
        sandbox_narrow: narrow(policy),
        cwd_matches: turn["cwd"] == cwd,
        roots_match: turn["workspace_roots"] == serde_json::json!([cwd]),
        source_matches: match source {
            Source::New => parent.is_null(),
            Source::Continued => true,
            Source::Forked(from) => parent.as_str().is_some_and(|id| from.contains(&id)),
        },
    })
}

/// `SandboxPolicy` in codex-rs/protocol/src/protocol.rs at the pinned revision leaves out an empty
/// list of writable roots, and read-only's network access when it is off. It always writes
/// workspace-write's. Full access has neither, so nothing is narrower than its name.
fn narrow(policy: &Value) -> bool {
    let off = &policy["network_access"];
    match policy["type"].as_str() {
        Some("workspace-write") => {
            let roots = &policy["writable_roots"];
            *off == false && (roots.is_null() || roots.as_array().is_some_and(Vec::is_empty))
        }
        Some("read-only") => off.is_null() || *off == false,
        Some("danger-full-access") => true,
        _ => false,
    }
}

fn approval(value: &Value) -> Option<ThreadApproval> {
    match value.as_str() {
        Some("never") => return Some(ThreadApproval::Never),
        Some("on-request") => return Some(ThreadApproval::OnRequest),
        Some("untrusted") => return Some(ThreadApproval::Untrusted),
        Some(_) => return None,
        None => {}
    }
    let controls = value
        .as_object()
        .filter(|o| o.len() == 1)?
        .get("granular")?;
    let flag = |key: &str| controls.get(key).and_then(Value::as_bool);
    Some(ThreadApproval::Granular {
        sandbox_approval: flag("sandbox_approval")?,
        rules: flag("rules")?,
        mcp_elicitations: flag("mcp_elicitations")?,
        // Native omits nothing here, but both members default to false when absent.
        request_permissions: flag("request_permissions").unwrap_or(false),
        skill_approval: flag("skill_approval").unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const SESSION: &str = "aaaaaaaa-1111-4111-8111-111111111111";

    fn meta() -> Value {
        json!({"type":"session_meta","payload":{"id":SESSION,"cli_version":"0.156.1",
            "model_provider":"openai","base_instructions":{"text":"sk-private-instructions"}}})
    }
    const FIRST: &str = "cccccccc-1111-7111-8111-111111111111";
    const SECOND: &str = "dddddddd-1111-7111-8111-111111111111";
    fn turn(cwd: &Path) -> Value {
        json!({"type":"turn_context","payload":{"turn_id":FIRST,"cwd":cwd,"workspace_roots":[cwd],"model":"gpt-5",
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
        settings(home, SESSION, mark, "0.156.1", cwd, Source::New)
    }

    #[test]
    fn only_the_cases_own_turns_are_projected_and_no_native_text_is_kept() {
        let home = tempfile::tempdir().unwrap();
        let cwd = Path::new("/disposable/project");
        assert!(Mark::new(home.path(), [SESSION]).unwrap().0.is_empty());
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
                model_gpt5: true,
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
        let cwd = Path::new("/disposable/project");
        let base = project(
            &meta()["payload"],
            &turn(cwd)["payload"],
            "0.156.1",
            cwd,
            Source::New,
        )
        .unwrap();
        for (pointer, value) in [
            ("/model", json!("gpt-5-other")),
            ("/approval_policy", json!("on-request")),
            ("/approval_policy", json!("future-policy")),
            ("/approvals_reviewer", json!("auto_review")),
            ("/sandbox_policy/type", json!("danger-full-access")),
            ("/sandbox_policy/type", json!("external-sandbox")),
            ("/sandbox_policy/network_access", json!(true)),
            ("/cwd", json!("/elsewhere")),
            (
                "/workspace_roots",
                json!(["/disposable/project", "/elsewhere"]),
            ),
        ] {
            let mut changed = turn(cwd)["payload"].clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            let actual =
                project(&meta()["payload"], &changed, "0.156.1", cwd, Source::New).unwrap();
            assert_ne!(actual, base, "{pointer}");
        }
        let mut wider = turn(cwd)["payload"].clone();
        wider["sandbox_policy"]["writable_roots"] = json!(["/elsewhere"]);
        assert!(
            !project(&meta()["payload"], &wider, "0.156.1", cwd, Source::New)
                .unwrap()
                .sandbox_narrow
        );
        // A value native always writes is unknown, not harmless, when it is missing.
        for pointer in ["approvals_reviewer", "workspace_roots", "sandbox_policy"] {
            let mut absent = turn(cwd)["payload"].clone();
            match pointer {
                "sandbox_policy" => absent[pointer]
                    .as_object_mut()
                    .unwrap()
                    .remove("network_access"),
                _ => absent.as_object_mut().unwrap().remove(pointer),
            };
            let actual = project(&meta()["payload"], &absent, "0.156.1", cwd, Source::New).unwrap();
            assert_ne!(actual, base, "{pointer}");
        }
        for (policy, expected) in [
            (json!({"type":"read-only"}), true),
            (json!({"type":"read-only","network_access":true}), false),
            (json!({"type":"danger-full-access"}), true),
            (json!({"type":"another"}), false),
        ] {
            assert_eq!(narrow(&policy), expected, "{policy}");
        }
        assert!(
            !project(
                &meta()["payload"],
                &turn(cwd)["payload"],
                "0.156.2",
                cwd,
                Source::New
            )
            .unwrap()
            .version_matches
        );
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
    }

    #[test]
    fn a_session_names_the_parent_the_request_selected() {
        let cwd = Path::new("/disposable/project");
        const PARENT: &str = "bbbbbbbb-1111-4111-8111-111111111111";
        let matches = |parent: Value, source: Source<'_>| {
            let mut meta = meta()["payload"].clone();
            meta["forked_from_id"] = parent;
            project(&meta, &turn(cwd)["payload"], "0.156.1", cwd, source)
                .unwrap()
                .source_matches
        };
        assert!(matches(Value::Null, Source::New) && !matches(json!(PARENT), Source::New));
        assert!(matches(json!(PARENT), Source::Forked(&[PARENT])));
        assert!(!matches(json!(PARENT), Source::Forked(&[SESSION])));
        assert!(!matches(Value::Null, Source::Forked(&[PARENT])));
        assert!(matches(json!(PARENT), Source::Continued));
    }
}
