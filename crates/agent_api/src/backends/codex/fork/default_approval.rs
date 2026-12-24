//! The approval policy of a new interactive session for which nobody names one.
//!
//! Codex takes it from whether the project is trusted: `untrusted`, which asks before most commands, or
//! `on-request`. This backend marks every project as untrusted while the project switch is off, which is
//! about settings and not about approvals. So it undoes that one effect, and only that one.
use super::super::launch_settings::trust_root;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

const ON_REQUEST: &str = "on-request";

/// `on-request` when Codex would use it without this backend's own mark. `None` sends nothing, so that
/// Codex's stricter rule stays. That is also the answer whenever something cannot be read for certain.
pub(super) fn default_approval(config: &Value, requirements: &Value, cwd: &Path) -> Option<Value> {
    // The project's own policy is not in here, because its settings are off.
    if !config["config"]["approval_policy"].is_null() {
        return None;
    }
    match &requirements["requirements"]["allowedApprovalPolicies"] {
        Value::Null => {}
        Value::Array(allowed) if allowed.iter().any(|policy| policy == ON_REQUEST) => {}
        _ => return None,
    }
    let marks = marks(config["layers"].as_array()?)?;
    (!is_distrusted(&marks, cwd)).then(|| ON_REQUEST.into())
}

/// The trust that the user, the computer or its administrator gave to folders. This backend's marks come
/// with the command line, and a project cannot vouch for itself.
fn marks(layers: &[Value]) -> Option<Vec<(&str, &str)>> {
    let mut marks = Vec::new();
    for layer in layers {
        if matches!(layer["name"]["type"].as_str()?, "sessionFlags" | "project") {
            continue;
        }
        let projects = match &layer["config"]["projects"] {
            Value::Null => continue,
            projects => projects.as_object()?,
        };
        for (folder, project) in projects {
            match &project["trust_level"] {
                Value::Null => {}
                level => marks.push((folder.as_str(), level.as_str()?)),
            }
        }
    }
    Some(marks)
}

