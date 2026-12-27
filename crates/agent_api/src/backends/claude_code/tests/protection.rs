use std::path::Path;

use serde_json::{json, Value};

use super::*;

#[test]
fn a_rule_keeps_its_folder_when_it_moves_to_another_file() {
    let home = Some(Path::new("/home/me/.claude"));
    for (rule, moved) in [
        ("Read(/keys/**)", "Read(//home/me/.claude/keys/**)"),
        ("Edit(/a)", "Edit(//home/me/.claude/a)"),
        ("Read(//etc/x)", "Read(//etc/x)"),
        ("Read(~/x)", "Read(~/x)"),
        ("Read(./x)", "Read(./x)"),
        ("Bash(/bin/x)", "Bash(/bin/x)"),
        ("WebFetch", "WebFetch"),
    ] {
        assert_eq!(from_anywhere(rule, home), moved);
    }
    assert_eq!(from_anywhere("Read(/x)", None), "Read(/x)");
}

/// Every form of a folder in the user's settings has to be found, or commands could write there.
#[test]
fn read_only_closes_each_folder_that_was_open() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    for name in [
        "work",
        "added",
        "tilde",
        "old",
        "deep/er",
        "beside",
        "config/own",
        "config/below",
        "real",
        "rule",
        "main/.git/worktrees/w",
        "temp/claude-1000",
        "temp/other",
    ] {
        fs::create_dir_all(home.join(name)).unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(home.join("real"), home.join("link")).unwrap();
    let path = |name: &str| home.join(name).display().to_string();
    // The working folder is a linked worktree of another repository.
    let link = format!("gitdir: {}\n", path("main/.git/worktrees/w"));
    fs::write(home.join("work/.git"), link).unwrap();
    fs::write(home.join("main/.git/worktrees/w/commondir"), "../..\n").unwrap();
    let answer = json!({"sources": [
        {"source": "userSettings", "settings": {
            "permissions": {"additionalDirectories": ["~/tilde", format!("/{}", path("old"))],
                "allow": [format!("Edit(/{}/**)", path("rule")), "Edit(/below/*)", "Edit", "Bash(x)"]},
            "sandbox": {"filesystem": {"allowWrite": [
                format!("{}/**", path("deep/er")), "own", path("link"), path("not-there")]}},
        }},
        {"source": "projectSettings", "settings": {
            "permissions": {"additionalDirectories": ["../beside"]}}},
    ]});
    let client = claude_code::ClaudeClient::builder()
        .env("HOME", path(""))
        .env("CLAUDE_CONFIG_DIR", path("config"))
        .env("TMPDIR", path("temp"))
        .build();
    let (work, added) = (home.join("work"), [home.join("added")]);
    let run = Run {
        protection: Protection::default(),
        external_sandbox: false,
        launch: &LaunchSettings::default(),
        working_dir: Some(&work),
        add_dirs: &added,
    };
    let closed = open_folders(&run, &answer, &client);
    let mut names = vec![
        "work",
        "added",
        "tilde",
        "old",
        "deep/er",
        "config/own",
        "config/below",
        "rule",
        "main/.git",
        "main/.git/worktrees/w",
        "temp/claude-1000",
    ];
    if cfg!(unix) {
        names.extend(["link", "real"]);
    }
    for name in names {
        let same = |folder: &String| Path::new(folder) == home.join(name);
        assert!(closed.iter().any(same), "{name} is not in {closed:?}");
    }
    let beside = |folder: &String| fs::canonicalize(folder).unwrap() == home.join("beside");
    assert!(closed.iter().any(beside), "{closed:?}");
    assert!(!closed.contains(&path("not-there")));
    assert!(!closed.contains(&path("temp/other")));
}

/// Without this a run would go on with the administrator's settings only, and the user's rules.
#[test]
fn managed_settings_that_were_left_out_or_changed_are_noticed() {
    let files = RunFiles::new(None).unwrap();
    let wanted = managed(SafetyLevel::ReadOnly, false, &files);
    let answer =
        |settings: &Value| json!({"sources": [{"source": "policySettings", "settings": settings}]});
    let found = |settings: &Value| {
        let answer = answer(settings);
        holds(&wanted, source(&answer, "policySettings").unwrap())
    };
    let mut more = wanted.clone();
    more["allowManagedHooksOnly"] = json!(true);
    assert!(found(&wanted) && found(&more));
    // Those of an administrator who wants the same are still not ours: they say nothing about this run.
    let other_files = RunFiles::new(None).unwrap();
    assert!(!found(&managed(SafetyLevel::ReadOnly, false, &other_files)));
    for name in wanted.as_object().unwrap().keys() {
        let mut other = wanted.clone();
        other[name].take();
        assert!(!found(&other), "{name}");
    }
    for name in sandbox().as_object().unwrap().keys() {
        let mut other = wanted.clone();
        other["sandbox"][name].take();
        assert!(!found(&other), "{name}");
    }
}

#[test]
fn a_user_without_hooks_gets_none_from_here() {
    let user = json!({"disableAllHooks": true, "hooks": {"SessionStart": [{"hooks": []}]}});
    let answer = json!({"sources": [{"source": "userSettings", "settings": user}]});
    assert!(ordinary_hooks(&answer).is_empty());
}
