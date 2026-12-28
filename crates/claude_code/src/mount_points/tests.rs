#![cfg(unix)]
use std::{fs, os::unix::fs::symlink, path::Path};

use rustix::fs::{flock, FlockOperation};

use super::*;

fn begin(home: &Path) -> Leftovers {
    Leftovers::before(home, "home", IN_HOME).unwrap()
}

/// What the sandbox does.
fn make_all(home: &Path) {
    for name in IN_HOME.iter().filter(|name| **name != ".gitconfig") {
        fs::create_dir_all(home.join(name)).unwrap();
    }
    let gitconfig = home.join(".gitconfig");
    if fs::symlink_metadata(&gitconfig).is_err() {
        fs::write(gitconfig, "").unwrap();
    }
}

fn there(home: &Path) -> Vec<&'static str> {
    let there = |name: &&&str| fs::symlink_metadata(home.join(name)).is_ok();
    IN_HOME.iter().filter(there).copied().collect()
}

#[test]
fn only_what_was_missing_and_is_still_empty_goes() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    fs::create_dir_all(home.join(".claude/debug")).unwrap();
    let run = begin(home);
    make_all(home);
    fs::write(home.join(".claude/cache/model-catalog/own"), "keep").unwrap();
    fs::create_dir(home.join("other")).unwrap();
    drop(run);
    let kept = [
        ".claude",
        ".claude/cache",
        ".claude/cache/model-catalog",
        ".claude/debug",
    ];
    assert_eq!(there(home), kept);
    assert!(home.join("other").is_dir());
}

#[test]
fn a_file_with_content_one_from_before_and_links_stay() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let gitconfig = home.join(".gitconfig");
    fs::write(&gitconfig, "").unwrap();
    drop(begin(home));
    assert!(gitconfig.exists());

    fs::remove_file(&gitconfig).unwrap();
    let run = begin(home);
    fs::write(&gitconfig, "[user]\n").unwrap();
    symlink(home, home.join(".ssh")).unwrap();
    drop(run);
    assert_eq!(there(home), [".gitconfig", ".ssh"]);
}

#[test]
fn the_last_of_several_runs_cleans_up_in_whatever_order_they_end() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let first = begin(home);
    make_all(home);
    let all = there(home);
    // It finds the folders there, and still knows that they are not the user's.
    let second = begin(home);
    drop(first);
    assert_eq!(there(home), all);
    let third = begin(home);
    drop(second);
    assert_eq!(there(home), all);
    drop(third);
    assert!(there(home).is_empty());

    // Then all begins again: now they are the user's.
    make_all(home);
    drop(begin(home));
    assert_eq!(there(home), all);
}

#[test]
fn many_at_once_leave_nothing_and_take_nothing_from_each_other() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..40 {
                    let run = begin(home);
                    make_all(home);
                    std::thread::yield_now();
                    assert_eq!(there(home).len(), IN_HOME.len());
                    drop(run);
                }
            });
        }
    });
    assert!(there(home).is_empty());
}

#[test]
fn the_home_can_be_the_working_folder() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let run = ClaudeMountPoints::before_run(Some(home), Some(home), &[]);
    make_all(home);
    fs::create_dir(home.join(".claude/.cc-writes")).unwrap();
    drop(run);
    assert!(there(home).is_empty());
}

/// Its lock is gone with it, and its list is still there.
#[test]
fn the_next_run_cleans_up_after_one_that_died() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let died = begin(home);
    make_all(home);
    // Stands for the end of the whole program: the lock goes, and nobody cleans up.
    flock(&died.lock, FlockOperation::Unlock).unwrap();
    std::mem::forget(died);
    drop(begin(home));
    assert!(there(home).is_empty());
}

