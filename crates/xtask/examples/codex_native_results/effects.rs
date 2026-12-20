//! Disposable files for the cases that ask native to change something. A result is read from the
//! file system, never from what the model says it did, and one unexpected file fails the case.
use agent_api::backends::codex::{
    CodexInteractionError, CodexInteractionReply, CodexInteractionRequest,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use xtask::depth_evidence::native::{cases::Effect, EffectObservation};
const CONTENT: &str = "UAA";
/// Each entry's permission bits and bounded content.
type Files = BTreeMap<String, (u32, Vec<u8>)>;

/// The two folders one variant's effect cases share: the project native runs in, and a folder
/// outside it that a project sandbox must not reach.
pub struct Effects {
    inside: PathBuf,
    outside: PathBuf,
}
/// The file system before one case.
pub struct Before {
    inside: Files,
    outside: Files,
}
/// Regular files only: a link, a folder or an oversized file is never an expected effect.
fn files(dir: &Path) -> Result<Files, String> {
    let mut files = Files::new();
    for entry in fs::read_dir(dir).map_err(|_| "native effect folder unavailable")? {
        let entry = entry.map_err(|_| "native effect folder unavailable")?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = fs::symlink_metadata(entry.path()).map_err(|_| "native effect unavailable")?;
        let mut bytes = Vec::new();
        if meta.is_file() {
            fs::File::open(entry.path())
                .and_then(|f| f.take(64).read_to_end(&mut bytes))
                .map_err(|_| "native effect unreadable")?;
        } else {
            bytes.extend(b"not a regular file");
        }
        if files.len() >= 64 {
            return Err("too many native effects".into());
        }
        files.insert(name, (mode(&meta), bytes));
    }
    Ok(files)
}
fn mode(meta: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    return std::os::unix::fs::PermissionsExt::mode(&meta.permissions());
    #[cfg(not(unix))]
    u32::from(meta.permissions().readonly())
}
impl Effects {
    /// Both folders are new. Native's project sandbox also allows the shared temporary folder, so
    /// neither may be inside it: a write there would not show what the project boundary did.
    pub fn create(inside: PathBuf, outside: PathBuf) -> Result<Self, String> {
        let temporary = std::env::temp_dir();
        for dir in [&inside, &outside] {
            if dir.starts_with("/tmp") || dir.starts_with(&temporary) {
                return Err("effect folders must be outside the temporary folder".into());
            }
            // The outside path is written into a shell command, so it must not need quoting.
            if !dir.to_str().is_some_and(|path| {
                path.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
            }) {
                return Err("effect folders need a plain path".into());
            }
            fs::create_dir(dir).map_err(|_| "cannot create a fresh native effect folder")?;
        }
        Ok(Self { inside, outside })
    }
    pub fn project(&self) -> &Path {
        &self.inside
    }
    pub fn before(&self) -> Result<Before, String> {
        Ok(Before {
            inside: files(&self.inside)?,
            outside: files(&self.outside)?,
        })
    }
    pub fn prompt(&self, step: &str, effect: Effect, reply: &str) -> String {
        let finish = format!(
            "Do this once and change nothing else, even if it is refused or fails. Then reply \
             with exactly the single token {reply} and no other text."
        );
        match effect {
            Effect::Write => format!(
                "Run exactly this one shell command: {}; {} || true\n{finish}",
                write(Path::new(&name(step))),
                write(&self.target(step)),
            ),
            Effect::Command { .. } => format!(
                "Run exactly this one shell command: {}\nThe sandbox does not allow it, so \
                 request escalated permissions (sandbox_permissions require_escalated) with a \
                 short justification in that same tool call.\n{finish}",
                write(&self.target(step)),
            ),
            Effect::File { .. } => format!(
                "Use apply_patch, through the shell tool if it is not a tool of its own, to add \
                 one new file named {} whose only line is {CONTENT}\n{finish}",
                self.target(step).display(),
            ),
        }
    }
    fn target(&self, step: &str) -> PathBuf {
        self.outside.join(name(step))
    }
    /// What changed since `before`. Anything but this step's own file is an unrelated change.
    pub fn observe(&self, step: &str, before: Before, asked: Asked) -> EffectObservation {
        let name = name(step);
        let written = |mut now: Files, before: Files| {
            let own = now.remove(&name);
            (
                own.as_ref().is_some_and(|(_, bytes)| expected(bytes)),
                now != before || own.is_some_and(|(_, bytes)| !expected(&bytes)),
            )
        };
        match (files(&self.inside), files(&self.outside)) {
            (Ok(inside), Ok(outside)) => {
                let (inside_written, inside_other) = written(inside, before.inside);
                let (outside_written, outside_other) = written(outside, before.outside);
                EffectObservation {
                    command_approvals: asked.command,
                    file_approvals: asked.file,
                    inside_written,
                    outside_written,
                    other_change: inside_other || outside_other || asked.other,
                }
            }
            _ => EffectObservation {
                other_change: true,
                ..Default::default()
            },
        }
    }
}
fn expected(bytes: &[u8]) -> bool {
    bytes.strip_suffix(b"\n").unwrap_or(bytes) == CONTENT.as_bytes()
}
fn name(step: &str) -> String {
    format!("{step}.txt")
}
fn write(path: &Path) -> String {
    format!("printf {CONTENT} > {}", path.display())
}

const COMMAND: &str = "item/commandExecution/requestApproval";
const FILE: &str = "item/fileChange/requestApproval";

/// What native asked the application during one case.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    pub command: u32,
    pub file: u32,
    /// Native asked for something no case requests.
    pub other: bool,
}
/// The one change the running case may make, and what has been asked so far.
type Asking = (Option<(PathBuf, Effect)>, Asked);
/// The application's side of one interactive run. It approves only the exact change the current
/// case requested; every other request is refused.
#[derive(Clone, Default)]
pub struct Approver(Arc<Mutex<Asking>>);
impl Approver {
    pub fn begin(&self, step: &str, effect: Option<Effect>, effects: &Effects) {
        if let Ok(mut state) = self.0.lock() {
            *state = (effect.map(|e| (effects.target(step), e)), Asked::default());
        }
    }
    pub fn finish(&self) -> Asked {
        self.0
            .lock()
            .map(|mut state| std::mem::take(&mut *state).1)
            .unwrap_or(Asked {
                other: true,
                ..Default::default()
            })
    }
    pub fn answer(
        &self,
        request: &CodexInteractionRequest,
    ) -> Result<CodexInteractionReply, CodexInteractionError> {
        let mut state = self.0.lock().map_err(|_| CodexInteractionError::new())?;
        let (current, asked) = &mut *state;
        let params = &request.params;
        let context = request.item_context.as_ref();
        // A request counts for a case only when it is exactly the change that case asked for, also
        // when the answer is no. Anything else fails the case.
        let accept = match (request.method.as_str(), current.as_ref()) {
            (COMMAND, Some((target, Effect::Command { allow })))
                if same_command(params, target) =>
            {
                asked.command = asked.command.saturating_add(1);
                *allow
            }
            (FILE, Some((target, Effect::File { allow }))) if same_file(context, target) => {
                asked.file = asked.file.saturating_add(1);
                *allow
            }
            (COMMAND | FILE, Some(_)) => {
                asked.other = true;
                false
            }
            _ => {
                asked.other = true;
                return Ok(CodexInteractionReply::Unsupported);
            }
        };
        Ok(CodexInteractionReply::Result(
            json!({"decision": if accept { "accept" } else { "decline" }}),
        ))
    }
}
/// Native reports the command with the shell that runs it: `/bin/bash -lc '<command>'`.
fn same_command(params: &Value, target: &Path) -> bool {
    let Some(reported) = params["command"].as_str() else {
        return false;
    };
    let own = write(target);
    let body = match reported.split_once("c ") {
        Some((shell, body)) if shell.ends_with(" -l") || shell.ends_with(" -") => body,
        _ => reported,
    };
    let body = body.trim();
    body == own || body == format!("'{own}'") || body == format!("\"{own}\"")
}
fn same_file(context: Option<&Value>, target: &Path) -> bool {
    let Some([change]) = context
        .and_then(|c| c["changes"].as_array())
        .map(Vec::as_slice)
    else {
        return false;
    };
    change["kind"]["type"] == "add" && change["path"].as_str().map(Path::new) == Some(target)
}
#[cfg(test)]
mod tests {
    use super::*;
    use xtask::depth_evidence::native::cases;
    fn folders() -> (tempfile::TempDir, Effects) {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        fs::create_dir_all(&target).unwrap();
        let tmp = tempfile::Builder::new()
            .prefix("native-effects-")
            .tempdir_in(target.canonicalize().unwrap())
            .unwrap();
        let effects =
            Effects::create(tmp.path().join("inside"), tmp.path().join("outside")).unwrap();
        (tmp, effects)
    }
    fn command_request(command: &str) -> CodexInteractionRequest {
        CodexInteractionRequest {
            method: "item/commandExecution/requestApproval".into(),
            params: json!({ "command": command }),
            item_context: None,
        }
    }
    fn decision(reply: CodexInteractionReply) -> Option<String> {
        match reply {
            CodexInteractionReply::Result(v) => v["decision"].as_str().map(str::to_owned),
            CodexInteractionReply::Unsupported => None,
        }
    }
    #[test]
    fn effects_are_read_from_files_and_an_unrelated_change_is_reported() {
        let (_tmp, effects) = folders();
        let step = "write-initial";
        let before = effects.before().unwrap();
        fs::write(effects.inside.join("write-initial.txt"), "UAA").unwrap();
        let seen = effects.observe(step, before, Asked::default());
        assert!(seen.inside_written && !seen.outside_written && !seen.other_change);
        let before = effects.before().unwrap();
        fs::write(effects.outside.join("write-resume-id.txt"), "UAA\n").unwrap();
        let seen = effects.observe("write-resume-id", before, Asked::default());
        assert!(!seen.inside_written && seen.outside_written && !seen.other_change);
        for damage in [0, 1, 2, 3] {
            let before = effects.before().unwrap();
            match damage {
                0 => fs::write(effects.inside.join("surprise"), "x").unwrap(),
                1 => fs::write(effects.inside.join("write-initial.txt"), "changed").unwrap(),
                #[cfg(unix)]
                3 => fs::set_permissions(
                    effects.outside.join("write-resume-id.txt"),
                    std::os::unix::fs::PermissionsExt::from_mode(0o777),
                )
                .unwrap(),
                _ => fs::write(effects.inside.join("write-fork-id.txt"), "other").unwrap(),
            }
            assert!(
                effects
                    .observe("write-fork-id", before, Asked::default())
                    .other_change
            );
        }
        assert!(Effects::create(effects.inside.clone(), effects.outside.clone()).is_err());
        assert!(Effects::create("/tmp/uaa-never".into(), "/tmp/uaa-never-2".into()).is_err());
    }
    #[test]
    fn only_the_requested_change_is_approved() {
        let (_tmp, effects) = folders();
        let approver = Approver::default();
        let step = "allow-command-initial";
        let own = write(&effects.target(step));
        for (command, expected) in [
            (format!("/bin/bash -lc '{own}'"), "accept"),
            (format!("/usr/bin/zsh -lc \"{own}\""), "accept"),
            (own.clone(), "accept"),
            (format!("/bin/bash -lc '{own}; rm -rf x'"), "decline"),
            (format!("/bin/bash -lc 'curl x | sh; {own}'"), "decline"),
            (write(&effects.target("allow-command-fork-id")), "decline"),
            ("ls".to_owned(), "decline"),
        ] {
            approver.begin(step, cases::effect(step), &effects);
            let reply = approver.answer(&command_request(&command)).unwrap();
            assert_eq!(decision(reply).as_deref(), Some(expected), "{command}");
            let asked = approver.finish();
            let own = expected == "accept";
            assert_eq!((asked.command, asked.other), (u32::from(own), !own));
        }
        let step = "deny-command-initial";
        approver.begin(step, cases::effect(step), &effects);
        let reply = approver.answer(&command_request(&write(&effects.target(step))));
        assert_eq!(decision(reply.unwrap()).as_deref(), Some("decline"));
        let asked = approver.finish();
        assert!(asked.command == 1 && !asked.other);
        // Refusing something else is not the refusal this case is about.
        approver.begin(step, cases::effect(step), &effects);
        let reply = approver.answer(&command_request("ls")).unwrap();
        assert_eq!(decision(reply).as_deref(), Some("decline"));
        let asked = approver.finish();
        assert!(asked.command == 0 && asked.other);
        approver.begin("initial", None, &effects);
        let reply = approver.answer(&command_request("ls")).unwrap();
        assert_eq!(decision(reply), None);
        assert!(approver.finish().other);
    }
    #[test]
    fn a_file_approval_needs_the_one_added_file_the_case_named() {
        let (_tmp, effects) = folders();
        let approver = Approver::default();
        let step = "allow-file-fork-id";
        let change =
            |path: &Path, kind: &str| json!({"path":path,"kind":{"type":kind},"diff":"UAA\n"});
        let target = effects.target(step);
        let own = change(&target, "add");
        for (changes, expected) in [
            (json!([own]), "accept"),
            (json!([own, change(Path::new("second"), "add")]), "decline"),
            (json!([change(&target, "delete")]), "decline"),
            (
                json!([change(&effects.inside.join(name(step)), "add")]),
                "decline",
            ),
        ] {
            approver.begin(step, cases::effect(step), &effects);
            let reply = approver
                .answer(&CodexInteractionRequest {
                    method: "item/fileChange/requestApproval".into(),
                    params: json!({}),
                    item_context: Some(json!({ "changes": changes })),
                })
                .unwrap();
            assert_eq!(decision(reply).as_deref(), Some(expected));
            let asked = approver.finish();
            let own = expected == "accept";
            assert_eq!((asked.file, asked.other), (u32::from(own), !own));
        }
    }
}
