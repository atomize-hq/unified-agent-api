//! A small repo in which `agent update` can run from start to end. Codex, cargo, make, curl and the agent's CLI are
//! fakes, so no model, no download and no build is needed.

use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde_json::json;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

pub const OLD: &str = "1.0.0";
pub const NEW: &str = "1.1.0";
pub const LIBRARY: &str = "crates/codex/src/lib.rs";
pub const TEST: &str = "crates/codex/tests/reads.rs";

/// Knows `model` and one feature. `NEW` also knows `cloud`.
pub const CLI: &str = r#"#!/bin/sh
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

/// Does what the real `xtask` commands would do, as far as `agent update` depends on it. The library says what is
/// wrong: the real CLI check passes once it has `fixed` and no `bad <row>`, and the tests fail for each
/// `slow <test>`, the first time for `once`, and never end with `hang`.
pub const CARGO: &str = r#"#!/bin/sh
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
    # That of a new version is another one in each round.
    [ "$version" = 1.1.0 ] && made=", \"round\": $(wc -l < "$here/cargo.log")"
    echo "{\"status\": \"validated\"$made}" > "$root/versions/$version.json" ;;
  *" agent check "*" --record")
    mkdir -p "crates/xtask/tests/recordings/codex/$version"
    echo recorded > crates/xtask/tests/recordings/codex/run.jsonl ;;
esac
library=crates/codex/src/lib.rs
case "$*" in
  "test "*)
    git ls-files --others --exclude-standard | grep . && exit 1
    grep -q '^hang' $library && { sleep 300 & echo $! > "$here/child"; wait; }
    echo 'test a::good ... ok'
    grep -q '^once' $library && [ ! -e "$here/once" ] && { touch "$here/once"; echo 'test a::now_and_then ... FAILED'; exit 1; }
    sed -n 's/^slow \(.*\)/test \1 ... FAILED/p' $library
    grep -q '^slow' $library && exit 1 ;;
  *" agent check "*)
    printf 'Passed:\n  1 [run] a good row\n\nFailed:\n'
    sed -n 's/^bad /  2 [run] /p' $library
    grep -q '^bad' $library && exit 1
    grep -q '^fixed' $library || { echo "  2 [run] an unknown event"; exit 1; } ;;
esac
exit 0
"#;

/// Gives what lies in the folder `web`, by the last part of the address.
pub const CURL: &str = r#"#!/bin/sh
for last in "$@"; do :; done
while [ "$1" != --output ]; do shift; done
exec cp "$(dirname "$0")/web/$(basename "$last")" "$2"
"#;

pub struct World {
    folder: TempDir,
}

impl World {
    /// `codex` is what the fake Codex does. Its own folder is `$here`, and it is started in the copy.
    pub fn new(codex: &str) -> Self {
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
        // Also so that no test shows anything on the screen of whoever runs it.
        for name in ["notify-send", "osascript"] {
            world.program(
                name,
                "#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/alert.log\"\nexit 1\n",
            );
        }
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

    pub fn path(&self, path: &str) -> PathBuf {
        self.folder.path().join(path)
    }

    pub fn put(&self, path: &str, text: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn program(&self, name: &str, text: &str) {
        self.put(&format!("bin/{name}"), text);
        let path = self.path(&format!("bin/{name}"));
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// What the fakes left behind, or nothing.
    pub fn left(&self, name: &str) -> String {
        fs::read_to_string(self.path(&format!("bin/{name}"))).unwrap_or_default()
    }

    /// A release with the fake CLI in it.
    pub fn archive(&self, version: &str, names: [&str; 2]) -> Vec<u8> {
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
    pub fn release(&self, named: Option<&[u8]>) {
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

    pub fn update(&self, more: &[&str]) -> Output {
        self.command(more).output().unwrap()
    }

    pub fn command(&self, more: &[&str]) -> Command {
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

    pub fn git(&self, arguments: &[&str]) -> String {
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
    pub fn files(&self, branch: &str) -> BTreeMap<String, String> {
        let names = self.git(&["ls-tree", "-r", "--name-only", branch]);
        let file = |name: &str| {
            (
                name.to_string(),
                self.git(&["show", &format!("{branch}:{name}")]),
            )
        };
        names.lines().map(file).collect()
    }

    pub fn commit(&self, message: &str) {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--message", message]);
    }

    /// How often this was started, with these words in its arguments.
    pub fn count(&self, log: &str, words: &str) -> usize {
        let log = self.left(log);
        log.lines().filter(|line| line.contains(words)).count()
    }

    pub fn branches(&self) -> Vec<String> {
        let names = self.git(&["branch", "--format", "%(refname:short)"]);
        names.lines().map(str::to_string).collect()
    }

    /// The copy is gone, and the person's own checkout is as it was.
    pub fn assert_tidy(&self) {
        assert_eq!(self.git(&["worktree", "list"]).lines().count(), 1);
        assert_eq!(self.git(&["status", "--porcelain"]), "");
        assert_eq!(self.git(&["branch", "--show-current"]), "main\n");
        assert_eq!(self.git(&["log", "--format=%s", "main"]), "start\n");
    }
}

pub fn target() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", _) => "aarch64-apple-darwin",
        (_, "aarch64") => "aarch64-unknown-linux-musl",
        _ => "x86_64-unknown-linux-musl",
    }
}

pub fn asset() -> String {
    format!("codex-{}.tar.gz", target())
}

pub fn lock(archive: &[u8]) -> String {
    let sha256 = hex::encode(Sha256::digest(archive));
    format!(
        "{{\n  \"artifacts\": [\n    {{\n      \"codex_version\": \"{OLD}\",\n      \"target_triple\": \"{}\",\n      \
         \"asset_name\": \"{}\",\n      \"download_url\": \"https://example.com/none\",\n      \"sha256\": \
         \"{sha256}\"\n    }}\n  ]\n}}\n",
        target(),
        asset()
    )
}

pub fn text(output: &Output) -> String {
    let all = [output.stdout.clone(), output.stderr.clone()].concat();
    String::from_utf8(all).unwrap()
}

/// Only this system can record a new version.
pub fn can_record() -> bool {
    target() == "x86_64-unknown-linux-musl"
}

pub fn alive(id: &str) -> bool {
    let shown = Command::new("ps")
        .args(["-o", "stat=", "-p", id.trim()])
        .output()
        .unwrap();
    let state = String::from_utf8(shown.stdout).unwrap();
    !state.trim().is_empty() && !state.starts_with('Z')
}
