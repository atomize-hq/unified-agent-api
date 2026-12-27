//! Reads setting names from Claude Code's exported native schema, or from the JavaScript settings
//! objects and hook-event list in older builds.

use std::{collections::BTreeSet, fs, path::Path, process::Command};

use serde_json::Value;

const MAIN: &[u8] = b"{$schema:";
/// Each group of settings that can be left out of a build has this before its object.
const GROUP: &[u8] = b"buildGate:";
const GROUP_OBJECT: &[u8] = b"shape:()=>({";
const HOOK_EVENTS: &[u8] = b"[\"PreToolUse\",\"PostToolUse\"";
/// No object is longer. It keeps a wrong start from reading the whole program.
const LONGEST: usize = 300_000;

pub fn read(program: &Path, home: &Path) -> Result<BTreeSet<String>, String> {
    let bytes = fs::read(program).map_err(|error| error.to_string())?;
    // Native builds no longer contain JavaScript source. This early, model-free switch is embedded in
    // builds that export their schema; never send it to an older build that does not have it.
    if places(&bytes, b"--settings-schema").next().is_some() {
        let output = Command::new(program)
            .arg("--settings-schema")
            .env("HOME", home)
            .env("CLAUDE_CONFIG_DIR", home)
            .env("DISABLE_AUTOUPDATER", "1")
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err("Claude Code could not export its settings schema".into());
        }
        return names_in(&output.stdout);
    }
    names_in(&bytes)
}

fn names_in(program: &[u8]) -> Result<BTreeSet<String>, String> {
    if let Ok(schema) = serde_json::from_slice::<Value>(program) {
        let properties = schema["properties"]
            .as_object()
            .ok_or("Claude Code's settings schema has no properties")?;
        let events = schema["properties"]["hooks"]["propertyNames"]["enum"]
            .as_array()
            .ok_or("Claude Code's settings schema has no hook names")?;
        let mut names: BTreeSet<_> = properties.keys().cloned().collect();
        for event in events {
            let event = event
                .as_str()
                .ok_or("Claude Code's settings schema has an invalid hook name")?;
            names.insert(format!("hooks.{event}"));
        }
        if ![
            "permissions",
            "sandbox",
            "cleanupPeriodDays",
            "hooks.PermissionRequest",
        ]
        .iter()
        .all(|name| names.contains(*name))
        {
            return Err("Claude Code's settings schema is incomplete".into());
        }
        return Ok(names);
    }
    let missing = |what: &str| format!("Claude Code's {what} is not where it was in 2.1.274");
    let objects = places(program, MAIN).filter_map(|at| keys(&program[at..]));
    let mut objects = objects.map(|(names, _)| names);
    let is_main = |names: &BTreeSet<String>| {
        let known = ["permissions", "hooks", "sandbox", "cleanupPeriodDays"];
        known.iter().all(|name| names.contains(*name))
    };
    let mut names = objects
        .find(is_main)
        .ok_or_else(|| missing("list of settings"))?;

    let mut groups = 0;
    for at in places(program, GROUP) {
        let near = &program[at..program.len().min(at + 200)];
        let Some(object) = places(near, GROUP_OBJECT).next() else {
            continue;
        };
        let start = at + object + GROUP_OBJECT.len() - 1;
        let (more, _) = keys(&program[start..]).ok_or_else(|| missing("group of settings"))?;
        names.extend(more);
        groups += 1;
    }
    if groups == 0 {
        return Err(missing("groups of settings"));
    }

    let events = places(program, HOOK_EVENTS).filter_map(|at| words(&program[at..]));
    let events = events
        .max_by_key(Vec::len)
        .filter(|events| events.contains(&"PermissionRequest"))
        .ok_or_else(|| missing("list of hooks"))?;
    names.extend(events.iter().map(|event| format!("hooks.{event}")));
    Ok(names)
}

fn places<'a>(text: &'a [u8], what: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    let first = what[0];
    let starts = text
        .iter()
        .enumerate()
        .filter(move |(_, byte)| **byte == first);
    starts
        .map(|(at, _)| at)
        .filter(move |at| text[*at..].starts_with(what))
}

/// The words of `["a","b"]`.
fn words(text: &[u8]) -> Option<Vec<&str>> {
    let end = text.iter().take(LONGEST).position(|byte| *byte == b']')?;
    let list = std::str::from_utf8(&text[1..end]).ok()?;
    let words = list
        .split(',')
        .map(|word| word.strip_prefix('"')?.strip_suffix('"'));
    words.collect()
}

