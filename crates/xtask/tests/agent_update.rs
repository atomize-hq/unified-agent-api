#![cfg(unix)]
//! `agent update` from start to end, in the small repo of `world`.

use std::time::{Duration, Instant};

use serde_json::Value;

#[path = "agent_update/rounds.rs"]
mod rounds;
#[path = "agent_update/world.rs"]
mod world;
use world::{alive, can_record, text, World, LIBRARY, NEW, OLD, TEST};

#[test]
fn a_version_that_passes_starts_no_ai_and_leaves_no_branch() {
    let world = World::new("echo fixed > crates/codex/src/lib.rs\n");
    world.put(&format!("repo/{LIBRARY}"), "fixed\n");
    world.git(&["commit", "--quiet", "--all", "--amend", "--no-edit"]);
    let output = world.update(&[OLD]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    assert!(
        text(&output).contains("No AI was started"),
        "{}",
        text(&output)
    );
    assert_eq!(world.left("codex.log"), "");
    assert_eq!(world.branches(), ["main"]);
    world.assert_tidy();
}

/// Also: the second attempt gets what is still wrong and what the first one said, a changed test is the first
/// thing the summary shows, and what Codex may not change is put back.
#[test]
fn what_codex_repairs_is_on_a_local_branch_and_codex_got_no_credentials() {
    let world = World::new(
        "echo \"said in run $run, [\\$a](/b/SKILL.md)\" > \"$answer\"\n\
         echo 9.9.9 > cli_manifests/codex/latest_validated.txt\n\
         echo 'fn main() {}' > crates/xtask/src/main.rs\n\
         [ \"$run\" = 1 ] && exit 0\n\
         echo fixed > crates/codex/src/lib.rs\n\
         printf '#[test]\\n#[ignore]\\nfn reads() {}\\n' > crates/codex/tests/reads.rs\n\
         printf 'tokens used\\n12,345\\n'; cat \"$answer\"\n",
    );
    let output = world.update(&[OLD]);
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(0), "{shown}");
    assert_eq!(world.left("codex.log").lines().count(), 2);
    assert!(world.left("prompt-1.md").contains("an unknown event"));
    assert!(world
        .left("prompt-1.md")
        .contains("# Repair an agent's wrapper"));
    assert!(world
        .left("prompt-2.md")
        .contains("said in run 1, [ $a](/b/SKILL.md)"));

    let branch = format!("agent-update/codex-{OLD}");
    assert_eq!(world.branches(), [&branch, "main"]);
    let files = world.files(&branch);
    assert_eq!(files[LIBRARY], "fixed\n");
    assert_eq!(
        files["cli_manifests/codex/latest_validated.txt"],
        format!("{OLD}\n")
    );
    assert!(!files.contains_key("crates/xtask/src/main.rs"));

    let message = world.git(&["log", "-1", "--format=%b", &branch]);
    let place = |part: &str| {
        message
            .find(part)
            .unwrap_or_else(|| panic!("no {part} in {message}"))
    };
    assert!(place(&format!("{TEST}: `reads` changed")) < place("said in run 2"));
    let attempt = |number| message.split("Attempt ").nth(number).unwrap();
    assert!(
        attempt(1).contains(" s. Codex gave no number of tokens."),
        "{message}"
    );
    assert!(
        attempt(2).contains(" s and 12345 tokens, not counting cached input."),
        "{message}"
    );
    assert!(place("Look here first") < place("## Where it stands"));
    assert!(place("crates/xtask/src/main.rs") < place("## Where it stands"));

    for env in ["codex.env", "check.env"] {
        assert!(world.left(env).contains("PATH="));
        assert!(
            !world.left(env).contains("a-credential"),
            "{}",
            world.left(env)
        );
    }
    let arguments = world.left("codex.log");
    assert!(
        arguments.contains("exec --ignore-user-config")
            && arguments.contains("default_permissions=\"agent_update\""),
        "{arguments}"
    );
    world.assert_tidy();
}

/// Codex saying so is not enough, and the version it was for is not marked in any file.
#[test]
fn a_new_version_that_codex_cannot_repair_ends_as_failed_and_is_not_marked() {
    if !can_record() {
        return;
    }
    let world = World::new(
        "echo 'All repaired, every check passes.' > \"$answer\"\n\
         echo \"tried $run\" > crates/codex/src/lib.rs\n",
    );
    world.release(None);
    let before = world.files("main");
    let output = world.update(&[NEW]);
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert_eq!(world.left("codex.log").lines().count(), 3, "{shown}");
    assert!(
        shown.contains("FAILED and is not marked as supported"),
        "{shown}"
    );
    assert!(
        shown.contains("New commands and flags (2): exec, exec --new"),
        "{shown}"
    );
    assert!(shown.contains("New settings (1): cloud"), "{shown}");
    // Also in later rounds, when its files are there already and are made again.
    assert!(
        shown.contains("- Checks that passed: recording the version"),
        "{shown}"
    );
    let mut after = world.files(&format!("agent-update/codex-{NEW}"));
    assert_eq!(
        after
            .insert(LIBRARY.into(), before[LIBRARY].clone())
            .unwrap(),
        "tried 3\n"
    );
    assert_eq!(after, before);
    let title = world.git(&[
        "log",
        "-1",
        "--format=%s",
        &format!("agent-update/codex-{NEW}"),
    ]);
    assert!(title.contains("failed"), "{title}");
    world.assert_tidy();
}

