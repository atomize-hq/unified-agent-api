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
    pub model_reviewed: bool,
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
    /// What the model asked its tools to do, each with the number of turns begun by then.
    calls: Vec<(usize, codex::RolloutResponseItemPayload)>,
    /// What native recorded as done, each with the number of turns begun by then.
    items: Vec<(usize, Value)>,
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
        calls: vec![],
        items: vec![],
    };
    for record in codex::rollout_jsonl_file(&path).map_err(|_| "native session log unavailable")? {
        let event = match record.outcome {
            Ok(event) => event,
            Err(error) if list_output(&error) => continue,
            Err(_) => return Err("invalid native session log".into()),
        };
        match event {
            // A fork's log starts with its own metadata and may then carry its parent's.
            codex::RolloutEvent::SessionMeta(m) if log.meta.is_null() => {
                log.meta =
                    serde_json::to_value(m.payload).map_err(|_| "invalid native session log")?;
            }
            codex::RolloutEvent::Unknown(line) if line.record_type == "turn_context" => {
                log.turns.push(line.payload)
            }
            codex::RolloutEvent::ResponseItem(item)
                if (item.payload.kind.as_deref()).is_some_and(|kind| kind.ends_with("_call")) =>
            {
                log.calls.push((log.turns.len(), item.payload))
            }
            codex::RolloutEvent::EventMsg(event)
                if event.payload.kind.as_deref() == Some("item_completed") =>
            {
                let item = event.payload.extra.get("item").cloned().unwrap_or_default();
                log.items.push((log.turns.len(), item))
            }
            _ => {}
        }
    }
    if log.meta["id"] != session {
        return Err("native session log belongs to another session".into());
    }
    Ok(Some(log))
}

/// The project a case runs in, and the one folder outside it that its request allows, if any.
pub type Folders<'a> = (&'a Path, Option<&'a Path>);

/// The one set of settings every turn after `mark` ran with, or `None` when none was recorded.
/// Turns that disagree with each other are an error, not a choice.
pub fn settings(
    home: &Path,
    session: &str,
    mark: &Mark,
    version: &str,
    folders: Folders<'_>,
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
        let current = project(&log.meta, turn, version, folders, source)?;
        if result.as_ref().is_some_and(|prior| *prior != current) {
            return Err("native turns of one case ran with different settings".into());
        }
        result = Some(current);
    }
    Ok(result)
}

/// Code mode's tool output, which nothing here reads: a `custom_tool_call_output` whose output is a
/// list of text parts, each exactly `{"type": "input_text", "text": ...}`, where the shared reader
/// takes only text. Only such a line, with no key named twice, that the shared reader takes once that
/// output is text is skipped; any other line it cannot read still refuses the whole log.
fn list_output(error: &codex::RolloutJsonlError) -> bool {
    let codex::RolloutJsonlError::Parse { line, .. } = error else {
        return false;
    };
    // `Value` keeps only the last of two equal keys, which would hide what the line said first.
    if serde_json::from_str::<Unique>(line).is_err() {
        return false;
    }
    let Ok(mut record) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    let payload = &record["payload"];
    let text = |part: &Value| {
        (part.as_object()).is_some_and(|part| {
            part.len() == 2
                && part.get("type").and_then(Value::as_str) == Some("input_text")
                && part.get("text").is_some_and(Value::is_string)
        })
    };
    let parts = (payload["output"].as_array())
        .is_some_and(|parts| !parts.is_empty() && parts.iter().all(text));
    if record["type"] != "response_item" || payload["type"] != "custom_tool_call_output" || !parts {
        return false;
    }
    record["payload"]["output"] = Value::String(String::new());
    matches!(
        codex::RolloutJsonlParser::new().parse_line(&record.to_string()),
        Ok(Some(codex::RolloutEvent::ResponseItem(_)))
    )
}
/// Any JSON in which no object names a key twice.
struct Unique;
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: serde::Deserializer<'de>>(json: D) -> Result<Self, D::Error> {
        json.deserialize_any(Unique)
    }
}
impl<'de> serde::de::Visitor<'de> for Unique {
    type Value = Unique;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON")
    }
    fn visit_bool<E>(self, _: bool) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_str<E>(self, _: &str) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_unit<E>(self) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Unique, A::Error> {
        while seq.next_element::<Unique>()?.is_some() {}
        Ok(Unique)
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Unique, A::Error> {
        let mut keys = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                return Err(serde::de::Error::custom("a key named twice"));
            }
            map.next_value::<Unique>()?;
        }
        Ok(Unique)
    }
}

