//! What Codex changed: what it may not change is put back, and what a person has to look at is named.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
};

use quote::ToTokens;
use syn::Item;

use super::text::write;

/// Whether only the command may change `path`. Otherwise Codex could decide that its own work passed, or
/// write recordings, checksums and version files by hand.
pub fn is_kept(path: &str, agent: &str, manifests: &str) -> bool {
    const KEPT: [&str; 16] = [
        ".agents/",
        ".cargo/",
        ".claude/",
        ".codex/",
        ".config/",
        ".github/",
        "AGENTS.md",
        "CLAUDE.md",
        "Makefile",
        "cli_manifests/",
        "crates/xtask/src/agent_check/",
        "crates/xtask/src/agent_update/",
        "crates/xtask/src/main.rs",
        "crates/xtask/tests/recordings/",
        "docs/specs/agent-support-checklist.md",
        "rust-toolchain.toml",
    ];
    // What this agent's CLI is like, and which of its commands we leave out on purpose.
    let own = [
        format!("crates/xtask/src/agent_check/{agent}.rs"),
        format!("crates/xtask/src/agent_check/{agent}/"),
        format!("{manifests}/RULES.json"),
    ];
    let is_in = |place: &str| path == place || (place.ends_with('/') && path.starts_with(place));
    KEPT.into_iter().any(is_in) && !own.iter().any(|place| is_in(place))
}

/// A git repo and its files as they are now, also those that are not committed.
pub struct Repo<'a> {
    pub folder: &'a Path,
    /// Outside the repo, for an index of our own.
    pub scratch: &'a Path,
}

impl Repo<'_> {
    pub fn git(&self, arguments: &[&str]) -> Result<String, String> {
        git(self.folder, arguments, &[])
    }

    /// Everything but ignored files, as a git tree.
    pub fn tree(&self) -> Result<String, String> {
        let index = self.scratch.join("index").display().to_string();
        let index = [("GIT_INDEX_FILE", index.as_str())];
        git(self.folder, &["read-tree", "HEAD"], &index)?;
        git(self.folder, &["add", "--all"], &index)?;
        Ok(git(self.folder, &["write-tree"], &index)?
            .trim()
            .to_string())
    }

    /// The files that differ, each with git's letter for how.
    pub fn changed(&self, before: &str, after: &str) -> Result<BTreeMap<String, char>, String> {
        let list = self.git(&["diff", "--no-renames", "--name-status", "-z", before, after])?;
        let mut words = list.split('\0');
        let mut changed = BTreeMap::new();
        while let (Some(how), Some(path)) = (words.next(), words.next()) {
            changed.insert(path.to_string(), how.chars().next().unwrap_or('M'));
        }
        Ok(changed)
    }

    pub fn put_back(&self, tree: &str, changed: &BTreeMap<String, char>) -> Result<(), String> {
        for (path, how) in changed {
            if *how == 'A' {
                fs::remove_file(self.folder.join(path))
                    .map_err(|error| format!("{path}: {error}"))?;
            } else {
                let source = format!("--source={tree}");
                self.git(&["restore", &source, "--worktree", "--", path])?;
            }
        }
        Ok(())
    }

    /// Puts the changes of an earlier run on the code as it is here. The branch itself stays as it is.
    pub fn take_over(&self, branch: &str) -> Result<(), String> {
        let merge = ["merge", "--squash", "--ff", "--quiet", branch];
        let Err(error) = self.git(&merge) else {
            return Ok(());
        };
        let files = self.git(&["diff", "--name-only", "--diff-filter=U"])?;
        if files.is_empty() {
            return Err(error);
        }
        Err(format!(
            "the changes of {branch} do not fit the code as it is now, in:\n{files}Nothing was changed. Merge the \
             code as it is now into {branch}, repair these files, commit, and run the same command again"
        ))
    }

    /// The folder where a branch is checked out.
    pub fn folder_of(&self, branch: &str) -> Option<String> {
        let list = self.git(&["worktree", "list", "--porcelain"]).ok()?;
        let branch = format!("branch refs/heads/{branch}");
        let mut all = list.split("\n\n");
        let its = all.find(|its| its.lines().any(|line| line == branch))?;
        its.lines()
            .find_map(|line| line.strip_prefix("worktree "))
            .map(str::to_string)
    }

    /// What the commits of a branch say that are not part of the code here, newest first.
    pub fn told(&self, branch: &str) -> Result<String, String> {
        let new = format!("HEAD..{branch}");
        let told = self.git(&["log", "--no-merges", "--format=%B", &new])?;
        Ok(told.trim().to_string())
    }

    pub fn has(&self, tree: &str, path: &str) -> bool {
        self.git(&["cat-file", "-e", &format!("{tree}:{path}")])
            .is_ok()
    }

    fn file(&self, tree: &str, path: &str) -> String {
        self.git(&["show", &format!("{tree}:{path}")])
            .unwrap_or_default()
    }

    /// Existing tests, checks and check tools that are no longer what they were, but for `generated` files.
    pub fn weakened(
        &self,
        before: &str,
        after: &str,
        generated: &BTreeSet<String>,
    ) -> Result<Vec<String>, String> {
        let mut found = Vec::new();
        let changed = self.changed(before, after)?;
        for (path, how) in changed.iter().filter(|(_, how)| **how != 'A') {
            if generated.contains(path) {
                continue;
            }
            if path.ends_with(".rs") {
                let new = tests_in(path, &self.file(after, path));
                for (name, text) in tests_in(path, &self.file(before, path)) {
                    match new.get(&name) {
                        Some(now) if *now == text => {}
                        Some(_) => found.push(format!("{path}: `{name}` changed")),
                        None => found.push(format!("{path}: `{name}` removed")),
                    }
                }
            } else if judges(path) {
                let what = if *how == 'D' { "removed" } else { "changed" };
                found.push(format!("{path}: {what}"));
            }
        }
        Ok(found)
    }
}

