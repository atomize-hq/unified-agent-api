//! The folders that a `read_only` run has to close. Claude Code has no way to close them all at once.
use std::{
    fs,
    path::{Path, PathBuf},
};

use claude_code::ClaudeClient;
use serde_json::Value;

use super::{from_anywhere, real, saved, texts, Run};

/// Claude Code's sandbox always opens these, beside the working folder and its own temporary one.
const OPEN_IN_HOME: &[&str] = &[".npm/_logs", ".claude/debug"];
const ALWAYS_OPEN: &[&str] = &["/tmp/claude", "/private/tmp/claude"];

/// Without the ones inside the working folder or around it. Commands and tools can read everywhere.
pub(super) fn apart(dirs: Vec<PathBuf>, working_dir: Option<&Path>) -> Vec<PathBuf> {
    let work = working_dir.map(real);
    let nested = |dir: &Path| {
        let work = work.as_ref();
        work.is_some_and(|work| dir != *work && (dir.starts_with(work) || work.starts_with(dir)))
    };
    let mut dirs = dirs;
    dirs.retain(|dir| !nested(&real(dir)));
    dirs
}

/// The folders that commands could write in.
pub(super) struct Open {
    /// What the run and the settings open.
    folders: Vec<PathBuf>,
    /// Always open, and Claude Code can make them during the run.
    always: Vec<PathBuf>,
    /// Open only in some runs.
    others: Vec<PathBuf>,
}

impl Open {
    pub(super) fn names(&self) -> Vec<String> {
        let folders = self.folders.iter().chain(&self.others);
        // The sandbox would create one that is not there. Commands can't, with the folder around it closed.
        let there = folders.filter_map(|folder| {
            let real = fs::canonicalize(folder).ok()?;
            Some([folder.clone(), real])
        });
        let always = self.always.iter().map(|it| [it.clone(), real(it)]);
        let names = there.chain(always).flatten();
        let mut names: Vec<_> = names.map(|it| it.to_string_lossy().into_owned()).collect();
        names.sort();
        names.dedup();
        names
    }

    /// On Linux Claude Code hides files that are not in the working folder, so that nobody makes them. It skips that
    /// in a closed folder, but not when another open one lies inside. Then every command fails.
    pub(super) fn conflict(&self, working_dir: Option<&Path>, temp: &Path) -> Option<String> {
        let work = real(working_dir?);
        let there = self.folders.iter().filter(|folder| folder.exists());
        let open: Vec<_> = there.chain(&self.always).map(|it| real(it)).collect();
        let around = open.iter().filter(|folder| work.starts_with(folder));
        let nested = around.flat_map(|outer| {
            let inner = open.iter().map(PathBuf::as_path).chain([temp]);
            let inner = inner.filter(move |inner| inner != outer && inner.starts_with(outer));
            inner.map(move |inner| (outer, inner))
        });
        let (outer, inner) = nested.into_iter().next()?;
        let reason = format!(
            "the sandbox cannot be enforced: at read_only Claude Code runs no command when {} lies inside {} and both \
             are folders that it or the settings open for writing",
            inner.display(),
            outer.display()
        );
        cfg!(target_os = "linux").then_some(reason)
    }
}

pub(super) fn open_folders(run: &Run<'_>, answer: &Value, client: &ClaudeClient) -> Open {
    let mut folders: Vec<PathBuf> = run.add_dirs.clone();
    folders.extend(run.working_dir.map(Path::to_path_buf));
    let mut others: Vec<_> = folders.iter().flat_map(|dir| git_folders(dir)).collect();
    others.extend(shared_temp_folders(&client.temp_dir()));
    let home = client.home_dir();
    let home = home.as_deref();
    let in_home = home.into_iter();
    let in_home = in_home.flat_map(|home| OPEN_IN_HOME.iter().map(|name| home.join(name)));
    let always = ALWAYS_OPEN.iter().map(PathBuf::from).chain(in_home);
    let always = always.collect();

    let config_dir = client.config_dir();
    for (settings, folder) in saved(answer, config_dir.as_deref(), run.working_dir) {
        // A rule that allows edits below a folder also opens it for commands, whatever else counts.
        let rules = texts(&settings["permissions"]["allow"]).filter_map(|rule| {
            let rule = from_anywhere(rule, folder);
            let path = rule.strip_prefix("Edit(")?;
            Some(path.strip_suffix(')').unwrap_or(path).to_string())
        });
        let added = texts(&settings["permissions"]["additionalDirectories"])
            .chain(texts(&settings["sandbox"]["filesystem"]["allowWrite"]))
            .map(str::to_string);
        for path in added.chain(rules) {
            // As far as it names one folder. `//` is an older way to write an absolute path.
            let path = path.split(['*', '?', '[']).next().unwrap_or_default();
            let path = path
                .strip_prefix('/')
                .filter(|rest| rest.starts_with('/'))
                .unwrap_or(path);
            match (path.strip_prefix('~'), home) {
                (Some(rest), Some(home)) => folders.push(home.join(rest.trim_start_matches('/'))),
                // Which of the two a relative path starts from depends on the setting.
                _ => {
                    let starts = [folder, run.working_dir];
                    folders.extend(starts.into_iter().flatten().map(|start| start.join(path)));
                }
            }
        }
    }
    Open {
        folders,
        always,
        others,
    }
}

/// In a linked worktree the sandbox opens the folder of the main repository, for commits.
fn git_folders(dir: &Path) -> Vec<PathBuf> {
    let link = dir.ancestors().map(|dir| dir.join(".git"));
    let Some(link) = link.into_iter().find(|link| link.exists()) else {
        return Vec::new();
    };
    // Each file names the next folder, seen from its own.
    let named = |file: PathBuf, start: &str| {
        let text = fs::read_to_string(&file).ok()?;
        let path = text.trim().strip_prefix(start)?.trim().to_string();
        Some(file.parent()?.join(path))
    };
    let own = named(link.clone(), "gitdir:").unwrap_or(link);
    let common = named(own.join("commondir"), "");
    common.into_iter().chain([own]).collect()
}

