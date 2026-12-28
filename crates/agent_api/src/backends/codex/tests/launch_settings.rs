use super::*;
use crate::backends::run_options::{EXT_EFFORT_V1, EXT_PROJECT_SETTINGS_V1, EXT_SAFETY_LEVEL_V1};
use serde_json::json;

fn request<const N: usize>(extensions: [(&str, Value); N]) -> AgentWrapperRunRequest {
    AgentWrapperRunRequest {
        extensions: extensions
            .map(|(key, value)| (key.to_string(), value))
            .into(),
        ..Default::default()
    }
}

fn policy<const N: usize>(
    extensions: [(&str, Value); N],
    host_allows: bool,
) -> Result<CodexExecPolicy, String> {
    let request = request(extensions);
    let policy = super::super::validate_and_extract_exec_policy(&request).and_then(|mut policy| {
        apply_safety_level(&request, &mut policy, host_allows)?;
        Ok(policy)
    });
    match policy {
        Ok(policy) => Ok(policy),
        Err(AgentWrapperError::InvalidRequest { message }) => Err(message),
        Err(other) => panic!("{other:?}"),
    }
}

#[test]
fn a_safety_level_sets_the_sandbox() {
    for (level, sandbox) in [
        ("read_only", CodexSandboxMode::ReadOnly),
        ("workspace_write", CodexSandboxMode::WorkspaceWrite),
        ("full_access", CodexSandboxMode::DangerFullAccess),
    ] {
        let policy = policy([(EXT_SAFETY_LEVEL_V1, json!(level))], true).unwrap();
        assert_eq!(policy.sandbox_mode, sandbox);
        let has_sandbox = sandbox != CodexSandboxMode::DangerFullAccess;
        assert_eq!(policy.enforce_sandbox, has_sandbox);
    }
    let without = policy([], false).unwrap();
    assert_eq!(without.sandbox_mode, CodexSandboxMode::WorkspaceWrite);
    assert!(!without.enforce_sandbox);
}

/// `codex exec` has nobody to ask, so a request that wants questions is refused, whatever else it says.
#[test]
fn a_run_that_would_ask_somebody_is_refused() {
    use super::super::policy::{EXT_CODEX_APPROVAL_POLICY, EXT_NON_INTERACTIVE};
    let others = [
        (EXT_EFFORT_V1, json!("low")),
        (EXT_SAFETY_LEVEL_V1, json!("read_only")),
        (EXT_CODEX_SANDBOX_MODE, json!("read-only")),
    ];
    let with = |key: &'static str, value: Value| {
        let others = others.clone();
        others.map(|other| policy([other, (key, value.clone())], true))
    };
    let granular =
        json!({"granular": {"sandbox_approval": true, "rules": true, "mcp_elicitations": true}});
    for value in ["untrusted", "on-failure", "on-request", "secret"].map(|word| json!(word)) {
        for read in with(EXT_CODEX_APPROVAL_POLICY, value) {
            let said = read.unwrap_err();
            assert!(said.contains(EXT_CODEX_APPROVAL_POLICY) && said.contains("must be \"never\""));
            assert!(!said.contains("secret"), "{said}");
        }
    }
    for value in [granular, json!(3), json!(null)] {
        for read in with(EXT_CODEX_APPROVAL_POLICY, value) {
            assert!(read.unwrap_err().contains("must be \"never\""));
        }
    }
    for read in with(EXT_NON_INTERACTIVE, json!(false)) {
        assert!(read.unwrap_err().contains("must be true"));
    }
    for (key, value) in [
        (EXT_CODEX_APPROVAL_POLICY, json!("never")),
        (EXT_NON_INTERACTIVE, json!(true)),
    ] {
        assert!(with(key, value).iter().all(Result::is_ok));
    }
}

#[test]
fn full_access_needs_the_host_whichever_option_asks_for_it() {
    for (key, value) in [
        (EXT_SAFETY_LEVEL_V1, "full_access"),
        (EXT_CODEX_SANDBOX_MODE, "danger-full-access"),
    ] {
        let said = policy([(key, json!(value))], false).unwrap_err();
        let wanted = format!("{key}={value} needs the host's permission for full access");
        assert_eq!(said, wanted);
        let policy = policy([(key, json!(value))], true).unwrap();
        assert_eq!(policy.sandbox_mode, CodexSandboxMode::DangerFullAccess);
    }
}

#[test]
fn a_safety_level_and_an_option_that_decides_the_same_conflict() {
    let level = || (EXT_SAFETY_LEVEL_V1, json!("read_only"));
    for (key, value) in [
        (EXT_CODEX_SANDBOX_MODE, json!("read-only")),
        (EXT_EXTERNAL_SANDBOX_V1, json!(true)),
        (EXT_EXTERNAL_SANDBOX_V1, json!(false)),
    ] {
        let said = policy([level(), (key, value)], true).unwrap_err();
        assert_eq!(
            said,
            format!("{EXT_SAFETY_LEVEL_V1} must not be combined with {key}")
        );
    }
}

