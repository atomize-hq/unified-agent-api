//! Whether there is a session to continue. `claude --print --continue` does not say when there is none:
//! it starts a new one.
use std::{
    env,
    ffi::OsString,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use serde_json::Value;

use super::ClaudeClient;
use crate::home::CONFIG_DIR_ENV;

/// Claude Code cuts the name of a project's folder here and puts a hash after it.
const LONGEST_NAME: usize = 200;

impl ClaudeClient {
    /// Whether Claude Code has a session of the working folder that `--continue` could go on with.
    pub fn has_session_to_continue(&self) -> bool {
        let (Some(home), Some(cwd)) = (self.config_dir(), self.absolute_working_dir()) else {
            return false;
        };
        // Claude Code sees the real path. Outside of it, the path as given does no harm.
        let paths = [std::fs::canonicalize(&cwd).ok(), Some(cwd)];
        let paths: Vec<_> = paths.into_iter().flatten().collect();
        let folders = std::fs::read_dir(home.join("projects"))
            .into_iter()
            .flatten();
        folders.flatten().any(|folder| {
            let found = folder.file_name().to_string_lossy().into_owned();
            let mut own = paths
                .iter()
                .filter(|path| is_folder(&found, &folder_name(path)));
            own.any(|path| holds_session(&folder.path(), path))
        })
    }

    /// What Claude Code finds in an environment variable that is not empty.
    pub fn variable(&self, name: &str) -> Option<OsString> {
        let own = self.env.get(name).map(OsString::from);
        own.or_else(|| env::var_os(name))
            .filter(|value| !value.is_empty())
    }

    /// Where Claude Code keeps the user's settings and sessions.
    pub fn config_dir(&self) -> Option<PathBuf> {
        let named = self.variable(CONFIG_DIR_ENV).map(PathBuf::from);
        named.or_else(|| Some(self.home_dir()?.join(".claude")))
    }

    /// The user's home folder, as Claude Code sees it.
    pub fn home_dir(&self) -> Option<PathBuf> {
        let home = self.variable("HOME");
        home.or_else(|| self.variable("USERPROFILE"))
            .map(PathBuf::from)
    }

    /// Where Claude Code and its sandbox put temporary files.
    pub fn temp_dir(&self) -> PathBuf {
        let named = ["TMPDIR", "TMP", "TEMP"].iter();
        let mut named = named.filter_map(|name| self.variable(name));
        named.next().map_or_else(|| "/tmp".into(), PathBuf::from)
    }

    pub(super) fn absolute_working_dir(&self) -> Option<PathBuf> {
        let here = env::current_dir().ok();
        match (&self.working_dir, here) {
            (Some(dir), Some(here)) => Some(here.join(dir)),
            (Some(dir), None) => Some(dir.clone()),
            (None, here) => here,
        }
    }
}

fn folder_name(project: &Path) -> String {
    let path = project.to_string_lossy();
    // JavaScript counts a letter outside the basic plane as two.
    path.encode_utf16()
        .map(|unit| match char::from_u32(u32::from(unit)) {
            Some(letter) if letter.is_ascii_alphanumeric() => letter,
            _ => '-',
        })
        .collect()
}

fn is_folder(found: &str, name: &str) -> bool {
    if name.len() <= LONGEST_NAME {
        return found == name;
    }
    found
        .strip_prefix(&name[..LONGEST_NAME])
        .is_some_and(|hash| hash.starts_with('-'))
}

/// A session is there once something was said in it. Files of sub-agents don't count.
fn holds_session(folder: &Path, project: &Path) -> bool {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    files.map(|file| file.path()).any(|file| {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        name.ends_with(".jsonl") && !name.starts_with("agent-") && is_session(&file, project)
    })
}

fn is_session(file: &Path, project: &Path) -> bool {
    // Opening a pipe could wait for ever.
    if !file.is_file() {
        return false;
    }
    let Ok(file) = std::fs::File::open(file) else {
        return false;
    };
    let lines = BufReader::new(file).split(b'\n').map_while(Result::ok);
    let mut lines = lines.filter_map(|line| serde_json::from_slice::<Value>(&line).ok());
    lines.any(|line| {
        let said = line["type"] == "user" || line["type"] == "assistant";
        // Two projects with long names can look the same from outside.
        let ours = line["cwd"]
            .as_str()
            .map_or(true, |cwd| Path::new(cwd) == project);
        said && ours && line["isSidechain"] != true
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_counts_only_for_its_own_folder() {
        let place = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(place.path()).unwrap();
        let (home, work) = (root.join("home"), root.join("a work_1"));
        std::fs::create_dir_all(&work).unwrap();
        let client = |work: &Path| {
            let client = ClaudeClient::builder().claude_home(&home);
            client.working_dir(work).build()
        };
        assert!(!client(&work).has_session_to_continue());

        let sessions = home.join("projects").join(folder_name(&work));
        assert!(sessions.to_string_lossy().ends_with("-a-work-1"));
        std::fs::create_dir_all(sessions.join("memory")).unwrap();
        assert!(!client(&work).has_session_to_continue());
        #[cfg(unix)]
        {
            let pipe = sessions.join("pipe.jsonl");
            let made = std::process::Command::new("mkfifo").arg(&pipe).status();
            assert!(made.unwrap().success());
            assert!(!client(&work).has_session_to_continue());
        }
        // None of these is a session that can go on.
        let file = sessions.join("id.jsonl");
        for (file, line) in [
            (&file, r#"{"type":"queue-operation"}"#),
            (&file, r#"{"type":"user","isSidechain":true}"#),
            (&file, r#"{"type":"user","cwd":"/other"}"#),
            (&sessions.join("agent-1.jsonl"), r#"{"type":"user"}"#),
        ] {
            std::fs::write(file, format!("{line}\n")).unwrap();
            assert!(!client(&work).has_session_to_continue(), "{line}");
        }
        let said = serde_json::json!({"type": "user", "cwd": work});
        std::fs::write(&file, format!("no JSON\n{said}\n")).unwrap();
        assert!(client(&work).has_session_to_continue());
        assert!(!client(&root).has_session_to_continue());
    }

    #[test]
    fn a_long_name_is_cut_and_has_a_hash() {
        let name = folder_name(Path::new(&format!("/{}", "a".repeat(300))));
        let cut = &name[..LONGEST_NAME];
        assert!(is_folder(&format!("{cut}-1x2y"), &name));
        assert!(!is_folder(cut, &name));
        assert!(!is_folder("-other", &name));
        // The crab is two units, so two dashes.
        assert_eq!(folder_name(Path::new("/é/🦀")), "-----");
    }
}
