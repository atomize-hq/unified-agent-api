//! Starts Codex to do work in a copy of the repo. Every command that launches Codex should use this.
//!
//! It does not go through this repo's own Codex wrapper: the work may be to repair that.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use serde_json::json;

use super::{
    process::{self, Ended},
    text::tokens_used,
};

/// Set for the Codex that works. A command that starts Codex refuses to run when it finds this.
pub const INSIDE: &str = "UAA_WORKER_RUN";

/// Newer models get no tools without this program next to `codex`.
const TOOL_HOST: &str = "codex-code-mode-host";

/// What the Codex that works may read and write.
const PROFILE: &str = "agent_update";

/// An instruction did not stop a launched Codex from starting its own workflow again, so this does.
pub fn refuse_inside() -> Result<(), String> {
    match std::env::var_os(INSIDE) {
        Some(_) => Err(format!(
            "this is running inside a Codex that the command itself launched ({INSIDE} is set), and \
             that Codex must not launch another"
        )),
        None => Ok(()),
    }
}

/// The Codex that works. It is never the program under test.
#[derive(Debug)]
pub struct Worker {
    program: PathBuf,
    pub model: Option<String>,
    pub effort: Option<String>,
}

pub struct Job<'a> {
    /// The copy of the repo. Codex can write only there and in the temporary folder.
    pub copy: &'a Path,
    /// A temporary folder of this job.
    pub scratch: &'a Path,
    pub prompt: &'a str,
    /// Where the prompt, the log and the answer go.
    pub logs: &'a Path,
    pub limit: Duration,
}

pub struct Answer {
    pub ended: Ended,
    pub took: Duration,
    /// As Codex counts them: without input that was cached. None when it did not end well.
    pub tokens: Option<u64>,
    /// What Codex said last. It is no proof of anything.
    pub said: String,
}

impl Worker {
    /// `codex` is a path, or `None` for the one on `PATH`. Model and effort come from the user's own
    /// Codex settings when they are not given.
    pub fn find(
        codex: Option<&Path>,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<Self, String> {
        let program = match codex {
            Some(path) => path.to_path_buf(),
            None => on_path("codex").ok_or("`codex` is not on PATH")?,
        };
        let real = program
            .canonicalize()
            .map_err(|error| format!("{}: {error}", program.display()))?;
        let folders: Vec<_> = real.iter().collect();
        if folders
            .windows(2)
            .any(|pair| pair[0] == "target" && pair[1] == "agent-check")
        {
            return Err(format!(
                "{} is the program under test. The Codex that does the work has to be another install",
                program.display()
            ));
        }
        if !has_tool_host(&real) {
            return Err(format!(
                "there is no `{TOOL_HOST}` with {}. Newer models get no tools without it. Install the \
                 whole Codex package, or name another install with --codex",
                program.display()
            ));
        }
        let settings = own_settings();
        let own = |name: &str| Some(settings.as_ref()?.get(name)?.as_str()?.to_string());
        Ok(Self {
            program,
            model: model.or_else(|| own("model")),
            effort: effort.or_else(|| own("model_reasoning_effort")),
        })
    }

    pub fn describe(&self) -> String {
        format!(
            "{}, model {}, effort {}",
            self.program.display(),
            self.model.as_deref().unwrap_or("Codex's default"),
            self.effort.as_deref().unwrap_or("Codex's default")
        )
    }

    pub fn launch(&self, job: &Job) -> Result<Answer, String> {
        let file = |name: &str| job.logs.join(name);
        // In the form `[$name](path)`, Codex takes the skill at the path, whatever its name.
        let prompt = job.prompt.replace("[$", "[ $");
        fs::write(file("prompt.md"), prompt).map_err(|error| format!("prompt: {error}"))?;
        let mut command = Command::new(&self.program);
        process::clean(&mut command, job.scratch);
        command
            .env(INSIDE, "1")
            .env("CARGO_NET_OFFLINE", "true")
            .current_dir(job.copy)
            .args(self.arguments(job)?);
        let started = Instant::now();
        let ended = process::run(
            &mut command,
            Some(&file("prompt.md")),
            &file("codex.log"),
            job.limit,
        )?;
        let took = started.elapsed();
        let said = fs::read_to_string(file("answer.md")).unwrap_or_default();
        Ok(Answer {
            ended,
            took,
            // Without its own end, what is last in the log can be from a command it ran.
            tokens: ended
                .well()
                .then(|| tokens_used(&file("codex.log"), &said))
                .flatten(),
            said,
        })
    }

    fn arguments(&self, job: &Job) -> Result<Vec<String>, String> {
        let mut arguments: Vec<String> = [
            "exec",
            // The user's settings can turn the sandbox off, and start tools that run outside it. Saved
            // rules can let commands out of it.
            "--ignore-user-config",
            "--ignore-rules",
            // Tools of the signed-in account, such as GitHub, need no local credential.
            "--disable",
            "apps",
            "--disable",
            "plugins",
            "--ephemeral",
            "--color",
            "never",
        ]
        .map(str::to_string)
        .to_vec();
        let mut setting = |text: String| arguments.extend(["-c".to_string(), text]);
        setting("approval_policy=\"never\"".into());
        for text in sandbox(&skill_folders())? {
            setting(text);
        }
        // Skills of the user are not listed, and not added where the prompt has a `$` before a name.
        setting("skills.include_instructions=false".into());
        setting(format!("skills.config={}", named_skills_off(job.prompt)?));
        // Codex would otherwise save the copy as a trusted folder in the user's settings.
        setting(agent_api::backends::codex::projects_setting(job.copy, true));
        if let Some(effort) = &self.effort {
            setting(format!("model_reasoning_effort={}", quoted(effort)));
        }
        if let Some(model) = &self.model {
            arguments.extend(["--model".into(), model.clone()]);
        }
        let path = |path: &Path| path.display().to_string();
        arguments.extend(["--cd".into(), path(job.copy)]);
        let answer = path(&job.logs.join("answer.md"));
        arguments.extend(["--output-last-message".into(), answer, "-".into()]);
        Ok(arguments)
    }
}

/// Codex may write in its working folder and `TMPDIR` only, reach no network, and not read the user's own
/// skills. That takes a permission profile, which counts only without `--sandbox`. The last two are for a
/// Codex that has no profiles: it then takes `workspace-write`, as the folder is trusted.
fn sandbox(skills: &[PathBuf]) -> Result<[String; 4], String> {
    let mut files = json!({":slash_tmp": "read"});
    for folder in skills {
        files[folder.display().to_string()] = json!("deny");
    }
    let network = json!({"enabled": false});
    let profile = json!({"extends": ":workspace", "network": network, "filesystem": files});
    Ok([
        format!("default_permissions=\"{PROFILE}\""),
        format!("permissions.{PROFILE}={}", toml(&profile)?),
        "sandbox_workspace_write.network_access=false".into(),
        "sandbox_workspace_write.exclude_slash_tmp=true".into(),
    ])
}

fn skill_folders() -> Vec<PathBuf> {
    let of_agents = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".agents"));
    let folders = [of_agents, codex_home()].into_iter().flatten();
    folders.map(|folder| folder.join("skills")).collect()
}