/// Codex looks at the working folder first, and at the repository's root only when that has no mark. It
/// overlooks some spellings of a folder. Here "untrusted" counts in every spelling, and "trusted" only in
/// those Codex knows, so this never trusts more than Codex does.
fn is_distrusted(marks: &[(&str, &str)], cwd: &Path) -> bool {
    let real = |folder: &Path| fs::canonicalize(folder).ok();
    let given = trust_root(cwd);
    let root = real(cwd).and_then(|cwd| trust_root(&cwd)).or(given.clone());
    for (folder, other) in [(Some(cwd.to_path_buf()), None), (root, given)] {
        let names: Vec<PathBuf> = [folder.as_deref().and_then(real), folder, other]
            .into_iter()
            .flatten()
            .collect();
        let named = |mark: &str| {
            let mark = Path::new(mark);
            names.iter().any(|name| name == mark)
                || real(mark).is_some_and(|it| names.contains(&it))
        };
        if marks
            .iter()
            .any(|(mark, level)| *level != "trusted" && named(mark))
        {
            return true;
        }
        let exact = |mark: &str| names.iter().any(|name| name.as_os_str() == mark);
        if marks
            .iter()
            .any(|(mark, level)| *level == "trusted" && exact(mark))
        {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    type Marks<'a> = &'a [(&'a Path, &'a str)];

    fn layer(kind: &str, marks: Marks) -> Value {
        let marks = marks.iter().map(|(folder, level)| {
            let folder = folder.display().to_string();
            (folder, json!({ "trust_level": level }))
        });
        let projects: serde_json::Map<_, _> = marks.collect();
        json!({"name": {"type": kind}, "config": {"projects": projects}})
    }
    fn asks_itself(layers: Vec<Value>, cwd: &Path) -> bool {
        let config = json!({"config": {}, "layers": layers});
        default_approval(&config, &json!({"requirements": null}), cwd).is_none()
    }

    /// Each answer is what Codex 0.156.1 did with the same folders and marks, seen on Linux.
    #[test]
    fn a_folder_the_user_marked_is_read_as_codex_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let (main, tree) = (base.join("main"), base.join("tree"));
        let (sub, tree_sub) = (main.join("a/b"), tree.join("a"));
        let git = main.join(".git/worktrees/tree");
        for folder in [&sub, &tree_sub, &git] {
            fs::create_dir_all(folder).unwrap();
        }
        fs::write(git.join("commondir"), "../..\n").unwrap();
        let link = format!("gitdir: {}\n", git.display());
        fs::write(tree.join(".git"), link).unwrap();
        let module = main.join("module");
        let module_sub = module.join("x");
        fs::create_dir_all(&module_sub).unwrap();
        fs::create_dir_all(main.join(".git/modules/module")).unwrap();
        fs::write(module.join(".git"), "gitdir: ../.git/modules/module\n").unwrap();

        let (yes, no) = ("trusted", "untrusted");
        let cases: &[(&str, &Path, Marks, bool)] = &[
            ("nothing", &sub, &[], false),
            ("the folder", &sub, &[(&sub, no)], true),
            ("a folder between", &sub, &[(&main.join("a"), no)], false),
            ("the root", &sub, &[(&main, no)], true),
            ("a folder above", &sub, &[(&base, no)], false),
            ("folder over root", &sub, &[(&sub, yes), (&main, no)], false),
            ("folder over root", &sub, &[(&sub, no), (&main, yes)], true),
            ("the worktree", &tree, &[(&tree, no)], true),
            ("a worktree's root", &tree_sub, &[(&tree, no)], false),
            ("the main checkout", &tree, &[(&main, no)], true),
            ("the main checkout", &tree_sub, &[(&main, no)], true),
            ("tree over main", &tree, &[(&tree, yes), (&main, no)], false),
            ("a submodule", &module, &[(&module, no)], true),
            ("a submodule's root", &module_sub, &[(&module, no)], false),
            ("around a submodule", &module_sub, &[(&main, no)], false),
        ];
        for (what, cwd, marks, expected) in cases {
            let found = asks_itself(vec![layer("user", marks)], cwd);
            assert_eq!(found, *expected, "{what}: {marks:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn another_name_for_a_folder_never_makes_it_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let (main, link) = (base.join("main"), base.join("link"));
        let sub = main.join("a");
        fs::create_dir_all(main.join(".git")).unwrap();
        fs::create_dir_all(&sub).unwrap();
        std::os::unix::fs::symlink(&main, &link).unwrap();
        let (yes, no) = ("trusted", "untrusted");
        for cwd in [&sub, &link.join("a")] {
            for root in [&main, &link, &main.join("a/..")] {
                assert!(asks_itself(vec![layer("user", &[(root, no)])], cwd));
                let both = layer("user", &[(&main, yes), (&link, yes), (root, no)]);
                assert!(asks_itself(vec![both], cwd), "{cwd:?} {root:?}");
            }
        }
        // Codex does not look for this name, so the root decides.
        let marks = layer("user", &[(&link.join("a"), yes), (&main, no)]);
        assert!(asks_itself(vec![marks], &sub));
    }

    #[test]
    fn only_marks_of_others_count_and_nothing_unclear_is_taken_for_trust() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = fs::canonicalize(dir.path()).unwrap();
        let no: Marks = &[(&cwd, "untrusted")];
        for (kind, expected) in [
            ("sessionFlags", false),
            ("project", false),
            ("user", true),
            ("system", true),
            ("mdm", true),
            ("something new", true),
        ] {
            assert_eq!(asks_itself(vec![layer(kind, no)], &cwd), expected, "{kind}");
        }
        assert!(asks_itself(vec![layer("user", &[(&cwd, "new")])], &cwd));
        for layers in [
            json!(null),
            json!({}),
            json!([{}]),
            json!([{"name": {"type": "user"}, "config": {"projects": []}}]),
            json!([{"name": {"type": "user"}, "config": {"projects": {"/x": {"trust_level": 1}}}}]),
        ] {
            let config = json!({"config": {}, "layers": layers});
            let found = default_approval(&config, &json!({"requirements": null}), &cwd);
            assert_eq!(found, None, "{layers}");
        }
    }

    #[test]
    fn a_policy_from_elsewhere_and_the_administrator_come_first() {
        let cwd = Path::new("/");
        let answer = |policy: Value, allowed: Value| {
            let config = json!({"config": {"approval_policy": policy}, "layers": []});
            let requirements = json!({"requirements": {"allowedApprovalPolicies": allowed}});
            default_approval(&config, &requirements, cwd)
        };
        let sent = Some(json!("on-request"));
        assert_eq!(answer(json!(null), json!(null)), sent);
        assert_eq!(answer(json!(null), json!(["never", "on-request"])), sent);
        for (policy, allowed) in [
            (json!("untrusted"), json!(null)),
            (json!({"granular": {}}), json!(null)),
            (json!(null), json!(["untrusted", "never"])),
            (json!(null), json!([])),
            (json!(null), json!("on-request")),
        ] {
            assert_eq!(
                answer(policy.clone(), allowed.clone()),
                None,
                "{policy} {allowed}"
            );
        }
    }
}
