//! The script that starts the CLI and records it, and which processes belong to a scenario.
use std::{fs, path::Path, process::Command};

use super::{Place, Unknown};

/// Whether `command` names `folder` itself or something in it. Scenarios run at the same time, and
/// `fork` must not take what `fork-lineage` started for its own.
pub(super) fn names(command: &str, folder: &str) -> bool {
    let goes_on = |next: char| next.is_alphanumeric() || next == '-' || next == '_';
    let mut after = command.match_indices(folder);
    after.any(|(at, _)| !command[at + folder.len()..].starts_with(goes_on))
}

pub(super) fn signal(name: &str, pid: &str) {
    if !pid.is_empty() {
        let _ = Command::new("kill").args([name, pid]).status();
    }
}

/// `exec` keeps the process id, so stopping the launcher stops the real CLI.
pub(super) fn write_launcher(
    place: &Place,
    binary: &Path,
    unknown: Option<&Unknown>,
) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let path = |path: &Path| quoted(&path.display().to_string());
    let log = path(&place.log);
    let add = unknown.map_or(String::new(), |unknown| {
        let changes = unknown.changes.iter().map(|(from, to)| {
            format!(
                "from={}; to={}; copy=${{copy/\"$from\"/$to}}\n",
                quoted(from),
                quoted(to)
            )
        });
        format!(
            " | while IFS= read -r line; do\n\
             printf '%s\\n' \"$line\"\n\
             if [[ ! -e {log}/added && $line == *{}* ]]; then\n\
             copy=$line\n{}\
             printf '%s\\n' \"$copy\" | /usr/bin/tee {log}/added\n\
             fi\ndone",
            quoted(unknown.after),
            changes.collect::<String>()
        )
    });
    let script = format!(
        "#!/bin/bash\n\
         {{ printf '%s' \"$$\"; printf ' %q' \"$@\"; echo; }} >> {log}/launches\n\
         exec {} \"$@\" > >(/usr/bin/tee {log}/output.\"$$\"{add})\n",
        path(binary)
    );
    fs::write(&place.launcher, script)?;
    fs::set_permissions(&place.launcher, fs::Permissions::from_mode(0o755))
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scenario_owns_only_what_names_its_own_folder() {
        let own = [
            "/r/fork",
            "cli -C /r/fork/work",
            "cat '/r/fork'",
            "x /r/fork-early/a /r/fork/b",
        ];
        let other = [
            "cli -C /r/fork-early/work",
            "/r/fork2",
            "/r/fork_x",
            "/r/for",
        ];
        assert!(own.iter().all(|command| names(command, "/r/fork")));
        assert!(!other.iter().any(|command| names(command, "/r/fork")));
    }
}