/// Codex adds a skill to a prompt that names it as `$name`. The logs in our prompts can do so by accident.
fn named_skills_off(prompt: &str) -> Result<String, String> {
    // As Codex reads a name: it ends at the first other character, also at an `é`.
    let part = |c: char| c.is_ascii_alphanumeric() || "_-:".contains(c);
    let mut names = BTreeSet::new();
    for text in prompt.split('$').skip(1) {
        let name = &text[..text.find(|c| !part(c)).unwrap_or(text.len())];
        names.extend([name, name.trim_end_matches(['_', '-', ':'])]);
    }
    names.remove("");
    let off = names
        .iter()
        .map(|name| json!({"name": name, "enabled": false}));
    toml(&off.collect())
}

fn toml(value: &serde_json::Value) -> Result<String, String> {
    codex::config_value(value).ok_or_else(|| format!("no setting for Codex: {value}"))
}

fn quoted(text: &str) -> String {
    toml_edit::Value::from(text).to_string()
}

fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|folder| folder.join(name))
        .find(|file| file.is_file())
}

fn codex_home() -> Option<PathBuf> {
    let folder = std::env::var_os("CODEX_HOME").map(PathBuf::from);
    folder.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".codex")))
}

fn own_settings() -> Option<toml_edit::DocumentMut> {
    let text = fs::read_to_string(codex_home()?.join("config.toml")).ok()?;
    text.parse().ok()
}

/// Next to the program itself, or in the npm package whose script starts it.
fn has_tool_host(program: &Path) -> bool {
    let next_to_it = |program: &Path| program.with_file_name(TOOL_HOST).is_file();
    let is_script = program.extension().is_some_and(|kind| kind == "js");
    let package = program.ancestors().nth(2);
    next_to_it(program)
        || (is_script && package.is_some_and(|package| holds(package, TOOL_HOST, 8)))
}