/// Where Claude Code's other sessions have their temporary files.
fn shared_temp_folders(temp_dir: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(temp_dir).into_iter().flatten().flatten();
    let own = |name: &str| name == "claude" || name.starts_with("claude-");
    entries
        .filter(|entry| own(&entry.file_name().to_string_lossy()))
        .map(|entry| entry.path())
        .collect()
}

// Empty sandbox mount points in the user's home, including those made beside an isolated config.
const EMPTY_HOME_FOLDERS: &[&str] = &[
    ".cache",
    ".cache/claude",
    ".cache/claude/staging",
    ".claude",
    ".claude/cache",
    ".claude/cache/model-catalog",
    ".claude/child-logs",
    ".claude/daemon",
    ".claude/debug",
    ".claude/file-history",
    ".claude/remote",
    ".claude/ssh",
    ".claude/telemetry",
    ".ssh",
];

#[derive(Debug)]
pub(super) struct EmptyPaths {
    folders: Vec<PathBuf>,
    gitconfig: Option<PathBuf>,
}

impl EmptyPaths {
    pub(super) fn before(home: Option<&Path>, working_dir: Option<&Path>) -> Self {
        // An unreadable path is not proof of absence. symlink_metadata also keeps dangling links.
        let absent = |path: &Path| {
            fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        };
        let git = working_dir
            .into_iter()
            .flat_map(git_folders)
            .map(|git| git.join("worktrees"));
        let mut folders: Vec<_> = home
            .into_iter()
            .flat_map(|home| EMPTY_HOME_FOLDERS.iter().map(|name| home.join(name)))
            .chain(git)
            .filter(|path| absent(path))
            .collect();
        folders.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
        let gitconfig = home
            .map(|home| home.join(".gitconfig"))
            .filter(|path| absent(path));
        Self { folders, gitconfig }
    }
}

impl Drop for EmptyPaths {
    fn drop(&mut self) {
        for path in &self.folders {
            // Does not follow symlinks and never removes a directory with content.
            if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
                let _ = fs::remove_dir(path);
            }
        }
        if let Some(path) = &self.gitconfig {
            if fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == 0) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

#[cfg(test)]
mod empty_paths_tests {
    use super::*;

    #[test]
    fn only_new_empty_sandbox_paths_are_removed() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        fs::create_dir_all(root.join(".claude/debug")).unwrap();
        let paths = EmptyPaths::before(Some(root), None);
        for name in EMPTY_HOME_FOLDERS {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        fs::write(root.join(".gitconfig"), "").unwrap();
        // These belong to the caller, even when created while the run was underway.
        fs::write(root.join(".claude/cache/model-catalog/own"), "keep").unwrap();
        fs::create_dir(root.join("other")).unwrap();
        drop(paths);
        assert!(
            root.join(".claude/debug").is_dir(),
            "pre-existing directory"
        );
        assert!(root.join(".claude/cache/model-catalog/own").is_file());
        assert!(root.join("other").is_dir());
        for name in [
            ".cache",
            ".claude/child-logs",
            ".claude/daemon",
            ".claude/file-history",
            ".claude/remote",
            ".claude/ssh",
            ".claude/telemetry",
            ".ssh",
            ".gitconfig",
        ] {
            assert!(!root.join(name).exists(), "left {name}");
        }
    }

    #[test]
    fn only_a_new_empty_worktree_mount_point_is_removed() {
        let work = tempfile::tempdir().unwrap();
        let git = work.path().join(".git");
        fs::create_dir(&git).unwrap();
        let mount = git.join("worktrees");
        let paths = EmptyPaths::before(None, Some(work.path()));
        fs::create_dir(&mount).unwrap();
        drop(paths);
        assert!(!mount.exists());
        assert!(git.is_dir());

        // Pre-existing empty metadata belongs to the user, too.
        fs::create_dir(&mount).unwrap();
        drop(EmptyPaths::before(None, Some(work.path())));
        assert!(mount.is_dir());
        fs::remove_dir(&mount).unwrap();

        let paths = EmptyPaths::before(None, Some(work.path()));
        fs::create_dir_all(mount.join("a-worktree")).unwrap();
        fs::write(mount.join("a-worktree/gitdir"), "keep").unwrap();
        drop(paths);
        assert!(mount.join("a-worktree/gitdir").is_file());
    }

    #[test]
    fn existing_or_nonempty_gitconfig_is_kept() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".gitconfig");
        fs::write(&file, "").unwrap();
        drop(EmptyPaths::before(Some(home.path()), None));
        assert!(file.exists());
        fs::remove_file(&file).unwrap();
        let paths = EmptyPaths::before(Some(home.path()), None);
        fs::write(&file, "[user]\nname = caller\n").unwrap();
        drop(paths);
        assert_eq!(fs::read_to_string(file).unwrap(), "[user]\nname = caller\n");
    }

    #[cfg(unix)]
    #[test]
    fn links_and_their_targets_are_kept() {
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("target");
        fs::write(&target, "").unwrap();
        let paths = EmptyPaths::before(Some(home.path()), None);
        for name in [".gitconfig", ".ssh"] {
            std::os::unix::fs::symlink(&target, home.path().join(name)).unwrap();
        }
        drop(paths);
        assert!(target.exists());
        for name in [".gitconfig", ".ssh"] {
            assert!(home.path().join(name).is_symlink());
        }
    }
}
