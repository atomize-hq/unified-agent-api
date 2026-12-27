//! Whether there is a session to continue. `claude --print --continue` does not say when there is none:
//! it starts a new one.
use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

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
        let names = [std::fs::canonicalize(&cwd).ok(), Some(cwd)]
            .into_iter()
            .flatten()
            .map(|path| folder_name(&path));
        let names: Vec<_> = names.collect();
        let folders = std::fs::read_dir(home.join("projects"))
            .into_iter()
            .flatten();
        folders.flatten().any(|folder| {
            let found = folder.file_name().to_string_lossy().into_owned();
            names.iter().any(|name| is_folder(&found, name)) && holds_session(&folder.path())
        })
    }

    pub(super) fn variable(&self, name: &str) -> Option<OsString> {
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

    fn absolute_working_dir(&self) -> Option<PathBuf> {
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

fn holds_session(folder: &Path) -> bool {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    files
        .map(|file| file.path())
        .any(|file| file.extension().is_some_and(|kind| kind == "jsonl"))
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
        std::fs::write(sessions.join("id.jsonl"), "{}\n").unwrap();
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
