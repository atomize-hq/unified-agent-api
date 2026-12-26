#![cfg(unix)]
//! `agent update` from start to end in a small repo. Codex, cargo, make, curl and the agent's CLI are fakes, so
//! no model, no download and no build is needed.

use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const OLD: &str = "1.0.0";
const NEW: &str = "1.1.0";
const LIBRARY: &str = "crates/codex/src/lib.rs";
const TEST: &str = "crates/codex/tests/reads.rs";

/// Knows `model` and one feature. `NEW` also knows `cloud`.
const CLI: &str = r#"#!/bin/sh
# NAMESstruct ConfigToml with COUNT elements
case "$*" in
  "features list") echo "hooks stable true"; exit 0 ;;
esac
name=${3%%=*}
case " WORDS " in
  *" $name "*) echo "Error loading config.toml: invalid type" ;;
  *) echo "Error loading config.toml: unknown configuration field \`$name\`" ;;
esac
exit 1
"#;

/// Does what the real `xtask` commands would do, as far as `agent update` depends on it. The real CLI check
/// passes once the library says `fixed`.
const CARGO: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/cargo.log"
env > "$here/check.env"
value() { while [ $# -gt 1 ]; do [ "$1" = "$wanted" ] && echo "$2"; shift; done; }
wanted=--out-file; file=$(value "$@")
wanted=--version; version=$(value "$@")
wanted=--root; root=$(value "$@")
case "$*" in
  *" codex-snapshot "*)
    mkdir -p "$(dirname "$file")"
    echo '{"collected_at": "2026-01-02T00:00:00Z", "commands": [{"path": ["exec"], "flags": [{"long": "--new"}]}]}' > "$file" ;;
  *" manifest-union "*) echo '{"commands": []}' > "$root/snapshots/$version/union.json" ;;
  *" manifest-version-metadata "*)
    mkdir -p "$root/versions"
    echo '{"status": "validated"}' > "$root/versions/$version.json" ;;
  *" agent check "*" --record")
    mkdir -p "crates/xtask/tests/recordings/codex/$version"
    echo recorded > crates/xtask/tests/recordings/codex/run.jsonl ;;
esac
case "$*" in
  "test "*) git ls-files --others --exclude-standard | grep . && exit 1 ;;
  *" agent check "*) echo "Failed:"; grep fixed crates/codex/src/lib.rs || { echo "  2 [run] an unknown event"; exit 1; } ;;
esac
exit 0
"#;

/// Gives what lies in the folder `web`, by the last part of the address.
const CURL: &str = r#"#!/bin/sh
for last in "$@"; do :; done
while [ "$1" != --output ]; do shift; done
exec cp "$(dirname "$0")/web/$(basename "$last")" "$2"
"#;

struct World {
    folder: TempDir,
}

