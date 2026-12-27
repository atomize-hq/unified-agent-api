use std::path::Path;

use serde_json::{json, Value};

use super::*;

#[cfg(unix)]
#[test]
fn worktree_creation_hook_uses_the_blocking_exit_code() {
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", NO_COPIES])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}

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
    let (work, added) = (home.join("work"), vec![home.join("added")]);
    let run = Run {
        protection: Protection::default(),
        external_sandbox: false,
        launch: &LaunchSettings::default(),
        working_dir: Some(&work),
        add_dirs: added,
    };
    let closed = open_folders(&run, &answer, &client).names();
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
    let beside = |folder: &String| {
        fs::canonicalize(folder).is_ok_and(|folder| folder == home.join("beside"))
    };
    // Claude Code makes these during the run.
    assert!(closed.contains(&path(".npm/_logs")));
    assert!(closed.iter().any(beside), "{closed:?}");
    assert!(!closed.contains(&path("not-there")));
    assert!(!closed.contains(&path("temp/other")));
}

/// Those that Claude Code cannot close together. A repository in the working folder is always there and no reason.
#[cfg(target_os = "linux")]
#[test]
fn read_only_works_with_folders_apart_only() {
    let place = tempfile::tempdir().unwrap();
    let place = place.path().canonicalize().unwrap();
    for name in ["work/.git", "work/src", "worker", "temp"] {
        fs::create_dir_all(place.join(name)).unwrap();
    }
    std::os::unix::fs::symlink(place.join("work/src"), place.join("link")).unwrap();
    let work = place.join("work");
    let dirs = ["work/src", "link", "worker", "", "work"].map(|name| place.join(name));
    let apart = folders::apart(dirs.to_vec(), Some(&work));
    assert_eq!(apart, [place.join("worker"), place.join("work")]);

    let conflict = |home: &str, temp: &str, rule: &str| {
        let client = claude_code::ClaudeClient::builder()
            .env("HOME", place.join(home).display().to_string())
            .env("TMPDIR", place.join("temp").display().to_string())
            .build();
        let run = Run {
            protection: Protection::default(),
            external_sandbox: false,
            launch: &LaunchSettings::default(),
            working_dir: Some(&work),
            add_dirs: vec![place.join("worker")],
        };
        let rule = format!("Edit(/{}/**)", place.join(rule).display());
        let answer = json!({"sources": [
            {"source": "userSettings", "settings": {"permissions": {"allow": [rule]}}}]});
        let open = open_folders(&run, &answer, &client);
        open.conflict(run.working_dir, &place.join(temp)).is_some()
    };
    assert!(!conflict("worker", "temp", "worker"));
    assert!(!conflict("worker", "temp", "work"));
    assert!(!conflict("worker", "temp", "work/not-there"));
    for (home, temp, rule) in [
        ("work", "temp", "worker"),
        ("worker", "work/temp", "worker"),
        ("worker", "temp", "work/src"),
        ("worker", "temp", "link"),
        ("worker", "temp", ""),
    ] {
        assert!(conflict(home, temp, rule), "{home} {temp} {rule}");
    }
}

/// Every folder Claude Code can keep notes in, by each of its names.
#[cfg(unix)]
#[test]
fn no_level_lets_the_model_write_notes_for_later_sessions() {
    let place = tempfile::tempdir().unwrap();
    let place = place.path().canonicalize().unwrap();
    fs::create_dir(place.join("real")).unwrap();
    std::os::unix::fs::symlink(place.join("real"), place.join("config")).unwrap();
    let path = |name: &str| place.join(name).display().to_string();
    let client = claude_code::ClaudeClient::builder()
        .env("HOME", path("home"))
        .env("CLAUDE_CONFIG_DIR", path("config"))
        .env("CLAUDE_COWORK_MEMORY_PATH_OVERRIDE", path("outer"))
        .env("CLAUDE_CODE_REMOTE_MEMORY_DIR", "")
        .build();
    let named = |source: &str, folder: &str| json!({"source": source, "settings": {"autoMemoryDirectory": folder}});
    let answer = json!({"sources": [
        named("userSettings", "~/notes"),
        named("projectSettings", "not/absolute"),
        named("flagSettings", &path("x/../flag/")),
        named("policySettings", &path("config/policy")),
        json!({"source": "localSettings", "settings": {"env": {
            "CLAUDE_COWORK_MEMORY_PATH_OVERRIDE": path("cowork"), "CLAUDE_CODE_REMOTE_MEMORY_DIR": path("remote")}}}),
    ]});
    let expected = [
        "config/projects",
        "real/projects",
        "config/agent-memory",
        "real/agent-memory",
        "remote/projects",
        "remote/agent-memory",
        "home/notes",
        "flag",
        "config/policy",
        "real/policy",
        "cowork",
        "outer",
    ];
    let expected = expected.map(|name| format!("Edit(/{}/**)", path(name)));
    assert_eq!(memory_folders(&answer, &client), expected);
}

/// Without this a run would go on with the administrator's settings only, and the user's rules.
#[test]
fn managed_settings_that_were_left_out_or_changed_are_noticed() {
    let files = RunFiles::new(None, None).unwrap();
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
    let other_files = RunFiles::new(None, None).unwrap();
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

/// 2.1.352 filters launcher-managed hooks and disableAllHooks rather than applying them.
/// Every setting needed by the level must survive that filtering.
#[test]
fn read_only_managed_settings_survive_the_recorded_cli_filter() {
    let recording = include_str!("../../../../tests/fixtures/claude-managed-hooks-2.1.352.jsonl");
    let answer = recording
        .lines()
        .find_map(|line| {
            let value: Value = serde_json::from_str(line).unwrap();
            (value["type"] == "control_response").then(|| value["response"]["response"].clone())
        })
        .unwrap();
    let files = RunFiles::new(None, None).unwrap();
    for approval_hooks in [false, true] {
        let mut wanted = managed(SafetyLevel::ReadOnly, approval_hooks, &files);
        // The marker in the recorded request; an actual run uses its own temporary folder.
        *wanted["permissions"]["deny"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap() = json!("Edit(//run-specific-probe/**)");
        let found = source(&answer, "policySettings").unwrap();
        assert!(
            holds(&wanted, found),
            "requested {wanted}, retained {found}"
        );
    }
}