#[test]
fn a_new_version_that_passes_is_marked_on_the_branch_only() {
    if !can_record() {
        return;
    }
    let world = World::new("echo fixed > crates/codex/src/lib.rs\n");
    world.release(None);
    let output = world.update(&[NEW]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    let files = world.files(&format!("agent-update/codex-{NEW}"));
    assert_eq!(
        files["cli_manifests/codex/latest_validated.txt"],
        format!("{NEW}\n")
    );
    let lock: Value =
        serde_json::from_str(&files["cli_manifests/codex/artifacts.lock.json"]).unwrap();
    assert_eq!(lock["artifacts"].as_array().unwrap().len(), 5);
    assert!(files.contains_key("crates/xtask/tests/recordings/codex/run.jsonl"));
    world.assert_tidy();
}

#[test]
fn a_download_that_is_not_what_the_release_names_is_not_used() {
    if !can_record() {
        return;
    }
    let world = World::new("");
    world.release(Some(b"something else"));
    let output = world.update(&[NEW]);
    assert_eq!(output.status.code(), Some(2), "{}", text(&output));
    assert!(
        text(&output).contains("is not the pinned release"),
        "{}",
        text(&output)
    );
    assert_eq!(world.left("codex.log"), "");
    assert_eq!(world.branches(), ["main"]);
    world.assert_tidy();
}

#[test]
fn a_run_without_enough_room_does_not_start() {
    let world = World::new("exit 1\n");
    let output = world.update(&[OLD, "--free-gb", "999999999"]);
    assert_eq!(output.status.code(), Some(2), "{}", text(&output));
    assert!(text(&output).contains("GB free"), "{}", text(&output));
    world.assert_tidy();
}

#[test]
fn codex_cannot_start_the_command_that_started_it() {
    // Once as it is, and once without the mark that names it.
    let again = format!(
        "\"{}\" agent update codex --version {OLD}",
        env!("CARGO_BIN_EXE_xtask")
    );
    let world = World::new(&format!(
        "{again} > \"$here/with.txt\" 2>&1; echo $? >> \"$here/with.txt\"\n\
         env -u UAA_WORKER_RUN {again} > \"$here/without.txt\" 2>&1; echo $? >> \"$here/without.txt\"\n\
         echo fixed > crates/codex/src/lib.rs\n"
    ));
    let output = world.update(&[OLD]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    assert_eq!(world.left("codex.log").lines().count(), 1);
    let (with, without) = (world.left("with.txt"), world.left("without.txt"));
    assert!(
        with.contains("must not launch another") && with.ends_with("\n2\n"),
        "{with}"
    );
    assert!(
        without.contains("another `agent update` is running") && without.ends_with("\n2\n"),
        "{without}"
    );
}

#[test]
fn the_time_limit_ends_codex_and_all_it_started() {
    let world = World::new(
        "python=$(PATH=${PATH#*:} command -v python3)\n\
         \"$python\" -c 'import subprocess, sys\n\
         child = subprocess.Popen([\"sleep\", \"300\"], start_new_session=True)\n\
         open(sys.argv[1], \"w\").write(str(child.pid))' \"$here/child\"\necho 'tokens used'; echo 5\nsleep 300\n",
    );
    let started = Instant::now();
    let output = world.update(&[OLD, "--minutes", "0.05"]);
    assert!(started.elapsed() < Duration::from_secs(60));
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(
        text(&output).contains("stopped at its time limit"),
        "{}",
        text(&output)
    );
    // Each time, and it still gets another go.
    assert_eq!(world.count("codex.log", "exec"), 3, "{}", text(&output));
    // What a command printed last is no count.
    assert!(text(&output).contains("Codex gave no number of tokens."));
    let child = world.left("child");
    assert!(!child.is_empty());
    // It has its own session and lost its parent. Only Linux lets the command find such a program, so
    // elsewhere it may go on, here until its 300 seconds are over.
    if cfg!(target_os = "linux") {
        assert!(!alive(&child), "{child} is still there");
    }
    assert_eq!(world.branches(), ["main"]);
    world.assert_tidy();
}