#[test]
fn bad_values_are_refused_and_not_repeated() {
    let long = "x".repeat(33);
    for (key, values) in [
        (
            EXT_EFFORT_V1,
            vec![
                json!(""),
                json!("secret value"),
                json!("a\"b"),
                json!(long),
                json!(3),
            ],
        ),
        (
            EXT_SAFETY_LEVEL_V1,
            vec![json!("secret"), json!("read-only"), json!(true)],
        ),
        (
            EXT_PROJECT_SETTINGS_V1,
            vec![json!("secret"), json!(1), json!(null)],
        ),
    ] {
        for value in values {
            let request = request([(key, value.clone())]);
            let read = run_options::safety_level(&request).map(drop);
            let read = read.and_then(|()| LaunchSettings::requested(&request).map(drop));
            match read {
                Err(AgentWrapperError::InvalidRequest { message }) => {
                    assert!(message.starts_with(&format!("{key} must be ")), "{message}");
                    assert!(!message.contains("secret"), "{message}");
                }
                other => panic!("{key} {value}: {other:?}"),
            }
        }
    }
    let effort = |word| LaunchSettings::requested(&request([(EXT_EFFORT_V1, json!(word))]));
    assert_eq!(
        effort("a-New_1").unwrap().effort.as_deref(),
        Some("a-New_1")
    );
}

fn folders(settings: &LaunchSettings, from: &Path) -> BTreeMap<PathBuf, String> {
    let overrides = settings.overrides(from);
    let folders = overrides["projects"].as_object().unwrap().iter();
    let level = |value: &Value| value["trust_level"].as_str().unwrap().to_string();
    folders
        .map(|(name, value)| (name.into(), level(value)))
        .collect()
}

fn all(level: &str, folders: &[&Path]) -> BTreeMap<PathBuf, String> {
    folders
        .iter()
        .map(|folder| (folder.to_path_buf(), level.to_string()))
        .collect()
}

const OFF: fn() -> LaunchSettings = LaunchSettings::default;
fn on() -> LaunchSettings {
    LaunchSettings {
        trust_project: true,
        ..Default::default()
    }
}

#[test]
fn the_switch_covers_every_folder_that_could_decide() {
    let temp = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(temp.path()).unwrap();
    let (repo, middle, sub) = (top.join("repo"), top.join("repo/a"), top.join("repo/a/b"));
    fs::create_dir_all(&sub).unwrap();
    // No repository: the folder is its own project.
    assert_eq!(folders(&on(), &sub), all("trusted", &[&sub]));
    fs::create_dir(repo.join(".git")).unwrap();
    assert_eq!(
        folders(&on(), &sub),
        all("trusted", &[&sub, &middle, &repo])
    );
    // Off covers the folders above too: a user's own root markers can lie there.
    let above: Vec<_> = sub.ancestors().collect();
    assert_eq!(folders(&OFF(), &sub), all("untrusted", &above));
}

#[test]
fn a_worktree_brings_the_main_checkout_with_it() {
    let temp = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(temp.path()).unwrap();
    let (main, tree) = (top.join("main"), top.join("trees/one"));
    let git_dir = main.join(".git/worktrees/one");
    fs::create_dir_all(&git_dir).unwrap();
    fs::create_dir_all(&tree).unwrap();
    fs::write(git_dir.join("commondir"), "../..\n").unwrap();
    for link in [
        git_dir.display().to_string(),
        "../../main/.git/worktrees/one".into(),
    ] {
        fs::write(tree.join(".git"), format!("gitdir: {link}\n")).unwrap();
        assert_eq!(folders(&on(), &tree), all("trusted", &[&tree, &main]));
        assert_eq!(folders(&OFF(), &tree)[&main], "untrusted");
    }
    // A submodule has such a file too, but belongs to no other checkout.
    fs::remove_file(git_dir.join("commondir")).unwrap();
    assert_eq!(folders(&on(), &tree), all("trusted", &[&tree]));
}

#[cfg(unix)]
#[test]
fn a_linked_folder_is_covered_under_both_names() {
    let temp = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(temp.path()).unwrap();
    let (real, link) = (top.join("real"), top.join("link"));
    fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert_eq!(folders(&on(), &link), all("trusted", &[&link, &real]));
}

#[test]
fn each_name_is_passed_once_and_the_callers_stay_as_they_are() {
    let asked = json!({"notify": ["a"], "mcp_servers": {"a.b": {"command": "x"}}});
    let request = request([("backend.codex.config.v1", asked.clone())]);
    let settings = LaunchSettings::requested(&request).unwrap();
    let mut given = settings.overrides(Path::new("/"));
    assert!(given.remove("projects").is_some());
    assert_eq!(serde_json::to_value(given).unwrap(), asked);
}
