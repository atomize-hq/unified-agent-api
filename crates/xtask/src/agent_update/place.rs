//! Where a run works, what its branch and logs are called, and that it is the only one.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use super::review::git;

/// Codex builds and runs tests there, which needs room.
pub const COPIES: &str = "/var/tmp";
const BRANCHES: &str = "agent-update/";

/// Two runs would use the same files. The lock is in the `.git` folder, which Codex's sandbox makes
/// read-only, so a Codex that was launched here cannot get past it.
pub fn lock(root: &Path) -> Result<fs::File, String> {
    let folder = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        &[],
    )?;
    let path = Path::new(folder.trim()).join("agent-update.lock");
    let file = fs::OpenOptions::new().create(true).append(true).open(&path);
    let file = file.map_err(|error| format!("{}: {error}", path.display()))?;
    rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| "another `agent update` is running in this repo".to_string())?;
    Ok(file)
}

/// A full disk would look like failed checks, which Codex would then try to repair.
pub fn enough_room(wanted: u64) -> Result<(), String> {
    let disk = rustix::fs::statvfs(COPIES).map_err(|error| format!("{COPIES}: {error}"))?;
    let free = disk.f_bavail * disk.f_frsize / 1_000_000_000;
    if free < wanted {
        return Err(format!(
            "{COPIES} has {free} GB free, and a run wants {wanted} GB (--free-gb)"
        ));
    }
    Ok(())
}

/// The name for this run's branch and logs, and the branch it goes on from. The runs of one version count up, so
/// that none takes the place of an earlier one.
fn names(root: &Path, first: &str, go_on: bool) -> Result<(String, Option<String>), String> {
    // A version cannot have a `_`.
    let name = |run: usize| match run {
        1 => first.to_string(),
        _ => format!("{first}_{run}"),
    };
    let all = git(
        root,
        &[
            "for-each-ref",
            "--format=%(refname:lstrip=3)",
            "refs/heads/agent-update/",
        ],
        &[],
    )?;
    let all: BTreeSet<_> = all.lines().collect();
    let number = |found: &str| match found.strip_prefix(first)? {
        "" => Some(1),
        more => more.strip_prefix('_')?.parse().ok(),
    };
    let last: Option<usize> = all.iter().filter_map(|found| number(found)).max();
    match (last, go_on) {
        (None, false) => Ok((name(1), None)),
        (None, true) => Err(format!(
            "there is no branch {BRANCHES}{first} to continue. Leave out --continue"
        )),
        (Some(last), false) => Err(format!(
            "the branch {BRANCHES}{} of an earlier run is still there. Go on from it with --continue, or merge or \
             delete it first",
            name(last)
        )),
        (Some(last), true) => {
            let from = format!("{BRANCHES}{}", name(last));
            let here = git(root, &["branch", "--show-current"], &[])?;
            if here.trim() == from {
                return Err(format!(
                    "{from} is checked out here. Its changes go on the code of the branch you are on, so switch to \
                     the one that is to have them"
                ));
            }
            Ok((name(last + 1), Some(from)))
        }
    }
}

/// The first line of the commit that a run leaves when the version passes.
pub fn passed_title(agent: &str, version: &semver::Version) -> String {
    format!("feat({agent}): support {version}")
}

pub struct Place {
    pub root: PathBuf,
    pub copy: PathBuf,
    pub logs: PathBuf,
    pub branch: String,
    /// The branch of an earlier run, to go on from.
    pub from: Option<String>,
}

impl Place {
    /// Makes the copy, on a new branch.
    pub fn make(
        root: PathBuf,
        copy: PathBuf,
        agent: &str,
        version: &semver::Version,
        go_on: bool,
    ) -> Result<Self, String> {
        let (name, from) = names(&root, &format!("{agent}-{version}"), go_on)?;
        if let Some(from) = &from {
            let title = git(&root, &["log", "-1", "--format=%s", from], &[])?;
            if title.trim() == passed_title(agent, version) {
                return Err(format!(
                    "{from} has passed already, so there is nothing to continue"
                ));
            }
        }
        let logs = root.join("target/agent-update").join(&name);
        // Of a run that left no branch.
        if logs.exists() {
            fs::remove_dir_all(&logs).map_err(|error| error.to_string())?;
        }
        fs::create_dir_all(&logs).map_err(|error| error.to_string())?;
        let place = Self {
            branch: format!("{BRANCHES}{name}"),
            root,
            copy,
            logs,
            from,
        };
        let copy = place.copy.display().to_string();
        let add = [
            "worktree",
            "add",
            "--quiet",
            "-b",
            &place.branch,
            &copy,
            "HEAD",
        ];
        git(&place.root, &add, &[])?;
        Ok(place)
    }

    pub fn remove(&self, branch_too: bool) -> Result<(), String> {
        let copy = self.copy.display().to_string();
        git(&self.root, &["worktree", "remove", "--force", &copy], &[])?;
        if branch_too {
            git(&self.root, &["branch", "--quiet", "-D", &self.branch], &[])?;
        }
        Ok(())
    }
}
