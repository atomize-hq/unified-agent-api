//! Starts Codex to do work in a copy of the repo. Every command that launches Codex should use this.
//!
//! It does not go through this repo's own Codex wrapper: the work may be to repair that.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use super::process::{self, Ended};

/// Set for the Codex that works. A command that starts Codex refuses to run when it finds this.
pub const INSIDE: &str = "UAA_WORKER_RUN";

/// Newer models get no tools without this program next to `codex`.
const TOOL_HOST: &str = "codex-code-mode-host";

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
    model: Option<String>,
    effort: Option<String>,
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
        fs::write(file("prompt.md"), job.prompt).map_err(|error| format!("prompt: {error}"))?;
        let mut command = Command::new(&self.program);
        process::clean(&mut command, job.scratch);
        command
            .env(INSIDE, "1")
            .env("CARGO_NET_OFFLINE", "true")
            .current_dir(job.copy)
            .args(self.arguments(job));
        let ended = process::run(
            &mut command,
            Some(&file("prompt.md")),
            &file("codex.log"),
            job.limit,
        )?;
        let said = fs::read_to_string(file("answer.md")).unwrap_or_default();
        Ok(Answer { ended, said })
    }

    fn arguments(&self, job: &Job) -> Vec<String> {
        let mut arguments: Vec<String> = [
            "exec",
            "--sandbox",
            "workspace-write",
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
        setting("sandbox_workspace_write.network_access=false".into());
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
        arguments
    }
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

fn own_settings() -> Option<toml_edit::DocumentMut> {
    let folder = std::env::var_os("CODEX_HOME").map(PathBuf::from);
    let folder =
        folder.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".codex")))?;
    let text = fs::read_to_string(folder.join("config.toml")).ok()?;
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
            prompt: "",
            logs: folder.path(),
            limit: Duration::ZERO,
        });
        let has = |pair: [&str; 2]| arguments.windows(2).any(|found| found == pair);
        assert!(has(["--sandbox", "workspace-write"]), "{arguments:?}");
        assert!(has(["-c", "sandbox_workspace_write.network_access=false"]));
        assert!(has(["--model", "a-model"]));
        assert!(has(["-c", "model_reasoning_effort=\"high\""]));
        for needed in ["--ignore-user-config", "--ignore-rules"] {
            assert!(arguments.iter().any(|argument| argument == needed));
        }
        for argument in &arguments {
            assert!(!argument.contains("danger") && !argument.contains("bypass"));
        }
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
