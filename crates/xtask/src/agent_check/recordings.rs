//! Keeps what the real CLI printed, with local paths, names and ports replaced.

use std::{fmt::Write as _, fs, io, path::Path};

const COMPUTER: &str = "computer-name";

/// The scenarios worth keeping: every kind of event, failure and session the CLI printed.
const KEPT: [&str; 15] = [
    "answer",
    "two-messages",
    "shell",
    "failed-command",
    "file-edit",
    "web-search",
    "to-do-list",
    "sub-agent",
    "MCP-tool",
    "sign-in",
    "usage-limit",
    "rejected-model",
    "server-error",
    "session",
    "fork",
];

/// Whether a scenario's name, less its route, is one of those.
pub fn kept(name: &str) -> bool {
    KEPT.contains(&scenario(name))
}

/// How many of a scenario's runs to keep. Only sessions differ from one run to the next.
pub fn runs_kept(name: &str) -> usize {
    match scenario(name) {
        "session" | "fork" => usize::MAX,
        _ => 1,
    }
}

fn scenario(name: &str) -> &str {
    name.strip_prefix("run-").unwrap_or(name)
}

/// One run's output, named after its route and scenario.
#[derive(Clone)]
pub struct Recording {
    pub name: String,
    pub arguments: String,
    pub output: String,
}

/// Text that names this computer or its user, longest first, and what stands for it.
pub fn private_words(repo: &Path, root: &Path, temp: &Path) -> Vec<(String, &'static str)> {
    let env = |name: &str| std::env::var(name).unwrap_or_default();
    let host = std::process::Command::new("hostname").output();
    let host = host.map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string());
    let host = host.unwrap_or_default();
    let short_host = host.split('.').next().unwrap_or_default().to_string();
    // Claude Code names a folder after another one like this.
    let root_as_name = root.display().to_string();
    let root_as_name = root_as_name.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    let mut words = vec![
        (root_as_name, "-check"),
        (temp.display().to_string(), "/check/temp"),
        (root.display().to_string(), "/check"),
        (repo.display().to_string(), "/repo"),
        (env("HOME"), "/home-folder"),
        (host, COMPUTER),
        (short_host, COMPUTER),
        (env("USER"), "user-name"),
    ];
    words.retain(|(word, _)| word.len() > 2);
    words
}

fn without_private(text: &str, words: &[(String, &'static str)]) -> String {
    let mut text = text.to_string();
    for (word, stand_in) in words {
        text = text.replace(word.as_str(), stand_in);
    }
    for (pattern, stand_in) in [
        (r"127\.0\.0\.1:\d+", "127.0.0.1:0"),
        (
            r#""installationId":"[^"]*""#,
            r#""installationId":"installation-id""#,
        ),
    ] {
        let pattern = regex::Regex::new(pattern).expect("a fixed pattern");
        text = pattern.replace_all(&text, stand_in).into_owned();
    }
    text
}

/// Replaces the recordings in `folder`.
pub fn write(
    folder: &Path,
    recordings: &[Recording],
    words: &[(String, &'static str)],
) -> io::Result<usize> {
    if folder.exists() {
        fs::remove_dir_all(folder)?;
    }
    fs::create_dir_all(folder)?;
    let mut index = String::from(
        "# Recordings\n\n\
         What the real CLI of this version printed on its standard output. Made by\n\
         `cargo run -p xtask -- agent check <agent> --record`, which answers as the model. Only\n\
         local paths, names and ports were replaced. Do not edit these by hand.\n\n\
         | File | Arguments |\n|---|---|\n",
    );
    let mut recordings: Vec<_> = recordings.iter().collect();
    recordings.sort_by(|a, b| a.name.cmp(&b.name));
    for recording in &recordings {
        let file = format!("{}.jsonl", recording.name);
        fs::write(
            folder.join(&file),
            without_private(&recording.output, words),
        )?;
        let arguments = without_private(&recording.arguments, words);
        let _ = writeln!(index, "| `{file}` | `{}` |", arguments.replace('|', "\\|"));
    }
    fs::write(folder.join("README.md"), index)?;
    Ok(recordings.len())
}

#[cfg(test)]
mod tests {
    use super::{super::bench, *};

    #[test]
    fn local_words_are_replaced() {
        let words = [
            ("/me/run".to_string(), "/check"),
            ("me".to_string(), "user-name"),
        ];
        let text = without_private("/me/run/work me http://127.0.0.1:5123/v1", &words);
        assert_eq!(text, "/check/work user-name http://127.0.0.1:0/v1");
    }

    #[test]
    fn stored_recordings_name_no_computer() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/recordings");
        let mut folders = vec![std::path::PathBuf::from(root)];
        let mut files = 0;
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                files += 1;
                let text = fs::read_to_string(&path).unwrap();
                for word in [
                    "/Users/",
                    "/home/",
                    "/private/",
                    "/var/folders/",
                    bench::UNKNOWN_NAME,
                ] {
                    assert!(!text.contains(word), "{} has {word}", path.display());
                }
                for (key, stand_in) in [
                    ("serverName", COMPUTER),
                    ("installationId", "installation-id"),
                ] {
                    let named = text.matches(&format!("\"{key}\":")).count();
                    let safe = format!("\"{key}\":\"{stand_in}\"");
                    assert_eq!(named, text.matches(&safe).count(), "{}", path.display());
                }
            }
        }
        assert!(files > 1);
    }
}