/// Whether a code-mode script makes one tool call, a shell command, and waits for it before it ends.
/// Native records a command only once it ends. One the script did not wait for may still be running
/// when the turn has ended, and is recorded later, when native stops it, or not at all. So any other
/// shape refuses, whatever was recorded. Strings are replaced first; the remaining code must be
/// `[const|let|var NAME =] await tools.exec_command({KEY: VALUE, ...})`, where each VALUE is a literal,
/// optionally followed by `text(NAME[.FIELD|["FIELD"]...])` of that same NAME, or wrapped in `text(...)`.
/// Each statement ends with `;` or its line. A script that is not JavaScript runs nothing, and one
/// that runs nothing records no command, but such a script refuses here too.
fn awaits_one_command(script: &str) -> bool {
    static SHAPE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let shape = SHAPE.get_or_init(|| {
        let name = r"[A-Za-z_$][A-Za-z0-9_$]*";
        let number = r"-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?";
        let value = format!(r"(?:\x01|{number}|true|false|null)");
        let pair = format!(r"(?:{name}|\x01)\s*:\s*{value}");
        let arguments = format!(r"\{{\s*(?:{pair}\s*(?:,\s*{pair}\s*)*,?\s*)?\}}");
        let call = format!(r"await\s+tools\s*\.\s*exec_command\s*\(\s*{arguments}\s*\)");
        let field = format!(r"(?:\s*\.\s*{name}|\s*\[\s*\x01\s*\])");
        let end = r"(?:\s*;|[ \t]*(?:\n|$))";
        regex::Regex::new(&format!(
            r"^\s*(?:(?:const|let|var)\s+(?P<result>{name})\s*=\s*{call}{end}\s*(?:text\s*\(\s*(?P<shown>{name}){field}*\s*\){end}\s*)?|text\s*\(\s*{call}\s*\){end}\s*|{call}{end}\s*)$"
        ))
        .expect("script shape")
    });
    let Some(found) = strings_replaced(script).and_then(|code| {
        let found = shape.captures(&code)?;
        let name = |group| found.name(group).map(|m| m.as_str().to_owned());
        Some((name("result"), name("shown")))
    }) else {
        return false;
    };
    match found {
        (Some(result), shown) => {
            !RESERVED.contains(&result.as_str()) && shown.map_or(true, |shown| shown == result)
        }
        (None, shown) => shown.is_none(),
    }
}
/// Names a script cannot bind its result to, or that already mean something to it.
const RESERVED: &[&str] = &[
    "arguments",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "eval",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "Infinity",
    "instanceof",
    "interface",
    "let",
    "NaN",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "static",
    "super",
    "switch",
    "text",
    "this",
    "throw",
    "tools",
    "true",
    "try",
    "typeof",
    "undefined",
    "var",
    "void",
    "while",
    "with",
    "yield",
];
/// The script with each string literal replaced by `\x01`, or `None` when one is unterminated, a
/// quoted string breaks its line, a template string interpolates, or the script itself holds `\x01`.
fn strings_replaced(script: &str) -> Option<String> {
    if script.contains('\x01') {
        return None;
    }
    let mut code = String::with_capacity(script.len());
    let mut chars = script.chars();
    while let Some(c) = chars.next() {
        if !matches!(c, '"' | '\'' | '`') {
            code.push(c);
            continue;
        }
        loop {
            match chars.next()? {
                '\\' => {
                    chars.next()?;
                }
                '\n' | '\r' if c != '`' => return None,
                '$' if c == '`' && chars.clone().next() == Some('{') => return None,
                end if end == c => break,
                _ => {}
            }
        }
        code.push('\x01');
    }
    Some(code)
}

