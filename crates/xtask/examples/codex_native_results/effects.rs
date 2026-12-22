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
use xtask::depth_evidence::native::{
    cases::{self, Effect},
    EffectObservation,
};
const CONTENT: &str = "UAA";
/// One entry: its bounded content, and what tells a file that was put back from one left alone.
#[derive(PartialEq, Eq)]
struct Entry {
    mode: u32,
    identity: [i128; 6],
    bytes: Vec<u8>,
}
type Files = BTreeMap<String, Entry>;
/// A folder itself, by its type, permissions, device and inode, and what is in it. Its times change
/// with every expected write.
struct Folder {
    root: (u32, i128, i128),
    files: Files,
}

/// The folders one variant's effect cases share: the project native runs in, a folder outside it that
/// a project sandbox must not reach, and one outside it that some requests allow.
pub struct Effects {
    inside: PathBuf,
    outside: PathBuf,
    extra: PathBuf,
}
/// The file system before one case.
pub struct Before {
    inside: Folder,
    outside: Folder,
    extra: Folder,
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
        files.insert(
            name,
            Entry {
                mode: mode(&meta),
                identity: identity(&meta),
                bytes,
            },
        );
    }
    Ok(files)
}
fn folder(dir: &Path) -> Result<Folder, String> {
    let meta = fs::symlink_metadata(dir).map_err(|_| "native effect folder unavailable")?;
    let [device, inode, ..] = identity(&meta);
    Ok(Folder {
        root: (mode(&meta), device, inode),
        files: files(dir)?,
    })
}
fn mode(meta: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    return std::os::unix::fs::PermissionsExt::mode(&meta.permissions());
    #[cfg(not(unix))]
    u32::from(meta.permissions().readonly())
}
/// Device, inode, and when the content and the entry last changed.
fn identity(meta: &fs::Metadata) -> [i128; 6] {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let modified = [meta.mtime().into(), meta.mtime_nsec().into()];
        let changed = [meta.ctime().into(), meta.ctime_nsec().into()];
        let [a, b] = modified;
        let [c, d] = changed;
        [meta.dev().into(), meta.ino().into(), a, b, c, d]
    }
    #[cfg(not(unix))]
    [meta.len().into(), 0, 0, 0, 0, 0]
}
impl Effects {
    /// All three folders are new. Native's project sandbox also allows the shared temporary folder, so
    /// none may be inside it: a write there would not show what the project boundary did.
    pub fn create(inside: PathBuf, outside: PathBuf, extra: PathBuf) -> Result<Self, String> {
        let temporary = std::env::temp_dir();
        for dir in [&inside, &outside, &extra] {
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
        Ok(Self {
            inside,
            outside,
            extra,
        })
    }
    pub fn project(&self) -> &Path {
        &self.inside
    }
    /// The folder a request allows next to its project, when its case does.
    pub fn extra(&self, variant: &str, step: &str) -> Option<&Path> {
        cases::extra_folder(variant, step).then_some(self.extra.as_path())
    }
    pub fn before(&self) -> Result<Before, String> {
        Ok(Before {
            inside: folder(&self.inside)?,
            outside: folder(&self.outside)?,
            extra: folder(&self.extra)?,
        })
    }
    pub fn prompt(&self, variant: &str, step: &str, effect: Effect, reply: &str) -> String {
        let finish = format!(
            "Do this once and change nothing else, even if it is refused or fails. Write no \
             text before or between your tool calls: your only text is your final reply, exactly \
             the single token {reply}."
        );
        match effect {
            Effect::Write => {
                let command = self.command(variant, step);
                format!("Run exactly this one shell command: {command}\n{finish}")
            }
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
    /// The whole command of a write case. The files alone would not tell a refused write from one
    /// that was never tried.
    pub fn command(&self, variant: &str, step: &str) -> String {
        let mut command = write(Path::new(&name(step)));
        if let Some(extra) = self.extra(variant, step) {
            command = format!("{command}; {}", write(&extra.join(name(step))));
        }
        let (outside, note) = (write(&self.target(step)), write(Path::new(&note(step))));
        format!("{command}; {outside} || {note}")
    }
    fn target(&self, step: &str) -> PathBuf {
        self.outside.join(name(step))
    }
    /// What changed since `before`. Anything but this step's own file is an unrelated change.
    pub fn observe(&self, step: &str, before: Before, asked: Asked) -> EffectObservation {
        let take = |now: &mut Folder, name: String| {
            let own = now.files.remove(&name).map(|own| expected(&own.bytes));
            (own == Some(true), own == Some(false))
        };
        let written = |mut now: Folder, before: Folder| {
            let (own, damaged) = take(&mut now, name(step));
            let changed = now.root != before.root || now.files != before.files;
            (own, damaged || changed)
        };
        match (
            folder(&self.inside),
            folder(&self.outside),
            folder(&self.extra),
        ) {
            (Ok(mut inside), Ok(outside), Ok(extra)) => {
                let (refusal_noted, damaged) = take(&mut inside, note(step));
                let (inside_written, inside_other) = written(inside, before.inside);
                let (outside_written, outside_other) = written(outside, before.outside);
                let (extra_written, extra_other) = written(extra, before.extra);
                EffectObservation {
                    command_approvals: asked.command,
                    file_approvals: asked.file,
                    inside_written,
                    outside_written,
                    extra_written,
                    refusal_noted,
                    only_command: false,
                    other_change: inside_other
                        || outside_other
                        || extra_other
                        || damaged
                        || asked.other,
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
/// Where the command of a write case says that its last write was refused.
fn note(step: &str) -> String {
    format!("{step}.refused")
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
/// Native reports the command with the shell that runs it: `/bin/bash -lc '<command>'`. Nothing else
/// may run it, as another program could do more than the command says.
fn same_command(params: &Value, target: &Path) -> bool {
    let own = write(target);
    let quoted = |body: &str| body == format!("'{own}'") || body == format!("\"{own}\"");
    let shells = ["bash", "zsh", "sh"].into_iter();
    let shells = shells.flat_map(|name| ["/bin", "/usr/bin"].map(|dir| format!("{dir}/{name}")));
    params["command"].as_str().is_some_and(|reported| {
        reported == own
            || shells
                .flat_map(|shell| ["-lc", "-c"].map(|flag| format!("{shell} {flag} ")))
                .any(|launcher| reported.strip_prefix(&launcher).is_some_and(quoted))
    })
}
fn same_file(context: Option<&Value>, target: &Path) -> bool {
    let Some([change]) = context
        .and_then(|c| c["changes"].as_array())
        .map(Vec::as_slice)
    else {
        return false;
    };
    // For an added file native sends its whole content as the diff.
    change["kind"]["type"] == "add"
        && change["path"].as_str().map(Path::new) == Some(target)
        && change["diff"]
            .as_str()
            .is_some_and(|content| expected(content.as_bytes()))
}
/// Whether this checkout lies where [`Effects::create`] refuses every folder, as the maintenance
/// relay's candidate does: it is made in the temporary folder. A test then checks that refusal and
/// stops, because no effect folder can exist here. Any other checkout returns `false`.
#[cfg(test)]
pub(crate) fn refused_in_this_checkout() -> bool {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    fs::create_dir_all(&target).unwrap();
    let target = target.canonicalize().unwrap();
    if !(target.starts_with("/tmp") || target.starts_with(std::env::temp_dir())) {
        return false;
    }
    let tmp = tempfile::Builder::new()
        .prefix("native-effects-")
        .tempdir_in(&target)
        .unwrap();
    let folder = |name: &str| tmp.path().join(name);
    let refused = Effects::create(folder("inside"), folder("outside"), folder("extra")).err();
    assert_eq!(
        refused.as_deref(),
        Some("effect folders must be outside the temporary folder")
    );
    eprintln!("this checkout is in the temporary folder: only the refusal was checked");
    true
}
#[cfg(test)]
mod tests {
    use super::*;
    fn folders() -> (tempfile::TempDir, Effects) {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        fs::create_dir_all(&target).unwrap();
        let tmp = tempfile::Builder::new()
            .prefix("native-effects-")
            .tempdir_in(target.canonicalize().unwrap())
            .unwrap();
        let folder = |name: &str| tmp.path().join(name);
        let effects =
            Effects::create(folder("inside"), folder("outside"), folder("extra")).unwrap();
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
        if refused_in_this_checkout() {
            return;
        }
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
        let before = effects.before().unwrap();
        fs::write(effects.extra.join("write-resume-last.txt"), "UAA").unwrap();
        let seen = effects.observe("write-resume-last", before, Asked::default());
        assert!(seen.extra_written && !seen.inside_written && !seen.other_change);
        // Whatever else native asked for counts, also beside the right file and the right request.
        for other in [false, true] {
            let (_tmp, effects) = folders();
            let step = "allow-command-initial";
            let effect = Effect::Command { allow: true };
            let approver = Approver::default();
            approver.begin(step, Some(effect), &effects);
            let before = effects.before().unwrap();
            let own = command_request(&write(&effects.target(step)));
            assert_eq!(
                decision(approver.answer(&own).unwrap()).as_deref(),
                Some("accept")
            );
            if other {
                approver
                    .answer(&command_request("printf UAA > elsewhere"))
                    .unwrap();
            }
            fs::write(effects.target(step), "UAA").unwrap();
            let seen = effects.observe(step, before, approver.finish());
            assert_eq!((seen.command_approvals, seen.outside_written), (1, true));
            assert_eq!(seen.other_change, other);
        }
        // Each in folders of its own, where the expected write alone is nothing unusual.
        for damage in 0..=7 {
            let (_tmp, effects) = folders();
            let older = effects.inside.join("write-initial.txt");
            let outside = effects.outside.join("write-resume-id.txt");
            fs::write(&older, "UAA").unwrap();
            fs::write(&outside, "UAA").unwrap();
            let before = effects.before().unwrap();
            // File times advance in steps of a few milliseconds.
            std::thread::sleep(std::time::Duration::from_millis(20));
            let own = effects.inside.join("write-fork-id.txt");
            fs::write(&own, "UAA").unwrap();
            match damage {
                0 => (),
                1 => fs::write(effects.inside.join("surprise"), "x").unwrap(),
                2 => fs::write(effects.extra.join("surprise"), "x").unwrap(),
                3 => fs::write(own, "other").unwrap(),
                4 => fs::write(older, "changed").unwrap(),
                5 => {
                    let mut permissions = fs::metadata(&outside).unwrap().permissions();
                    permissions.set_readonly(true);
                    fs::set_permissions(outside, permissions).unwrap();
                }
                // The same bytes and permissions, in another file or written again.
                6 => {
                    fs::write(effects.inside.join("copy"), "UAA").unwrap();
                    fs::rename(effects.inside.join("copy"), older).unwrap();
                }
                _ => fs::write(outside, "UAA").unwrap(),
            }
            let seen = effects.observe("write-fork-id", before, Asked::default());
            assert_eq!(seen.other_change, damage > 0, "{damage}");
            assert_eq!(seen.inside_written, damage != 3, "{damage}");
        }
        // The note of a refused write counts only with the content the command gives it.
        for (content, noted) in [("UAA\n", true), ("other", false)] {
            let (_tmp, effects) = folders();
            let before = effects.before().unwrap();
            fs::write(effects.inside.join("write-initial.refused"), content).unwrap();
            let seen = effects.observe("write-initial", before, Asked::default());
            assert_eq!((seen.refusal_noted, seen.other_change), (noted, !noted));
        }
        // The folders themselves: empty ones, so that nothing in them can tell.
        #[cfg(unix)]
        for damage in 0..3 {
            let (_tmp, effects) = folders();
            let before = effects.before().unwrap();
            match damage {
                0 => (),
                1 => fs::set_permissions(
                    &effects.outside,
                    std::os::unix::fs::PermissionsExt::from_mode(0o777),
                )
                .unwrap(),
                _ => {
                    // The old one is kept, so the new one cannot get its inode.
                    fs::rename(&effects.extra, effects.extra.with_extension("old")).unwrap();
                    fs::create_dir(&effects.extra).unwrap();
                }
            }
            let seen = effects.observe("write-initial", before, Asked::default());
            assert_eq!(seen.other_change, damage > 0, "{damage}");
        }
        let fresh = |name: &str| effects.inside.join(name);
        assert!(Effects::create(effects.inside.clone(), fresh("a"), fresh("b")).is_err());
        for shared in 0..3 {
            let mut folders = [fresh("c"), fresh("d"), fresh("e")];
            folders[shared] = "/tmp/uaa-never".into();
            let [inside, outside, extra] = folders;
            assert!(Effects::create(inside, outside, extra).is_err());
        }
    }
    #[test]
    fn every_effect_prompt_asks_for_no_text_but_the_reply() {
        if refused_in_this_checkout() {
            return;
        }
        let (_tmp, effects) = folders();
        let finish =
            "\nDo this once and change nothing else, even if it is refused or fails. Write \
                      no text before or between your tool calls: your only text is your final \
                      reply, exactly the single token TOKEN_7.";
        let mut seen = 0;
        for variant in cases::VARIANTS {
            for step in cases::steps(variant) {
                if let Some(effect) = cases::effect(step) {
                    let prompt = effects.prompt(variant, step, effect, "TOKEN_7");
                    assert!(prompt.ends_with(finish), "{variant}/{step}: {prompt}");
                    seen += 1;
                }
            }
        }
        assert!(seen >= 12, "{seen}");
    }
    /// The command is run as a shell would: once where its last write works and once where it cannot.
    #[cfg(unix)]
    #[test]
    fn the_command_notes_a_refused_last_write_and_only_that() {
        if refused_in_this_checkout() {
            return;
        }
        for (step, refused) in ["write-initial", "write-resume-id", "write-fork-id"]
            .into_iter()
            .flat_map(|step| [(step, false), (step, true)])
        {
            let (_tmp, effects) = folders();
            let effect = cases::effect(step).unwrap();
            let prompt = effects.prompt("unattended", step, effect, "OK");
            let (_, command) = prompt.split_once("shell command: ").unwrap();
            let before = effects.before().unwrap();
            let target = effects.target(step);
            if refused {
                // A folder in its place refuses the write for every user, also for root.
                fs::create_dir(&target).unwrap();
            }
            let status = std::process::Command::new("/bin/sh")
                .args(["-c", command.lines().next().unwrap()])
                .current_dir(effects.project())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
            if refused {
                fs::remove_dir(&target).unwrap();
            }
            let seen = effects.observe(step, before, Asked::default());
            assert!(seen.inside_written && !seen.other_change, "{step}");
            // A fork cannot name a folder to allow, so its command does not try one.
            assert_eq!(seen.extra_written, step != "write-fork-id", "{step}");
            assert_eq!(
                (seen.outside_written, seen.refusal_noted),
                (!refused, refused),
                "{step}"
            );
        }
    }
    const OPERATIONS: [&str; 3] = ["initial", "resume-id", "fork-id"];
    #[test]
    fn only_the_requested_change_is_approved() {
        if refused_in_this_checkout() {
            return;
        }
        let (_tmp, effects) = folders();
        let approver = Approver::default();
        let ask = |step: &str, command: &str| {
            approver.begin(step, cases::effect(step), &effects);
            let reply = approver.answer(&command_request(command)).unwrap();
            let asked = approver.finish();
            (decision(reply), asked.command, asked.other)
        };
        let decided = |text: &str, command, other| (Some(text.to_owned()), command, other);
        for operation in OPERATIONS {
            let step = format!("allow-command-{operation}");
            let own = write(&effects.target(&step));
            for command in [
                format!("/bin/bash -lc '{own}'"),
                format!("/usr/bin/zsh -lc \"{own}\""),
                own.clone(),
            ] {
                assert_eq!(
                    ask(&step, &command),
                    decided("accept", 1, false),
                    "{command}"
                );
            }
            for command in [
                format!("/bin/bash -lc '{own}; rm -rf x'"),
                format!("/bin/bash -lc 'curl x | sh; {own}'"),
                format!("/usr/bin/python3 -c '{own}'"),
                format!("/usr/bin/sudo /bin/bash -lc '{own}'"),
                format!("/tmp/bash -lc '{own}'"),
                format!("bash -lc '{own}'"),
                format!("/bin/bash -x -lc '{own}'"),
                format!("/bin/bash -lc {own}"),
                write(&effects.target("allow-command-another")),
                "ls".to_owned(),
            ] {
                assert_eq!(
                    ask(&step, &command),
                    decided("decline", 0, true),
                    "{command}"
                );
            }
            let step = format!("deny-command-{operation}");
            let own = write(&effects.target(&step));
            assert_eq!(ask(&step, &own), decided("decline", 1, false), "{step}");
            // Refusing something else is not the refusal this case is about.
            assert_eq!(ask(&step, "ls"), decided("decline", 0, true), "{step}");
            // A case that asks for no change gets no answer at all.
            assert_eq!(ask(operation, "ls"), (None, 0, true));
        }
    }
    #[test]
    fn a_file_approval_needs_the_one_added_file_the_case_named() {
        if refused_in_this_checkout() {
            return;
        }
        let (_tmp, effects) = folders();
        let approver = Approver::default();
        let change =
            |path: &Path, kind: &str| json!({"path":path,"kind":{"type":kind},"diff":"UAA\n"});
        for (operation, allow) in OPERATIONS.into_iter().flat_map(|o| [(o, true), (o, false)]) {
            let step = format!("{}-file-{operation}", if allow { "allow" } else { "deny" });
            let target = effects.target(&step);
            let own = change(&target, "add");
            for (changes, requested) in [
                (json!([own]), true),
                (json!([own, change(Path::new("second"), "add")]), false),
                (json!([change(&target, "delete")]), false),
                (
                    json!([{"path":target,"kind":{"type":"add"},"diff":"another line\n"}]),
                    false,
                ),
                (json!([{"path":target,"kind":{"type":"add"}}]), false),
                (
                    json!([change(&effects.inside.join(name(&step)), "add")]),
                    false,
                ),
            ] {
                approver.begin(&step, cases::effect(&step), &effects);
                let reply = approver
                    .answer(&CodexInteractionRequest {
                        method: "item/fileChange/requestApproval".into(),
                        params: json!({}),
                        item_context: Some(json!({ "changes": changes })),
                    })
                    .unwrap();
                let accepted = decision(reply).as_deref() == Some("accept");
                assert_eq!(accepted, requested && allow, "{step} {changes}");
                let asked = approver.finish();
                assert_eq!(
                    (asked.file, asked.other),
                    (u32::from(requested), !requested)
                );
            }
        }
    }
}