/// Whether the whole file is a test, or decides whether something passes.
fn judges(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    // New lines in the list of setting names are shown one by one.
    name != "setting_names.txt"
        && (path.starts_with("crates/xtask/")
            || path.starts_with("scripts/")
            || path.ends_with("/RULES.json")
            || path.contains("/tests/")
            || name.starts_with("fake_")
            || name == "deny.toml"
            || ["tests.rs", "_test.rs"]
                .iter()
                .any(|end| name.ends_with(end)))
}

/// Everything in this file that is only there to test or judge, by name. A helper counts, as a test relies
/// on it.
fn tests_in(path: &str, source: &str) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    if let Ok(file) = syn::parse_file(source) {
        let whole = judges(path) || is_test(&file.attrs);
        if whole {
            // Such as one that leaves the whole file out.
            add(
                &mut found,
                "the file's attributes".into(),
                text(&file.attrs),
            );
        }
        look(&file.items, "", whole, &mut found);
    }
    found
}

fn look(items: &[Item], place: &str, inside: bool, found: &mut BTreeMap<String, String>) {
    for item in items {
        let (name, attributes) = match item {
            Item::Const(item) => (item.ident.to_string(), &item.attrs),
            Item::Enum(item) => (item.ident.to_string(), &item.attrs),
            Item::Fn(item) => (item.sig.ident.to_string(), &item.attrs),
            Item::Impl(item) => {
                let of = item
                    .trait_
                    .as_ref()
                    .map(|(_, of, _)| format!("{} for ", tokens(of)));
                let name = format!("impl {}{}", of.unwrap_or_default(), tokens(&item.self_ty));
                (name, &item.attrs)
            }
            Item::Macro(item) => (format!("{}!", tokens(&item.mac.path)), &item.attrs),
            Item::Mod(item) => (item.ident.to_string(), &item.attrs),
            Item::Static(item) => (item.ident.to_string(), &item.attrs),
            Item::Struct(item) => (item.ident.to_string(), &item.attrs),
            Item::Trait(item) => (item.ident.to_string(), &item.attrs),
            Item::Type(item) => (item.ident.to_string(), &item.attrs),
            _ => continue,
        };
        let name = format!("{place}{name}");
        let inside = inside || is_test(attributes);
        match item {
            Item::Mod(module) => {
                if inside {
                    add(found, name.clone(), text(attributes));
                }
                if let Some((_, items)) = &module.content {
                    look(items, &format!("{name}::"), inside, found);
                }
            }
            _ if inside => add(found, name, tokens(item)),
            _ => {}
        }
    }
}

fn is_test(attributes: &[syn::Attribute]) -> bool {
    let all = attributes.iter().map(tokens);
    all.into_iter()
        .any(|text| text.contains("cfg (test)") || text.contains("(test ,"))
}

/// Two of one name, such as two macros, count as one.
fn add(found: &mut BTreeMap<String, String>, name: String, text: String) {
    found.entry(name).or_default().push_str(&text);
}

fn tokens(part: &impl ToTokens) -> String {
    part.to_token_stream().to_string()
}

fn text(attributes: &[syn::Attribute]) -> String {
    attributes.iter().map(tokens).collect()
}

/// Settings that the agent's list of names has and had not before.
pub fn newly_sorted(before: &str, after: &str) -> Vec<String> {
    let before: BTreeSet<_> = before.lines().collect();
    let new = after
        .lines()
        .filter(|line| !line.starts_with('#') && !before.contains(line));
    new.map(str::to_string).collect()
}