/// Whether the model ran `command` in the turns after `mark`, exactly as given and nothing else. What
/// a command leaves behind shows what was tried only when nothing else could have left it. Running it
/// again after a refusal tries the same thing. A model whose tools run in code mode calls them from a
/// script, so then each script must wait for its one shell command, and what native recorded as done
/// counts: only that command, at least once.
pub fn only_command(
    home: &Path,
    session: &str,
    mark: &Mark,
    command: &str,
) -> Result<bool, String> {
    let Some(log) = read(home, session)? else {
        return Ok(false);
    };
    let own = |turns: usize| -> Result<bool, String> {
        let turn = turns.checked_sub(1).and_then(|last| log.turns.get(last));
        Ok(!mark
            .0
            .contains(turn_id(turn.ok_or("native call belongs to no turn")?)?))
    };
    let (mut requested, mut scripted) = (false, false);
    for (turns, call) in &log.calls {
        if !own(*turns)? {
            continue;
        }
        if (call.kind.as_deref(), call.name.as_deref()) == (Some("custom_tool_call"), Some("exec"))
        {
            let script = call.extra.get("input").and_then(Value::as_str);
            if !script.is_some_and(awaits_one_command) {
                return Ok(false);
            }
            scripted = true;
        } else if runs(call, command) {
            requested = true;
        } else {
            return Ok(false);
        }
    }
    if !scripted {
        return Ok(requested);
    }
    // A script may run anything, so only what native recorded as run answers; a request beside it
    // does not.
    let mut recorded = false;
    for (turns, item) in &log.items {
        if !own(*turns)? {
            continue;
        }
        match item["type"].as_str() {
            Some("UserMessage" | "AgentMessage" | "Reasoning") => {}
            Some("CommandExecution") if shell(&item["command"], command) => recorded = true,
            _ => return Ok(false),
        }
    }
    Ok(recorded)
}
/// What the model wrote before its answer in the turns after `mark`, as native recorded it: the
/// text of each message native marked as commentary, in order, until the first one it marked as the
/// final answer there. Compared with what the wrapper streamed, never retained. Each commentary
/// message, also an earlier turn's or a later one, must be in a turn and hold one or more text parts,
/// or the log is unreadable.
pub fn commentary(home: &Path, session: &str, mark: &Mark) -> Result<Vec<String>, String> {
    let Some(log) = read(home, session)? else {
        return Ok(vec![]);
    };
    let (mut said, mut answered) = (vec![], false);
    for (turns, item) in &log.items {
        let turn = turns.checked_sub(1).and_then(|last| log.turns.get(last));
        if item["type"] == "AgentMessage" && item["phase"] == "final_answer" {
            // What came after the answer did not come before it.
            let id = turn.map(turn_id).transpose()?;
            answered |= id.is_some_and(|id| !(mark.0).contains(id));
            continue;
        }
        if item["type"] != "AgentMessage" || item["phase"] != "commentary" {
            continue;
        }
        let parts = (item["content"].as_array())
            .filter(|parts| !parts.is_empty())
            .ok_or("native message has no text")?;
        let text: Option<String> = (parts.iter())
            .map(|part| match part["type"].as_str() {
                Some("Text") => part["text"].as_str(),
                _ => None,
            })
            .collect();
        let text = text.ok_or("native message has no text")?;
        let own = !(mark.0).contains(turn_id(turn.ok_or("native message belongs to no turn")?)?);
        if own && !answered {
            said.push(text);
        }
    }
    Ok(said)
}
/// A shell that runs exactly `command`.
fn shell(argv: &Value, command: &str) -> bool {
    let given: Option<Vec<_>> =
        (argv.as_array()).and_then(|given| given.iter().map(Value::as_str).collect());
    matches!(given.as_deref(), Some(["bash" | "/bin/bash", "-c" | "-lc", own]) if *own == command)
}
/// The shell tools of the pinned revision: one text, or the arguments of the shell that runs it.
fn runs(call: &codex::RolloutResponseItemPayload, command: &str) -> bool {
    let arguments: Value = (call.arguments.as_deref())
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    let text = |key: &str| arguments[key].as_str().map(str::trim) == Some(command);
    match (call.kind.as_deref(), call.name.as_deref()) {
        (Some("function_call"), Some("exec_command")) => text("cmd"),
        (Some("function_call"), Some("shell_command")) => text("command"),
        (Some("function_call"), Some("shell")) => shell(&arguments["command"], command),
        _ => false,
    }
}

