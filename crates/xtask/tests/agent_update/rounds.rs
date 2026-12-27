//! What happens from one round to the next, and from one run to the next.

use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use super::world::{alive, text, World, LIBRARY, OLD};

const TESTS: &str = "test --workspace";

fn branch(run: &str) -> String {
    format!("agent-update/codex-{OLD}{run}")
}

#[test]
fn the_slow_tests_run_only_when_the_quick_checks_pass_and_what_fails_there_goes_back_too() {
    let world = World::new(
        "echo \"said in run $run\" > \"$answer\"\n\
         case $run in\n\
         1) printf 'bad row\\n' ;;\n\
         2) printf 'fixed\\nslow a::new\\n' ;;\n\
         3) printf 'fixed\\n' ;;\n\
         esac > crates/codex/src/lib.rs\n",
    );
    let output = world.update(&[OLD]);
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(0), "{shown}");
    assert_eq!(world.count("codex.log", "exec"), 3, "{shown}");
    assert_eq!(world.count("cargo.log", " agent check "), 4);
    assert_eq!(world.count("cargo.log", TESTS), 2);

    // What failed comes before what was tried, and what passed is in none of them.
    let prompt = world.left("prompt-3.md");
    let place = |part: &str| {
        prompt
            .find(part)
            .unwrap_or_else(|| panic!("no {part} in {prompt}"))
    };
    assert!(!prompt.contains("a good row"), "{prompt}");
    let order = [
        "## What failed, to be repaired now",
        "1 tests failed:\na::new",
        "## What was tried in this run",
        "said in run 1",
        "- Fixed:\n  - real CLI: 2 [run] an unknown event",
        "- In order before it, and failing after it:\n  - real CLI: 2 [run] row",
        "said in run 2",
        "- Fixed:\n  - real CLI: 2 [run] row",
        "- Failing after it, and never looked at before:\n  - tests: a::new",
    ];
    let order = order.map(place);
    assert!(order.windows(2).all(|two| two[0] < two[1]), "{prompt}");
    // The alert was tried once, and that it failed changes nothing.
    assert_eq!(world.count("alert.log", "It passes."), 1);
    world.assert_tidy();
}

#[test]
fn a_test_that_fails_now_and_then_needs_no_change_to_pass() {
    let world =
        World::new("[ $run = 1 ] && printf 'fixed\\nonce\\n' > crates/codex/src/lib.rs; exit 0\n");
    let output = world.update(&[OLD]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    assert_eq!(world.count("codex.log", "exec"), 2);
    assert_eq!(world.count("cargo.log", TESTS), 2);
    world.assert_tidy();
}

#[test]
fn rounds_that_bring_nothing_new_end_the_run_and_the_summary_says_how_to_go_on() {
    let world = World::new(
        "echo \"said in run $run\" > \"$answer\"\n\
         case $run in\n\
         1) printf 'bad b\\n' ;;\n\
         2) printf 'bad b\\nbad c\\n' ;;\n\
         *) printf 'bad b\\n# %s\\n' $run ;;\n\
         esac > crates/codex/src/lib.rs\n",
    );
    world.put(&format!("repo/{LIBRARY}"), "bad a\nbad b\n");
    world.git(&["commit", "--quiet", "--all", "--amend", "--no-edit"]);
    let output = world.update(&[OLD, "--model", "a-model", "--effort", "high"]);
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    // The first one repaired `a`. The third repaired only what the second had broken.
    assert_eq!(world.count("codex.log", "exec"), 4, "{shown}");
    assert_eq!(world.count("cargo.log", TESTS), 0);
    let logs = world.path(&format!("repo/target/agent-update/codex-{OLD}"));
    let summary = fs::read_to_string(logs.join("summary.md")).unwrap();
    assert!(shown.contains(&summary), "{shown}");
    let run = format!("    cargo run -p xtask -- agent update codex --version {OLD} --continue");
    for part in [
        "3 rounds in a row brought nothing new",
        "- Fixed:\n  - real CLI: 2 [run] a\n  - real CLI: 2 [run] c\n",
        "- Still fails:\n  - real CLI: 2 [run] b\n",
        "- Not run on this code: tests\n",
        &format!("    git worktree add wt/codex-{OLD} {}\n", branch("")),
        &format!("{run} --no-ai\n"),
        &format!("{run} --model a-model --effort high\n"),
    ] {
        assert!(summary.contains(part), "no {part} in {summary}");
    }
    let failures = fs::read_to_string(logs.join("failures.md")).unwrap();
    assert!(failures.contains("2 [run] b"), "{failures}");
    assert_eq!(world.count("alert.log", "It gave up."), 1);
    assert_eq!(world.files(&branch(""))[LIBRARY], "bad b\n# 4\n");
    world.assert_tidy();
}

#[test]
fn at_the_limit_of_the_run_a_check_is_stopped_and_the_work_is_kept() {
    let world = World::new("printf 'fixed\\nhang\\n' > crates/codex/src/lib.rs\n");
    let started = Instant::now();
    let output = world.update(&[OLD, "--hours", "0.006"]);
    let shown = text(&output);
    assert!(started.elapsed() < Duration::from_secs(60));
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(
        shown.contains("the time limit of the whole run is over"),
        "{shown}"
    );
    assert!(shown.contains("- Not run on this code: tests\n"), "{shown}");
    assert!(shown.contains("FAILED and is not marked"), "{shown}");
    assert!(!alive(&world.left("child")));
    assert_eq!(world.files(&branch(""))[LIBRARY], "fixed\nhang\n");
    assert_eq!(world.count("alert.log", "It gave up."), 1);
    world.assert_tidy();
}

/// Codex gets no more time than leaves enough for the checks after it.
#[test]
fn codex_is_stopped_early_enough_for_its_work_to_be_checked() {
    let world = World::new("echo 'bad other' > crates/codex/src/lib.rs\nsleep 300\n");
    let output = world.update(&[OLD, "--hours", "0.01"]);
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("stopped at its time limit"), "{shown}");
    assert!(
        shown.contains("- In order before it, and failing after it:\n  - real CLI: 2 [run] other"),
        "{shown}"
    );
    world.assert_tidy();
}

