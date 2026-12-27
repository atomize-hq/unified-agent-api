//! Empty folders and files that Claude Code's sandbox makes where something is missing, to hide or close it, and
//! that nobody takes away again.
//!
//! Runs at the same time use the same ones: when one is removed, it is gone from every sandbox. So the last run
//! that ends removes what was missing before the first one began. A lock tells each run whether there are others,
//! and the system takes it back when a program dies. What was missing stands in a file beside the other temporary
//! ones, as nothing may be added to the user's home. A run that does not see that file removes nothing.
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
        fs::{self, File, OpenOptions},
        io::{Read, Write},
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        path::{Path, PathBuf},
        time::Duration,
    };

    use rustix::fs::{flock, FlockOperation, OFlags};

    /// Another run needs the lock for itself only while it reads or writes a few names. After this time something
    /// else is going on, and the caller must not wait for it.
    const TRIES: usize = 40;
    const PAUSE: Duration = Duration::from_millis(5);

    #[derive(Debug)]
    pub(super) struct Leftovers {
        place: PathBuf,
        /// What was missing before the first of the runs that go on now, if this one can know it.
        missing: Option<Vec<&'static str>>,
        /// Every run shares it until it ends.
        pub(super) lock: File,
        lock_path: PathBuf,
        list_path: PathBuf,
    }

    impl Leftovers {
        /// Before the run starts any program. Without a lock the run removes nothing.
        pub(super) fn before(
            place: &Path,
            kind: &str,
            names: &'static [&'static str],
        ) -> Option<Self> {
            let shared = fs::canonicalize("/tmp").unwrap_or_else(|_| std::env::temp_dir());
            Self::before_with(&shared, place, kind, names)
        }

        pub(super) fn before_with(
            shared: &Path,
            place: &Path,
            kind: &str,
            names: &'static [&'static str],
        ) -> Option<Self> {
            let about = fs::metadata(place).ok()?;
            // The same for every program and by every path to the place.
            let list_path = shared.join(format!(
                "unified-agent-api-{}-{kind}-{:x}-{:x}",
                rustix::process::geteuid().as_raw(),
                about.dev(),
                about.ino()
            ));
            // On the home itself, as every run sees that one, also with a `/tmp` of its own. Only a command may
            // lock the folder of a project or its git folder for its own purposes, and would wait for the run.
            let lock_path = match kind {
                "home" => place.to_path_buf(),
                _ => list_path.with_extension("lock"),
            };
            (1..=TRIES).find_map(|at| {
                let joined = Self::join(place, names, &lock_path, &list_path, at == TRIES);
                if joined.is_none() {
                    std::thread::sleep(PAUSE);
                }
                joined
            })
        }

        fn join(
            place: &Path,
            names: &'static [&'static str],
            lock_path: &Path,
            list_path: &Path,
            is_last_try: bool,
        ) -> Option<Self> {
            let lock = match lock_path == place {
                true => File::open(place).ok()?,
                false => own_file(
                    File::options().read(true).write(true).create(true),
                    lock_path,
                )?,
            };
            // Only the first run can have it alone, or one after a run that died.
            let first = flock(&lock, FlockOperation::NonBlockingLockExclusive).is_ok();
            if first && is_at(&lock, lock_path) {
                let mut missing = listed(list_path, names).unwrap_or_default();
                let now = names.iter().filter(|name| is_missing(&place.join(name)));
                missing.extend(now);
                // Without it the others know nothing of these, and remove nothing.
                let _ = write_list(list_path, &missing);
            }
            flock(&lock, FlockOperation::NonBlockingLockShared).ok()?;
            // The last run took the file away in between.
            if !is_at(&lock, lock_path) {
                return None;
            }
            let missing = listed(list_path, names);
            // The last run may have ended just now. Then this one is the first at the next try.
            if missing.is_none() && !is_last_try {
                return None;
            }
            Some(Self {
                place: place.into(),
                missing,
                lock,
                lock_path: lock_path.into(),
                list_path: list_path.into(),
            })
        }
    }

    /// `/tmp` belongs to everybody: a link, or something of another user, does not count.
    fn own_file(options: &mut OpenOptions, path: &Path) -> Option<File> {
        let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let options = options.mode(0o600).custom_flags(flags.bits() as i32);
        let file = options.open(path).ok()?;
        let about = file.metadata().ok()?;
        let is_own = about.is_file() && about.uid() == rustix::process::geteuid().as_raw();
        is_own.then_some(file)
    }

    fn listed(path: &Path, names: &'static [&'static str]) -> Option<Vec<&'static str>> {
        let mut text = String::new();
        own_file(File::options().read(true), path)?
            .read_to_string(&mut text)
            .ok()?;
        let known = |name: &&&str| text.lines().any(|line| line == **name);
        Some(names.iter().filter(known).copied().collect())
    }

    /// Always a new file: what is at this path could be the other name of a file of the user.
    fn write_list(path: &Path, names: &[&str]) -> Option<()> {
        let _ = fs::remove_file(path);
        let mut list = own_file(File::options().write(true).create_new(true), path)?;
        list.write_all(names.join("\n").as_bytes()).ok()
    }

    fn is_at(file: &File, path: &Path) -> bool {
        let place = |about: fs::Metadata| (about.dev(), about.ino());
        let there = fs::metadata(path).map(place);
        there.is_ok_and(|there| file.metadata().map(place).is_ok_and(|own| own == there))
    }

    /// One that cannot be looked at may be there, and a link is there even when it leads nowhere.
    fn is_missing(path: &Path) -> bool {
        fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }

    impl Drop for Leftovers {
        fn drop(&mut self) {
            // Fails while another run goes on, which does it then.
            let alone = flock(&self.lock, FlockOperation::NonBlockingLockExclusive).is_ok();
            // Another run that ended at the same moment may have done all this already.
            if alone && is_at(&self.lock, &self.lock_path) {
                if let Some(missing) = self.missing.take() {
                    self.remove(missing);
                    let _ = fs::remove_file(&self.list_path);
                }
                if self.lock_path != self.place {
                    let _ = fs::remove_file(&self.lock_path);
                }
            }
            // A child that is just being started can hold on to the file a moment longer.
            let _ = flock(&self.lock, FlockOperation::Unlock);
        }
    }

    impl Leftovers {
        fn remove(&self, mut missing: Vec<&str>) {
            // What is inside a folder comes after it.
            missing.sort();
            for name in missing.iter().rev() {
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
        }
    }
}

#[cfg(test)]
mod tests;