fn project(
    meta: &Value,
    turn: &Value,
    version: &str,
    (cwd, extra): Folders<'_>,
    source: Source<'_>,
) -> Result<TurnSettings, String> {
    let text = |path: &Path| {
        path.to_str()
            .map(String::from)
            .ok_or("non-UTF8 native folder")
    };
    let cwd = text(cwd)?;
    let extra: Vec<String> = extra.map(text).transpose()?.into_iter().collect();
    let roots: Vec<&String> = [&cwd].into_iter().chain(&extra).collect();
    let policy = &turn["sandbox_policy"];
    let parent = &meta["forked_from_id"];
    Ok(TurnSettings {
        version_matches: meta["cli_version"] == version,
        provider_openai: meta["model_provider"] == "openai",
        model_reviewed: turn["model"] == super::REVIEWED_MODEL,
        approval: approval(&turn["approval_policy"]),
        reviewer_user: turn["approvals_reviewer"] == "user",
        sandbox_mode: match policy["type"].as_str() {
            Some("read-only") => Some(Sandbox::ReadOnly),
            Some("workspace-write") => Some(Sandbox::WorkspaceWrite),
            Some("danger-full-access") => Some(Sandbox::DangerFullAccess),
            _ => None,
        },
        sandbox_narrow: narrow(policy, &extra),
        cwd_matches: turn["cwd"] == cwd.as_str(),
        roots_match: turn["workspace_roots"] == serde_json::json!(roots),
        source_matches: match source {
            Source::New => parent.is_null(),
            Source::Continued => true,
            Source::Forked(from) => parent.as_str().is_some_and(|id| from.contains(&id)),
        },
    })
}

/// Whether native may write nothing beyond the project and the folder a request allowed.
/// `SandboxPolicy` in codex-rs/protocol/src/protocol.rs at the pinned revision leaves out an empty
/// list of writable roots, and read-only's network access when it is off. It always writes
/// workspace-write's. Full access has neither, so nothing is narrower than its name.
fn narrow(policy: &Value, extra: &[String]) -> bool {
    let off = &policy["network_access"];
    match policy["type"].as_str() {
        Some("workspace-write") => {
            let roots = &policy["writable_roots"];
            *off == false
                && match extra {
                    [] => roots.is_null() || *roots == serde_json::json!([]),
                    allowed => *roots == serde_json::json!(allowed),
                }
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
        .get("granular")?
        .as_object()
        .filter(|o| o.len() == 5)?;
    let flag = |key: &str| controls.get(key).and_then(Value::as_bool);
    Some(ThreadApproval::Granular {
        sandbox_approval: flag("sandbox_approval")?,
        rules: flag("rules")?,
        mcp_elicitations: flag("mcp_elicitations")?,
        // Native always writes both members, so an absent one is unknown rather than false.
        request_permissions: flag("request_permissions")?,
        skill_approval: flag("skill_approval")?,
    })
}