#[test]
fn a_run_that_is_stopped_keeps_the_work_and_leaves_no_program_behind() {
    let world = World::new(
        "echo half > crates/codex/src/lib.rs\necho 9 > Makefile\nsleep 300 &\necho $! > \"$here/child\"\nwait\n",
    );
    let started = Instant::now();
    let mut command = world.command(&[OLD]);
    command.stdout(std::process::Stdio::piped());
    let run = command.spawn().unwrap();
    while !world.left("child").ends_with('\n') {
        assert!(started.elapsed() < Duration::from_secs(60));
        thread::sleep(Duration::from_millis(20));
    }
    let stop = std::process::Command::new("kill")
        .args(["-TERM", &run.id().to_string()])
        .status();
    assert!(stop.unwrap().success());
    let output = run.wait_with_output().unwrap();
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("stopped by the user"), "{shown}");
    assert!(
        shown.contains("did not run on Codex's last changes"),
        "{shown}"
    );
    assert!(!alive(&world.left("child")));
    let files = world.files(&branch(""));
    assert_eq!(files[LIBRARY], "half\n");
    // Also then, Codex may not change what decides.
    assert!(!files.contains_key("Makefile"));
    // Whoever stopped it knows.
    assert_eq!(world.left("alert.log"), "");
    world.assert_tidy();
}

/// What Codex may not change must never get on a branch, and what it did must not get lost.
#[test]
fn work_that_cannot_be_cleaned_up_is_kept_and_not_committed() {
    let world = World::new(
        "echo fixed > crates/codex/src/lib.rs\nmkdir -p .github/x\necho x > .github/x/y\nchmod 555 .github/x\n",
    );
    let output = world.update(&[OLD]);
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(2), "{shown}");
    let copy = shown.trim_end().rsplit("The copy is still at ").next();
    let copy = Path::new(copy.unwrap());
    assert!(copy.ends_with("repo"), "{shown}");
    assert_eq!(
        fs::read_to_string(copy.join(LIBRARY)).unwrap(),
        "fixed\n",
        "{shown}"
    );
    assert_eq!(head(&world, &branch("")), head(&world, "main"));
    let open = std::process::Command::new("chmod")
        .arg("755")
        .arg(copy.join(".github/x"))
        .status();
    assert!(open.unwrap().success());
    fs::remove_dir_all(copy.parent().unwrap()).unwrap();
}

/// A world whose first run failed, with `bad b` on its branch, and with a newer commit on `main` since.
fn failed_once(codex: &str) -> World {
    let world = World::new(&format!(
        "echo \"said in run $run\" > \"$answer\"\n\
         [ $run -le 4 ] && {{ echo 'bad b' > crates/codex/src/lib.rs; exit 0; }}\n{codex}"
    ));
    assert_eq!(world.update(&[OLD]).status.code(), Some(1));
    assert_eq!(world.count("codex.log", "exec"), 4);
    world.put("repo/docs/newer.md", "newer\n");
    world.commit("newer");
    world
}

fn head(world: &World, branch: &str) -> String {
    world.git(&["rev-parse", branch])
}