fn holds(folder: &Path, name: &str, depth: usize) -> bool {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).any(|path| {
        (path.ends_with(name) && path.is_file())
            || (depth > 0 && path.is_dir() && holds(&path, name, depth - 1))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(folder: &Path) -> Result<Worker, String> {
        fs::write(folder.join("codex"), "").unwrap();
        Worker::find(
            Some(&folder.join("codex")),
            Some("a-model".into()),
            Some("high".into()),
        )
    }

    #[test]
    fn the_sandbox_is_on_and_nothing_can_turn_it_off() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join(TOOL_HOST), "").unwrap();
        let worker = worker(folder.path()).unwrap();
        let arguments = worker.arguments(&Job {
            copy: folder.path(),
            scratch: folder.path(),
            prompt: "a $skill, $otheré $HOME/x",
            logs: folder.path(),
            limit: Duration::ZERO,
        });
        let arguments = arguments.unwrap();
        let has = |pair: [&str; 2]| arguments.windows(2).any(|found| found == pair);
        // With `--sandbox`, Codex would not use the profile.
        assert!(!arguments.contains(&"--sandbox".to_string()));
        assert!(
            has(["-c", "default_permissions=\"agent_update\""]),
            "{arguments:?}"
        );
        let profile = arguments
            .iter()
            .find_map(|text| text.strip_prefix("permissions.agent_update="));
        let profile = profile.unwrap();
        for part in [
            r#"extends = ":workspace""#,
            "network = { enabled = false }",
            r#"":slash_tmp" = "read""#,
            r#"/.agents/skills" = "deny""#,
        ] {
            assert!(profile.contains(part), "{part} in {profile}");
        }
        assert!(has(["-c", "sandbox_workspace_write.network_access=false"]));
        assert!(has([
            "-c",
            "sandbox_workspace_write.exclude_slash_tmp=true"
        ]));
        assert!(has(["-c", "skills.include_instructions=false"]));
        let off = arguments
            .iter()
            .find(|text| text.starts_with("skills.config="));
        let off = off.unwrap();
        assert!(
            ["\"skill\"", "\"other\"", "\"HOME\""]
                .iter()
                .all(|name| off.contains(name)),
            "{off}"
        );
        assert!(has(["--model", "a-model"]));
        assert!(has(["-c", "model_reasoning_effort=\"high\""]));
        for needed in ["--ignore-user-config", "--ignore-rules"] {
            assert!(arguments.iter().any(|argument| argument == needed));
        }
        for argument in &arguments {
            assert!(!argument.contains("danger") && !argument.contains("bypass"));
        }
    }

    /// With the installed Codex, whose `sandbox` command starts no model. The one that `agent update` launches
    /// cannot start a sandbox in its own.
    #[test]
    fn the_real_sandbox_leaves_only_the_folders_of_the_run_open() {
        let Some(program) = on_path("codex").filter(|_| std::env::var_os(INSIDE).is_none()) else {
            eprintln!("not checked, as there is no `codex` that can be started here");
            return;
        };
        // Not below `/tmp`, which is what has to be closed.
        let folder = tempfile::tempdir_in("/var/tmp").unwrap();
        let place = |name: &str| folder.path().join(name);
        let skill = place("codex/skills/mine");
        for folder in [&skill, &place("repo/.codex/skills/ours"), &place("tmp")] {
            fs::create_dir_all(folder).unwrap();
        }
        fs::write(skill.join("SKILL.md"), "mine").unwrap();
        fs::write(place("repo/.codex/skills/ours/SKILL.md"), "ours").unwrap();
        let name = folder.path().file_name().unwrap().to_str().unwrap();
        let shared = PathBuf::from("/tmp").join(format!("uaa-{name}"));
        let script = format!(
            "echo x > '{shared}' && echo shared; echo x > \"$TMPDIR/x\" && echo own; \
             echo x > x && echo repo; cat .codex/skills/ours/SKILL.md; echo; cat '{skill}/SKILL.md'",
            shared = shared.display(),
            skill = skill.display()
        );
        let mut command = Command::new(program);
        command.env_clear();
        for name in ["PATH", "LANG"] {
            command.envs(std::env::var_os(name).map(|value| (name, value)));
        }
        command
            .env("HOME", folder.path())
            .env("CODEX_HOME", place("codex"))
            .env("TMPDIR", place("tmp"))
            .current_dir(place("repo"))
            .arg("sandbox");
        let settings = sandbox(&[place("codex/skills")]).unwrap();
        for text in settings {
            command.args(["-c", &text]);
        }
        let output = command.args(["--", "sh", "-c", &script]).output().unwrap();
        let left = shared.exists();
        let _ = fs::remove_file(&shared);
        assert!(!left, "{output:?}");
        let said = String::from_utf8_lossy(&output.stdout);
        assert_eq!(said.trim(), "own\nrepo\nours", "{output:?}");
    }

    #[test]
    fn the_program_under_test_and_an_install_without_its_tool_host_are_refused() {
        let folder = tempfile::tempdir().unwrap();
        let error = worker(folder.path()).unwrap_err();
        assert!(error.contains(TOOL_HOST), "{error}");
        let tested = folder.path().join("target/agent-check/bin/codex/1.0.0");
        fs::create_dir_all(&tested).unwrap();
        fs::write(tested.join(TOOL_HOST), "").unwrap();
        let error = worker(&tested).unwrap_err();
        assert!(error.contains("under test"), "{error}");
    }

    #[test]
    fn the_npm_package_has_its_tool_host_further_down() {
        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("bin/codex.js");
        let native = folder
            .path()
            .join("node_modules/@openai/codex-x/vendor/x/bin");
        for folder in [script.parent().unwrap(), &native] {
            fs::create_dir_all(folder).unwrap();
        }
        assert!(!has_tool_host(&script));
        fs::write(native.join(TOOL_HOST), "").unwrap();
        assert!(has_tool_host(&script));
    }
}