#[test]
fn the_folder_for_copies_goes_only_when_it_is_new_and_empty() {
    let work = tempfile::tempdir().unwrap();
    let copies = work.path().join(".git/worktrees");
    let git = [work.path().join(".git")];
    fs::create_dir(&git[0]).unwrap();
    let run = ClaudeMountPoints::before_run(None, Some(work.path()), &git);
    fs::create_dir(&copies).unwrap();
    fs::create_dir_all(work.path().join(".claude/.cc-writes")).unwrap();
    drop(run);
    assert!(!copies.exists() && !work.path().join(".claude").exists());

    let run = ClaudeMountPoints::before_run(None, Some(work.path()), &git);
    fs::create_dir_all(copies.join("one")).unwrap();
    drop(run);
    assert!(copies.join("one").is_dir());
}

/// As a service with a private `/tmp`, or one in a container.
#[test]
fn a_run_with_another_folder_for_temporary_files_takes_nothing_from_one_that_goes_on() {
    let (home, own, other) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let home = home.path();
    let begin_in = |shared: &Path| Leftovers::before_with(shared, home, "home", IN_HOME).unwrap();
    let first = begin_in(own.path());
    // It begins before anything was made, so for itself all of it would be new.
    let second = begin_in(other.path());
    make_all(home);
    let all = there(home);
    drop(second);
    assert_eq!(there(home), all);
    drop(first);
    assert!(there(home).is_empty());

    // The one that ends last knows nothing. The next one that does cleans up.
    let first = begin_in(own.path());
    let second = begin_in(other.path());
    make_all(home);
    drop(first);
    drop(second);
    assert_eq!(there(home), all);
    drop(begin_in(own.path()));
    assert!(there(home).is_empty());
    for shared in [own, other] {
        assert_eq!(fs::read_dir(shared.path()).unwrap().count(), 0);
    }
}

#[test]
fn a_file_of_the_user_with_a_second_name_in_the_shared_folder_stays_as_it_is() {
    let (home, shared) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let begin = || Leftovers::before_with(shared.path(), home.path(), "home", IN_HOME).unwrap();
    let run = begin();
    let list = fs::read_dir(shared.path()).unwrap().next().unwrap();
    let list = list.unwrap().path();
    drop(run);
    let own = shared.path().join("own");
    fs::write(&own, "a key").unwrap();
    fs::hard_link(&own, &list).unwrap();
    drop(begin());
    assert_eq!(fs::read_to_string(&own).unwrap(), "a key");
}

#[test]
fn a_run_does_not_wait_for_whoever_keeps_the_lock_to_itself() {
    let home = tempfile::tempdir().unwrap();
    let held = fs::File::open(home.path()).unwrap();
    flock(&held, FlockOperation::NonBlockingLockExclusive).unwrap();
    let started = std::time::Instant::now();
    assert!(Leftovers::before(home.path(), "home", IN_HOME).is_none());
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
}

/// A command of the run may do it, and would wait for ever.
#[test]
fn a_command_can_lock_the_working_folder_and_the_git_folder() {
    let work = tempfile::tempdir().unwrap();
    let git = [work.path().join(".git")];
    fs::create_dir(&git[0]).unwrap();
    let run = ClaudeMountPoints::before_run(None, Some(work.path()), &git);
    for folder in [work.path(), &git[0]] {
        let folder = fs::File::open(folder).unwrap();
        flock(&folder, FlockOperation::NonBlockingLockExclusive).unwrap();
    }
    drop(run);
}

/// As in two linked worktrees of one project.
#[test]
fn runs_in_different_folders_can_share_a_git_folder() {
    let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let git = [first.path().join(".git")];
    fs::create_dir(&git[0]).unwrap();
    let begin = |work: &Path| ClaudeMountPoints::before_run(None, Some(work), &git);
    let (one, other) = (begin(first.path()), begin(second.path()));
    let copies = git[0].join("worktrees");
    fs::create_dir(&copies).unwrap();
    drop(one);
    assert!(copies.exists());
    drop(other);
    assert!(!copies.exists());
}