#[test]
fn a_run_goes_on_from_the_failed_one_on_the_code_of_now() {
    let world = failed_once("echo fixed >> crates/codex/src/lib.rs\nsed -i.old /bad/d crates/codex/src/lib.rs; rm crates/codex/src/lib.rs.old\n");
    let failed = head(&world, &branch(""));

    // Not by accident.
    let output = world.update(&[OLD]);
    assert_eq!(output.status.code(), Some(2), "{}", text(&output));
    assert!(text(&output).contains("--continue"), "{}", text(&output));

    let output = world.update(&[OLD, "--continue", "--model", "another"]);
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(0), "{shown}");
    assert_eq!(world.count("codex.log", "--model another"), 1);
    let prompt = world.left("prompt-5.md");
    for part in [
        "2 [run] b",
        "## What was tried before this run",
        "said in run 2",
    ] {
        assert!(prompt.contains(part), "no {part} in {prompt}");
    }
    let files = world.files(&branch("_2"));
    assert_eq!(files[LIBRARY], "fixed\n");
    assert_eq!(files["docs/newer.md"], "newer\n");
    assert_eq!(head(&world, &branch("")), failed);
    assert_eq!(world.branches(), [&branch(""), &branch("_2"), "main"]);

    let output = world.update(&[OLD, "--continue"]);
    assert_eq!(output.status.code(), Some(2), "{}", text(&output));
    assert!(text(&output).contains("_2 has passed already"));
    let logs = world.path("repo/target/agent-update");
    for run in ["", "_2"] {
        assert!(logs.join(format!("codex-{OLD}{run}/summary.md")).exists());
    }
}

#[test]
fn a_second_failure_loses_neither_run_and_work_by_hand_can_end_it_without_codex() {
    let world = failed_once("printf 'bad b\\nbad %s\\n' $run > crates/codex/src/lib.rs\n");
    let failed = head(&world, &branch(""));
    let output = world.update(&[OLD, "--continue"]);
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert_eq!(head(&world, &branch("")), failed);
    let second = head(&world, &branch("_2"));
    let message = world.git(&["log", "-1", "--format=%B", &branch("_2")]);
    assert!(message.contains("## Before this run"), "{message}");
    assert!(message.contains("said in run 2") && message.contains("said in run 6"));

    // Checking it again without Codex adds nothing, so there is no third branch.
    let launched = world.count("codex.log", "exec");
    let output = world.update(&[OLD, "--continue", "--no-ai"]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert_eq!(head(&world, &branch("_2")), second);
    assert_eq!(world.branches().len(), 3);

    let folder = format!("wt/codex-{OLD}_2");
    world.git(&["worktree", "add", "--quiet", &folder, &branch("_2")]);
    world.put(&format!("repo/{folder}/{LIBRARY}"), "bad half\n");
    world.git(&[
        "-C",
        &folder,
        "commit",
        "--quiet",
        "--all",
        "--message",
        "by hand",
    ]);
    // It is not enough yet, and the folder is there already.
    let output = world.update(&[OLD, "--continue", "--no-ai"]);
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("It is checked out in ") && !shown.contains("git worktree add"));

    world.put(&format!("repo/{folder}/{LIBRARY}"), "fixed\nby hand\n");
    world.git(&[
        "-C",
        &folder,
        "commit",
        "--quiet",
        "--all",
        "--message",
        "by hand",
    ]);
    let output = world.update(&[OLD, "--continue", "--no-ai"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    assert_eq!(world.files(&branch("_3"))[LIBRARY], "fixed\nby hand\n");
    assert_eq!(world.count("codex.log", "exec"), launched);
}

#[test]
fn changes_that_do_not_fit_the_code_of_now_stop_the_run_and_nothing_is_lost() {
    let world = failed_once("exit 1\n");
    let failed = head(&world, &branch(""));
    world.put(&format!("repo/{LIBRARY}"), "written anew\n");
    world.commit("another way");
    let output = world.update(&[OLD, "--continue"]);
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(2), "{shown}");
    assert!(
        shown.contains("do not fit") && shown.contains(LIBRARY),
        "{shown}"
    );
    assert_eq!(world.count("codex.log", "exec"), 4);
    assert_eq!(head(&world, &branch("")), failed);
    assert_eq!(world.branches(), [&branch(""), "main"]);
    assert_eq!(world.git(&["worktree", "list"]).lines().count(), 1);
    assert_eq!(world.git(&["status", "--porcelain"]), "");
}

#[test]
fn there_has_to_be_a_run_to_go_on_from() {
    let world = World::new("exit 1\n");
    let output = world.update(&[OLD, "--continue"]);
    assert_eq!(output.status.code(), Some(2), "{}", text(&output));
    assert!(text(&output).contains("there is no branch"));
    world.assert_tidy();
}
