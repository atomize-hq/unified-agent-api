//! Runs a producer command with bounded output, and each named test alone.
use super::*;

fn capture(c: &mut Command, limit: u64) -> Result<(bool, String), String> {
    let mut child = c
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut bytes = vec![];
    child
        .stdout
        .take()
        .unwrap()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        let _ = child.kill();
        let _ = child.wait();
        return Err("producer output bounds exceeded".into());
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    Ok((
        status.success(),
        String::from_utf8(bytes).map_err(|e| e.to_string())?,
    ))
}
pub(in crate::depth_ci) fn required(c: &mut Command, limit: u64) -> Result<String, String> {
    let (ok, raw) = capture(c, limit)?;
    if !ok {
        return Err("isolated producer command failed".into());
    }
    Ok(raw)
}
/// Run each named test alone and record its own outcome. A process exit never stands for a case. A
/// test that was cut off or whose output is unrecognized is `Aborted`, and the last value says so;
/// the tests around it keep their outcomes.
pub(in crate::depth_ci) fn execute(
    env: &BuildEnv,
    executable: &Path,
    names: &[String],
    exact_population: bool,
    stopped: impl Fn() -> bool,
) -> Result<(Cases, String, bool), String> {
    let listed = required(
        env.command(executable)
            .args(["--list", "--format", "terse"]),
        1048576,
    )?;
    let listed: BTreeSet<_> = listed
        .lines()
        .filter_map(|s| s.strip_suffix(": test"))
        .collect();
    let expected: BTreeSet<_> = names.iter().map(String::as_str).collect();
    if !expected.is_subset(&listed) || (exact_population && listed != expected) {
        return Err("unrecognized test executable population".into());
    }
    let digest = identity(executable)?;
    let requested: Vec<_> = names
        .iter()
        .map(|name| CaseIdentity {
            name: name.clone(),
            executable_sha256: digest.clone(),
        })
        .collect();
    let mut raw = String::new();
    let mut executed = vec![];
    let mut recognized = true;
    for case in &requested {
        if stopped() {
            break;
        }
        let ran = capture(
            env.command(executable).args([
                "--exact",
                &case.name,
                "--format",
                "pretty",
                "--color",
                "never",
                "--test-threads",
                "1",
            ]),
            1048576,
        );
        let (success, output) = ran.unwrap_or_default();
        let whole = output.matches("test result:").count() == 1;
        recognized &= whole;
        let outcome = if !whole {
            CaseOutcome::Aborted
        } else if success
            && output.contains(&format!("test {} ... ok", case.name))
            && output.contains(&format!(
                "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; {} filtered out",
                listed.len() - 1
            ))
        {
            CaseOutcome::Passed
        } else if !success
            && output.contains(&format!("test {} ... FAILED", case.name))
            && output.contains(&format!(
                "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; {} filtered out",
                listed.len() - 1
            ))
        {
            CaseOutcome::Failed
        } else if output.contains("1 ignored;") {
            CaseOutcome::Ignored
        } else if output.contains("running 0 tests") {
            CaseOutcome::Skipped
        } else {
            CaseOutcome::Aborted
        };
        raw.push_str(&format!("=== {} ===\n{}", case.name, output));
        executed.push(CaseResult {
            case: case.clone(),
            outcome,
        });
    }
    let raw_output = reference("", raw.as_bytes());
    Ok((
        Cases {
            requested,
            executed,
            raw_output,
        },
        raw,
        recognized,
    ))
}
