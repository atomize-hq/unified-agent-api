//! Empty folders and files that Claude Code's sandbox makes where something is missing, to hide or close it, and
//! that nobody takes away again.
//!
//! Runs at the same time use the same ones: when one is removed, it is gone from every sandbox. So the last run
//! that ends removes what was missing before the first one began. The runs hold a lock for that, which the system
//! takes back when a program dies. It is on a file beside the other temporary ones, as nothing may be added to
//! the user's home.
use std::path::{Path, PathBuf};

/// In the user's home, also when Claude Code has a settings folder of its own.
const IN_HOME: &[&str] = &[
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
    ".gitconfig",
    ".ssh",
];
const IN_WORKING_DIR: &[&str] = &[".claude", ".claude/.cc-writes"];
const IN_GIT_FOLDER: &[&str] = &["worktrees"];

/// Takes away the empty mount points of a run when it is dropped, unless another run needs them.
///
/// Make it before the run starts any program, and drop it when the last one is gone. What was there before, and
/// what is not empty, stays. A place that is not there, or where no lock can be had, is left alone.
///
/// ```
/// # let home = tempfile::tempdir().unwrap();
/// let mount_points = claude_code::ClaudeMountPoints::before_run(Some(home.path()), None, &[]);
/// // Claude Code runs and ends.
/// drop(mount_points);
/// ```
#[derive(Debug)]
pub struct ClaudeMountPoints {
    _places: Vec<Leftovers>,
}

impl ClaudeMountPoints {
    /// `git_folders` are the one of the working folder, and in a linked worktree that of the main repository too.
    /// Each place counts for itself, as runs can share only some of them.
    pub fn before_run(
        home: Option<&Path>,
        working_dir: Option<&Path>,
        git_folders: &[PathBuf],
    ) -> Self {
        let home = home.map(|home| (home, "home", IN_HOME));
        let work = working_dir.map(|dir| (dir, "work", IN_WORKING_DIR));
        let git = git_folders
            .iter()
            .map(|folder| (folder.as_path(), "git", IN_GIT_FOLDER));
        let places = home.into_iter().chain(work).chain(git);
        Self {
            _places: places
                .filter_map(|(place, kind, names)| Leftovers::before(place, kind, names))
                .collect(),
        }
    }
}

#[cfg(not(unix))]
#[derive(Debug)]
struct Leftovers;

#[cfg(not(unix))]
impl Leftovers {
    /// Claude Code has no sandbox here.
    fn before(_place: &Path, _kind: &str, _names: &'static [&'static str]) -> Option<Self> {
        None
    }
}

#[cfg(unix)]
use unix::Leftovers;

#[cfg(unix)]
mod unix {
    use std::{
        fs::{self, File},
        io::{self, Read, Seek, Write},
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        path::{Path, PathBuf},
    };

    use rustix::fs::{flock, FlockOperation, OFlags};

    /// Another run can only take the file away between two steps here.
    const TRIES: usize = 100;

    #[derive(Debug)]
    pub(super) struct Leftovers {
        place: PathBuf,
        /// What was missing before the first of the runs that go on now.
        missing: Vec<&'static str>,
        /// Every run has a shared lock on it, and it holds the names in `missing`.
        list: File,
        list_path: PathBuf,
    }

    impl Leftovers {
        /// Before the run starts any program. Without a list, for whatever reason, the run removes nothing.
        pub(super) fn before(
            place: &Path,
            kind: &str,
            names: &'static [&'static str],
        ) -> Option<Self> {
            let about = fs::metadata(place).ok()?;
            let user = rustix::process::geteuid().as_raw();
            // The same for every program and by every path to the place.
            let name = format!(
                "unified-agent-api-{user}-{kind}-{:x}-{:x}",
                about.dev(),
                about.ino()
            );
            let shared = fs::canonicalize("/tmp").unwrap_or_else(|_| std::env::temp_dir());
            let list_path = shared.join(name);
            (0..TRIES).find_map(|_| Self::join(place, names, &list_path, user).ok())
        }

        fn join(
            place: &Path,
            names: &'static [&'static str],
            list_path: &Path,
            user: u32,
        ) -> io::Result<Self> {
            let mut list = File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .custom_flags(OFlags::NOFOLLOW.bits() as i32)
                .open(list_path)?;
            let about = list.metadata()?;
            if !about.is_file() || about.uid() != user {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            // Only the first run can have it alone, or one after a run that died.
            let first = flock(&list, FlockOperation::NonBlockingLockExclusive).is_ok();
            if first {
                let mut missing = listed(&mut list, names)?;
                missing.extend(names.iter().filter(|name| is_missing(&place.join(name))));
                list.set_len(0)?;
                list.rewind()?;
                list.write_all(missing.join("\n").as_bytes())?;
            }
            flock(&list, FlockOperation::LockShared)?;
            let missing = listed(&mut list, names)?;
            // The last run took the file away while this one waited.
            if !is_at(&list, list_path) {
                return Err(io::ErrorKind::NotFound.into());
            }
            Ok(Self {
                place: place.into(),
                missing,
                list,
                list_path: list_path.into(),
            })
        }
    }

    #[cfg(test)]
    impl Leftovers {
        pub(super) fn list_for_test(&mut self) -> File {
            self.list.try_clone().unwrap()
        }
    }

    fn listed(list: &mut File, names: &'static [&'static str]) -> io::Result<Vec<&'static str>> {
        let mut text = String::new();
        list.rewind()?;
        list.read_to_string(&mut text)?;
        let known = |name: &&&str| text.lines().any(|line| line == **name);
        Ok(names.iter().filter(known).copied().collect())
    }

    fn is_at(list: &File, path: &Path) -> bool {
        let place = |about: fs::Metadata| (about.dev(), about.ino());
        let there = fs::metadata(path).map(place);
        there.is_ok_and(|there| list.metadata().map(place).is_ok_and(|own| own == there))
    }

    /// One that cannot be looked at may be there, and a link is there even when it leads nowhere.
    fn is_missing(path: &Path) -> bool {
        fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    }

    impl Drop for Leftovers {
        fn drop(&mut self) {
            // Fails while another run goes on. That one has the same list.
            let alone = flock(&self.list, FlockOperation::NonBlockingLockExclusive).is_ok();
            // Another run that ended at the same moment may have done all this already.
            if !alone || !is_at(&self.list, &self.list_path) {
                return;
            }
            // What is inside a folder comes after it.
            self.missing.sort();
            for name in self.missing.iter().rev() {
                let path = self.place.join(name);
                let Ok(about) = fs::symlink_metadata(&path) else {
                    continue;
                };
                // Only what is empty, and no link.
                let _ = match about.is_file() && about.len() == 0 {
                    true => fs::remove_file(&path),
                    false if about.is_dir() => fs::remove_dir(&path),
                    false => Ok(()),
                };
            }
            let _ = fs::remove_file(&self.list_path);
        }
    }
}

#[cfg(test)]
mod tests;