impl World {
    /// `codex` is what the fake Codex does. Its own folder is `$here`, and it is started in the copy.
    fn new(codex: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let world = Self { folder };
        let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for file in [
            "cli_manifests/codex/RULES.json",
            "crates/xtask/data/agent_registry.toml",
            ".claude/skills/update-agent/SKILL.md",
        ] {
            world.put(
                &format!("repo/{file}"),
                &fs::read_to_string(real.join(file)).unwrap(),
            );
        }
        world.put("repo/.gitignore", "/target\n/wt\n");
        world.put(&format!("repo/{LIBRARY}"), "broken\n");
        world.put(&format!("repo/{TEST}"), "#[test]\nfn reads() {}\n");
        let names = "crates/xtask/src/agent_check/codex/setting_names.txt";
        world.put(
            &format!("repo/{names}"),
            "allowed features.hooks\nrefused model\n",
        );
        world.put(
            &format!("repo/cli_manifests/codex/snapshots/{OLD}/union.json"),
            "{\"commands\": []}\n",
        );
        let snapshot = format!("repo/cli_manifests/codex/snapshots/{OLD}/{}.json", target());
        world.put(
            &snapshot,
            "{\"collected_at\": \"2026-01-01T00:00:00Z\", \"commands\": []}\n",
        );
        for file in [
            "latest_validated.txt".to_string(),
            format!("pointers/latest_validated/{}.txt", target()),
            format!("pointers/latest_supported/{}.txt", target()),
        ] {
            world.put(
                &format!("repo/cli_manifests/codex/{file}"),
                &format!("{OLD}\n"),
            );
        }
        let about = format!("repo/cli_manifests/codex/versions/{OLD}.json");
        world.put(&about, "{\"status\": \"validated\"}\n");
        let recording = format!("repo/crates/xtask/tests/recordings/codex/{OLD}/run.jsonl");
        world.put(&recording, "recorded\n");
        let archive = world.archive(OLD, ["model", ""]);
        let there = format!("repo/target/agent-check/bin/codex/{OLD}/{}", asset());
        fs::create_dir_all(world.path(&there).parent().unwrap()).unwrap();
        fs::write(world.path(&there), &archive).unwrap();
        world.put(
            "repo/cli_manifests/codex/artifacts.lock.json",
            &lock(&archive),
        );

        world.program("cargo", CARGO);
        world.program("curl", CURL);
        for name in ["make", "python3"] {
            world.program(name, "#!/bin/sh\nexit 0\n");
        }
        world.program("codex-code-mode-host", "#!/bin/sh\n");
        let start = "#!/bin/sh\nhere=$(dirname \"$0\")\necho \"$*\" >> \"$here/codex.log\"\n\
             run=$(wc -l < \"$here/codex.log\" | tr -d ' ')\ncat > \"$here/prompt-$run.md\"\n\
             env > \"$here/codex.env\"\nfor a in \"$@\"; do [ \"$before\" = --output-last-message ] && answer=$a; \
             before=$a; done\n";
        world.program("codex", &format!("{start}{codex}"));

        for arguments in [
            &["init", "--quiet", "--initial-branch", "main"][..],
            &["config", "user.name", "A Person"],
            &["config", "user.email", "person@example.com"],
            &["add", "--all"],
            &["commit", "--quiet", "--message", "start"],
        ] {
            world.git(arguments);
        }
        world
    }

    fn path(&self, path: &str) -> PathBuf {
        self.folder.path().join(path)
    }

