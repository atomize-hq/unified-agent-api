//! The names of Claude Code's settings and hook events, from the program itself.
//!
//! `--settings-schema` prints most of them. It leaves out those that Claude Code keeps for itself, which count
//! all the same. So the program is also given every name that is in our list, and every word that stands
//! alone in it, with a value that no setting takes: one it does not know comes back unchanged.
//!
//! A new one of these is not found when its name stands in the program only together with others.
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

use serde_json::{json, Map, Value};

/// So many at once. The program needs less than a tenth of a second for them.
const AT_ONCE: usize = 1500;
const KNOWN_EVENT: &str = "PreToolUse";
const QUESTION: &str =
    "{\"type\":\"control_request\",\"request_id\":\"names\",\"request\":{\"subtype\":\"get_settings\"}}\n";

pub fn read(
    program: &Path,
    home: &Path,
    known: &BTreeSet<&str>,
) -> Result<BTreeSet<String>, String> {
    let schema = output(program, home, &["--settings-schema"], "")?;
    let mut names = in_schema(&schema)?;
    let bytes = fs::read(program).map_err(|error| error.to_string())?;
    let mut words = words(&bytes);
    let known = known.iter().map(|name| name.trim_start_matches("hooks."));
    words.extend(known.map(str::to_string));

    let is_event = |word: &String| word.starts_with(|first: char| first.is_ascii_uppercase());
    let (events, settings): (Vec<_>, Vec<_>) = words.into_iter().partition(is_event);
    let settings: Vec<_> = settings
        .into_iter()
        .filter(|word| !names.contains(word))
        .collect();
    for some in settings.chunks(AT_ONCE) {
        find(some, &mut names, &mut |some| {
            let given: Map<_, _> = some
                .iter()
                .map(|name| (name.clone(), json!([[]])))
                .collect();
            let given = Value::Object(given);
            Ok(taken(program, home, &given)?.as_ref() == Some(&given))
        })?;
    }
    for some in events.chunks(AT_ONCE) {
        // An event that it does not know is left out. One that it does know shows that it took the others.
        let known = [KNOWN_EVENT.to_string()];
        let given: Map<_, _> = some
            .iter()
            .chain(&known)
            .map(|name| (name.clone(), json!([])))
            .collect();
        let answer = taken(program, home, &json!({ "hooks": given }))?.unwrap_or_default();
        if !answer["hooks"][KNOWN_EVENT].is_array() {
            return Err("Claude Code did not say which hook events it knows".into());
        }
        let events = answer["hooks"].as_object().into_iter().flatten();
        names.extend(events.map(|(event, _)| format!("hooks.{event}")));
    }
    Ok(names)
}

fn in_schema(schema: &str) -> Result<BTreeSet<String>, String> {
    let schema: Value = serde_json::from_str(schema)
        .map_err(|error| format!("Claude Code's list of settings: {error}"))?;
    let settings = &schema["properties"];
    let events = settings["hooks"]["propertyNames"]["enum"].as_array();
    let (Some(settings), Some(events)) = (settings.as_object(), events) else {
        return Err("Claude Code's list of settings has another form than in 2.1.352".into());
    };
    let events = events.iter().filter_map(Value::as_str);
    let events = events.map(|event| format!("hooks.{event}"));
    Ok(settings.keys().cloned().chain(events).collect())
}

/// Every word that could be the name of a setting or an event.
fn words(program: &[u8]) -> BTreeSet<String> {
    let runs = program.split(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_');
    let runs = runs.filter(|run| (4..=46).contains(&run.len()) && run[0].is_ascii_alphabetic());
    let runs = runs.filter(|run| !run.contains(&b'_'));
    runs.map(|run| String::from_utf8_lossy(run).into_owned())
        .collect()
}

/// Adds those that the program knows. `unknown` says whether it knows none of them.
fn find(
    some: &[String],
    names: &mut BTreeSet<String>,
    unknown: &mut dyn FnMut(&[String]) -> Result<bool, String>,
) -> Result<(), String> {
    if some.is_empty() || unknown(some)? {
        return Ok(());
    }
    if let [name] = some {
        names.insert(name.clone());
        return Ok(());
    }
    let (first, second) = some.split_at(some.len() / 2);
    find(first, names, unknown)?;
    find(second, names, unknown)
}

/// What the program makes of these settings. Nothing when it takes none, as after one wrong value.
fn taken(program: &Path, home: &Path, settings: &Value) -> Result<Option<Value>, String> {
    let file = home.join("given.json");
    fs::write(&file, settings.to_string()).map_err(|error| error.to_string())?;
    let file = file.display().to_string();
    let arguments = [
        "--print",
        "--verbose",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--no-session-persistence",
        "--strict-mcp-config",
        "--settings",
        &file,
    ];
    let output = output(program, home, &arguments, QUESTION)?;
    let lines = output
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok());
    let mut answers = lines.filter(|line| line["type"] == "control_response");
    let answer = answers
        .next()
        .ok_or("Claude Code did not say its settings")?;
    let sources = answer["response"]["response"]["sources"].as_array();
    let sources = sources.ok_or("Claude Code's answer names no sources")?;
    let own = sources
        .iter()
        .find(|source| source["source"] == "flagSettings");
    Ok(own.map(|source| source["settings"].clone()))
}

/// Nothing of the person running this reaches the program, and it reaches no server.
fn output(program: &Path, home: &Path, arguments: &[&str], input: &str) -> Result<String, String> {
    let failed = |error: std::io::Error| format!("ask Claude Code for its settings: {error}");
    const NOWHERE: &str = "http://127.0.0.1:9";
    let mut child = Command::new(program)
        .args(arguments)
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("HOME", home)
        .env("CLAUDE_CONFIG_DIR", home.join("settings"))
        .env("DISABLE_AUTOUPDATER", "1")
        .env("ANTHROPIC_API_KEY", "none")
        .env("ANTHROPIC_BASE_URL", NOWHERE)
        .env("HTTPS_PROXY", NOWHERE)
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes()).map_err(failed)?;
    }
    let output = child.wait_with_output().map_err(failed)?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_schema_names_settings_and_events() {
        let schema = r#"{"properties": {"model": {}, "hooks": {"propertyNames": {"enum": ["PreToolUse"]}}}}"#;
        let names: Vec<_> = in_schema(schema).unwrap().into_iter().collect();
        assert_eq!(names, ["hooks", "hooks.PreToolUse", "model"]);
        assert!(in_schema(r#"{"properties": {"model": {}}}"#).is_err());
        assert!(in_schema("no").is_err());
    }

    #[test]
    fn only_words_that_stand_alone_can_be_names() {
        let words = words(b"\x00quietHours\x01a_name x.remoteTools=1 9lives PreToolUse;abc");
        let words: Vec<_> = words.into_iter().collect();
        assert_eq!(words, ["PreToolUse", "quietHours", "remoteTools"]);
    }

    #[test]
    fn known_names_are_found_among_many_with_few_questions() {
        let words: Vec<_> = (0..1000).map(|at| format!("word{at}")).collect();
        let hidden = ["word0", "word1", "word640", "word999"];
        let (mut names, mut asked) = (BTreeSet::new(), 0);
        let mut unknown = |some: &[String]| {
            asked += 1;
            Ok(!some.iter().any(|name| hidden.contains(&name.as_str())))
        };
        find(&words, &mut names, &mut unknown).unwrap();
        assert_eq!(names, hidden.map(str::to_string).into());
        assert!(asked < 80, "{asked}");
    }
}