impl Repo<'_> {
    pub fn newly_sorted(&self, agent: &str, before: &str, after: &str) -> Vec<String> {
        let list = format!("crates/xtask/src/agent_check/{agent}/setting_names.txt");
        newly_sorted(&self.file(before, &list), &self.file(after, &list))
    }

    pub fn commit(&self, message: &str) -> Result<String, String> {
        let file = self.scratch.join("commit-message");
        write(&file, message)?;
        self.git(&["add", "--all"])?;
        let file = file.display().to_string();
        self.git(&["commit", "--quiet", "-F", &file])?;
        Ok(self
            .git(&["rev-parse", "--short", "HEAD"])?
            .trim()
            .to_string())
    }
}

pub fn git(folder: &Path, arguments: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
    let mut command = Command::new("git");
    // Those of a caller could point to another repo.
    for (name, _) in
        std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("GIT_"))
    {
        command.env_remove(name);
    }
    let output = command
        .arg("-C")
        .arg(folder)
        // The user's own hooks are for their commits, and could push.
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(arguments)
        .envs(env.iter().copied())
        .output()
        .map_err(|error| format!("git: {error}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let why = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(format!("git {}: {why}", arguments.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_may_change_the_agents_own_check_but_nothing_that_decides() {
        let kept = |path| is_kept(path, "codex", "cli_manifests/codex");
        for path in [
            "crates/codex/src/lib.rs",
            "crates/xtask/src/agent_check/codex.rs",
            "crates/xtask/src/agent_check/codex/setting_names.txt",
            "cli_manifests/codex/RULES.json",
        ] {
            assert!(!kept(path), "{path}");
        }
        for path in [
            "crates/xtask/src/agent_check/report.rs",
            "crates/xtask/src/agent_update/mod.rs",
            "crates/xtask/tests/recordings/codex/1.0.0/run-answer.jsonl",
            "cli_manifests/codex/latest_validated.txt",
            "cli_manifests/codex/artifacts.lock.json",
            "cli_manifests/claude_code/RULES.json",
            "Makefile",
            ".github/workflows/ci.yml",
        ] {
            assert!(kept(path), "{path}");
        }
    }

    #[test]
    fn changed_and_removed_tests_are_found_and_new_ones_are_not() {
        let folder = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let repo = Repo {
            folder: folder.path(),
            scratch: scratch.path(),
        };
        let put = |path: &str, text: &str| {
            let path = folder.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let code = |body: &str| format!("fn work() {{}}\n#[cfg(test)]\nmod tests {{ {body} }}\n");
        repo.git(&["init", "--quiet"]).unwrap();
        repo.git(&["config", "user.name", "a"]).unwrap();
        repo.git(&["config", "user.email", "a@b.c"]).unwrap();
        put(
            "a/src/lib.rs",
            &code("#[test] fn one() { assert!(true) } #[test] fn two() {}"),
        );
        put("a/tests/grown.rs", "fn one() {}\n");
        put("a/tests/gone.rs", "fn one() {}\n");
        put("a/tests/off.rs", "fn one() {}\n");
        put("a/tests/ignored.rs", "#[test] fn one() {}\n");
        put("a/tests/data.json", "{}\n");
        put("a/tests/made.json", "{}\n");
        repo.commit("start").unwrap();
        let before = repo.tree().unwrap();
        put(
            "a/src/lib.rs",
            &code("#[test] fn one() {} #[test] fn new() {}").replace("work", "more"),
        );
        put("a/tests/grown.rs", "fn one() {}\nfn two() {}\n");
        put("a/tests/off.rs", "#![cfg(windows)]\nfn one() {}\n");
        put("a/tests/ignored.rs", "#[test] #[ignore] fn one() {}\n");
        put("a/tests/data.json", "{\"a\": 1}\n");
        put("a/tests/made.json", "{\"a\": 1}\n");
        put("a/tests/new.rs", "fn one() {}\n");
        fs::remove_file(folder.path().join("a/tests/gone.rs")).unwrap();
        let after = repo.tree().unwrap();
        assert_eq!(
            repo.weakened(&before, &after, &["a/tests/made.json".to_string()].into())
                .unwrap(),
            [
                "a/src/lib.rs: `tests::one` changed",
                "a/src/lib.rs: `tests::two` removed",
                "a/tests/data.json: changed",
                "a/tests/gone.rs: `one` removed",
                "a/tests/ignored.rs: `one` changed",
                "a/tests/off.rs: `the file's attributes` changed",
            ]
        );
        repo.put_back(&before, &repo.changed(&before, &after).unwrap())
            .unwrap();
        assert_eq!(repo.tree().unwrap(), before);
    }

    #[test]
    fn only_new_lines_of_the_names_list_are_newly_sorted() {
        let new = newly_sorted("# a\nallowed tui\n", "# b\nallowed tui\nrefused cloud\n");
        assert_eq!(new, ["refused cloud"]);
    }
}