    fn put(&self, path: &str, text: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn program(&self, name: &str, text: &str) {
        self.put(&format!("bin/{name}"), text);
        let path = self.path(&format!("bin/{name}"));
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// What the fakes left behind, or nothing.
    fn left(&self, name: &str) -> String {
        fs::read_to_string(self.path(&format!("bin/{name}"))).unwrap_or_default()
    }

    /// A release with the fake CLI in it.
    fn archive(&self, version: &str, names: [&str; 2]) -> Vec<u8> {
        let folder = format!("release-{version}");
        let program = format!("codex-{}", target());
        let count = names.iter().filter(|name| !name.is_empty()).count();
        let text = CLI
            .replace("NAMES", &names.concat())
            .replace("WORDS", &names.join(" "))
            .replace("COUNT", &count.to_string());
        self.put(&format!("{folder}/{program}"), &text);
        let path = self.path(&folder);
        fs::set_permissions(path.join(&program), fs::Permissions::from_mode(0o755)).unwrap();
        let mut pack = Command::new("tar");
        pack.args(["-czf", "a.tar.gz", &program]).current_dir(&path);
        assert!(pack.status().unwrap().success());
        fs::read(path.join("a.tar.gz")).unwrap()
    }

    /// Puts `NEW` on the fake internet, with the checksum of `named`.
    fn release(&self, named: Option<&[u8]>) {
        let archive = self.archive(NEW, ["model", "cloud"]);
        let digest = hex::encode(Sha256::digest(named.unwrap_or(&archive)));
        let assets = [
            "codex-x86_64-unknown-linux-musl.tar.gz",
            "codex-aarch64-unknown-linux-musl.tar.gz",
            "codex-aarch64-apple-darwin.tar.gz",
            "codex-x86_64-pc-windows-msvc.exe",
        ];
        let assets = assets
            .map(|name| json!({"name": name, "size": 7, "digest": format!("sha256:{digest}")}));
        let about = json!({"published_at": "2026-01-02T00:00:00Z", "assets": assets});
        self.put(&format!("bin/web/rust-v{NEW}"), &about.to_string());
        fs::write(self.path(&format!("bin/web/{}", asset())), archive).unwrap();
    }

    fn update(&self, more: &[&str]) -> Output {
        self.command(more).output().unwrap()
    }

    fn command(&self, more: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_xtask"));
        let path = std::env::var("PATH").unwrap();
        command
            .args(["agent", "update", "codex", "--version"])
            .args(more)
            .args(if more.contains(&"--free-gb") {
                &[][..]
            } else {
                &["--free-gb", "0"]
            })
            .current_dir(self.path("repo"))
            .env("PATH", format!("{}:{path}", self.path("bin").display()))
            .env("HOME", self.path("home"))
            .env("GITHUB_TOKEN", "a-credential")
            .env("GH_TOKEN", "a-credential")
            .env("OPENAI_API_KEY", "a-credential")
            .env_remove("CODEX_HOME")
            .env_remove("UAA_WORKER_RUN");
        command
    }

    fn git(&self, arguments: &[&str]) -> String {
        let mut command = Command::new("git");
        let output = command
            .arg("-C")
            .arg(self.path("repo"))
            .args(arguments)
            .output()
            .unwrap();
        assert!(output.status.success(), "{arguments:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// Files by name and content on a branch.
    fn files(&self, branch: &str) -> BTreeMap<String, String> {
        let names = self.git(&["ls-tree", "-r", "--name-only", branch]);
        let file = |name: &str| {
            (
                name.to_string(),
                self.git(&["show", &format!("{branch}:{name}")]),
            )
        };
        names.lines().map(file).collect()
    }

    fn branches(&self) -> Vec<String> {
        let names = self.git(&["branch", "--format", "%(refname:short)"]);
        names.lines().map(str::to_string).collect()
    }

    /// The copy is gone, and the person's own checkout is as it was.
    fn assert_tidy(&self) {
        assert_eq!(self.git(&["worktree", "list"]).lines().count(), 1);
        assert_eq!(self.git(&["status", "--porcelain"]), "");
        assert_eq!(self.git(&["branch", "--show-current"]), "main\n");
        assert_eq!(self.git(&["log", "--format=%s", "main"]), "start\n");
    }
}

fn target() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", _) => "aarch64-apple-darwin",
        (_, "aarch64") => "aarch64-unknown-linux-musl",
        _ => "x86_64-unknown-linux-musl",
    }
}

fn asset() -> String {
    format!("codex-{}.tar.gz", target())
}

fn lock(archive: &[u8]) -> String {
    let sha256 = hex::encode(Sha256::digest(archive));
    format!(
        "{{\n  \"artifacts\": [\n    {{\n      \"codex_version\": \"{OLD}\",\n      \"target_triple\": \"{}\",\n      \
         \"asset_name\": \"{}\",\n      \"download_url\": \"https://example.com/none\",\n      \"sha256\": \
         \"{sha256}\"\n    }}\n  ]\n}}\n",
        target(),
        asset()
    )
}

fn text(output: &Output) -> String {
    let all = [output.stdout.clone(), output.stderr.clone()].concat();
    String::from_utf8(all).unwrap()
}

/// Only this system can record a new version.
fn can_record() -> bool {
    target() == "x86_64-unknown-linux-musl"
}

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
    assert!(place("Look here first") < place("## Checks"));
    assert!(place("crates/xtask/src/main.rs") < place("## Checks"));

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
        text(&output).contains("stopped at the time limit"),
        "{}",
        text(&output)
    );
    // What a command printed last is no count.
    assert!(text(&output).contains("Codex gave no number of tokens."));
    let child = world.left("child");
    assert!(!child.is_empty());
    // It has its own session and lost its parent. Only Linux lets the command find such a program, so
    // elsewhere it may go on, here until its 300 seconds are over.
    if cfg!(target_os = "linux") {
        let alive = Command::new("ps")
            .args(["-o", "stat=", "-p", &child])
            .output()
            .unwrap();
        let state = String::from_utf8(alive.stdout).unwrap();
        assert!(
            state.trim().is_empty() || state.starts_with('Z'),
            "{child} is {state}"
        );
    }
    assert_eq!(world.branches(), ["main"]);
    world.assert_tidy();
}