/// The names in the object that starts here, and where it ends. An object that is only sometimes a part of
/// it (`...x&&{name:…}`) counts too.
fn keys(text: &[u8]) -> Option<(BTreeSet<String>, usize)> {
    let mut names = BTreeSet::new();
    let (mut at, mut depth) = (1, 0);
    let (mut is_name, mut is_part) = (true, false);
    while at < text.len().min(LONGEST) {
        match text[at] {
            quote @ (b'"' | b'\'' | b'`') => {
                let end = end_of_text(text, at, quote)?;
                if depth == 0 && is_name && text.get(end + 1) == Some(&b':') {
                    names.insert(String::from_utf8_lossy(&text[at + 1..end]).into_owned());
                }
                is_name = false;
                at = end;
            }
            b'.' if depth == 0 && is_name && text[at..].starts_with(b"...") => {
                (is_name, is_part) = (false, true);
                at += 2;
            }
            b'{' if depth == 0 && is_part => {
                let (more, end) = keys(&text[at..])?;
                names.extend(more);
                at += end;
            }
            b'{' | b'(' | b'[' => depth += 1,
            b'}' | b')' | b']' if depth == 0 => return Some((names, at)),
            b'}' | b')' | b']' => depth -= 1,
            b',' if depth == 0 => (is_name, is_part) = (true, false),
            _ if depth == 0 && is_name => {
                let is_word =
                    |byte: &&u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$');
                let length = text[at..].iter().take_while(is_word).count();
                if length > 0 && text.get(at + length) == Some(&b':') {
                    names.insert(String::from_utf8_lossy(&text[at..at + length]).into_owned());
                }
                is_name = false;
                at += length.max(1) - 1;
            }
            _ => {}
        }
        at += 1;
    }
    None
}

fn end_of_text(text: &[u8], start: usize, quote: u8) -> Option<usize> {
    let mut at = start + 1;
    while *text.get(at)? != quote {
        at += if text[at] == b'\\' { 2 } else { 1 };
    }
    Some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_settings_schema_lists_every_setting_and_hook() {
        let schema =
            include_bytes!("../../../tests/fixtures/claude_code/settings-schema-2.1.352.json");
        let names = names_in(schema).unwrap();
        let sorted: BTreeSet<_> = include_str!("setting_names.txt")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split_whitespace().nth(1))
            .map(str::to_string)
            .collect();
        assert_eq!(names, sorted);
        for name in [
            "lockedEffortLevel",
            "hooks.Interrupt",
            "hooks.PreSkillShellCommand",
        ] {
            assert!(names.contains(name));
        }
    }

    const HOOKS: &str =
        r#"x=["PreToolUse","PostToolUse"];y=["PreToolUse","PostToolUse","PermissionRequest"];"#;
    const GROUPS: &str =
        r#"T={a:{buildGate:()=>!0,shape:()=>({autoMode:u({allow:o()}),skip:H()})}};"#;

    fn program(main: &str) -> String {
        format!("z={{$schema:o(),other:1}};u({main}).passthrough();{GROUPS}{HOOKS}")
    }

    #[test]
    fn names_come_from_the_list_the_groups_and_the_hooks() {
        let main = r#"{$schema:o().describe("a, b: {"),"permissions":u({allow:o()}),hooks:h,...g&&{idp:u({a:1})},
            ...!1,...N(e),sandbox:{enabled:1},cleanupPeriodDays:E().int().describe('it\'s, no:')}"#
            .replace("\n            ", "");
        let names = names_in(program(&main).as_bytes()).unwrap();
        let expected = [
            "$schema",
            "autoMode",
            "cleanupPeriodDays",
            "hooks",
            "hooks.PermissionRequest",
            "hooks.PostToolUse",
            "hooks.PreToolUse",
            "idp",
            "permissions",
            "sandbox",
            "skip",
        ];
        assert_eq!(names, expected.map(str::to_string).into());
    }

    /// A new version that holds them in another way must not look like one with few settings.
    #[test]
    fn a_program_without_the_list_is_an_error() {
        assert!(names_in(program("{$schema:o(),hooks:h}").as_bytes()).is_err());
        assert!(names_in(b"").is_err());
        let main = "{$schema:1,permissions:1,hooks:1,sandbox:1,cleanupPeriodDays:1}";
        assert!(names_in(program(main).as_bytes()).is_ok());
        assert!(names_in(program(main).replace("buildGate", "x").as_bytes()).is_err());
        assert!(names_in(
            program(main)
                .replace("\"PermissionRequest\"", "x")
                .as_bytes()
        )
        .is_err());
    }
}
