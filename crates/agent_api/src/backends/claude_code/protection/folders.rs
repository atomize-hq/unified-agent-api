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
pub(super) fn git_folders(dir: &Path) -> Vec<PathBuf> {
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
