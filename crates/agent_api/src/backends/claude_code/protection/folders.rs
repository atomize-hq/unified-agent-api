//! The folders that a `read_only` run has to close. Claude Code has no way to close them all at once.
use std::{
    fs,
    path::{Path, PathBuf},
};

use claude_code::ClaudeClient;
use serde_json::Value;

use super::{from_anywhere, saved, texts, Run};

/// Claude Code's sandbox always opens these, beside the working folder and its own temporary one.
const OPEN_IN_HOME: &[&str] = &[".npm/_logs", ".claude/debug"];
const ALWAYS_OPEN: &[&str] = &["/tmp/claude", "/private/tmp/claude"];

/// Every folder that commands could write in.
pub(super) fn open_folders(run: &Run<'_>, answer: &Value, client: &ClaudeClient) -> Vec<String> {
    let mut folders: Vec<PathBuf> = run.add_dirs.to_vec();
    folders.extend(run.working_dir.map(Path::to_path_buf));
    let repositories: Vec<_> = folders.iter().flat_map(|dir| git_folders(dir)).collect();
    folders.extend(repositories);
    folders.extend(ALWAYS_OPEN.iter().map(PathBuf::from));
    folders.extend(shared_temp_folders(&client.temp_dir()));
    let home = client.home_dir();
    let home = home.as_deref();
    folders.extend(
        home.iter()
            .flat_map(|home| OPEN_IN_HOME.iter().map(|name| home.join(name))),
    );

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
    let mut names: Vec<String> = folders
        .iter()
        // The sandbox would create one that is not there. Commands can't, with the folder around it closed.
        .filter_map(|folder| {
            fs::canonicalize(folder)
                .ok()
                .map(|real| [folder.clone(), real])
        })
        .flatten()
        .map(|folder| folder.to_string_lossy().into_owned())
        .collect();
    names.sort();
    names.dedup();
    names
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
