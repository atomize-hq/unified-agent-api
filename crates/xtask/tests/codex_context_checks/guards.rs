//! What may not change or be loaded around a live case: its project, its home and the program itself.
use xtask::depth_evidence::native::context::guard::{
    runtime::{self_contained, with_reviewed_host, CODE_MODE_HOST},
    *,
};

#[test]
fn project_metadata_detects_mutation_without_reading_contents_or_following_links() {
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path().join("work");
    std::fs::create_dir(&work).unwrap();
    std::fs::write(work.join("fixture"), "nonsecret source-owned fixture").unwrap();
    let guard = ProjectGuard::inspect(&work).unwrap();
    assert!(guard.unchanged());
    std::fs::write(tmp.path().join("auth.json"), "sk-do-not-inspect").unwrap();
    assert!(guard.unchanged());
    std::fs::write(work.join("fixture"), "changed fixture").unwrap();
    assert!(!guard.unchanged());
    let guard = ProjectGuard::inspect(&work).unwrap();
    std::fs::rename(work.join("fixture"), work.join("renamed")).unwrap();
    assert!(!guard.unchanged());
    #[cfg(unix)]
    {
        let guard = ProjectGuard::inspect(&work).unwrap();
        std::os::unix::fs::symlink(tmp.path(), work.join("escape")).unwrap();
        assert!(!guard.unchanged());
        assert!(ProjectGuard::inspect(&work).is_err());
    }
}

#[test]
fn a_script_a_linked_program_and_a_truncated_file_are_not_self_contained() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("script");
    std::fs::write(&script, "#!/bin/sh\nexec codex \"$@\"\n").unwrap();
    assert!(!self_contained(&script));
    assert!(!self_contained(&dir.path().join("missing")));
    #[cfg(target_os = "linux")]
    {
        let linked = std::env::current_exe().unwrap();
        assert!(!self_contained(&linked));
        let cut = dir.path().join("cut");
        std::fs::write(&cut, &std::fs::read(linked).unwrap()[..80]).unwrap();
        assert!(!self_contained(&cut));
    }
}
/// A header with one loadable segment, with or without an added DT_NEEDED entry.
fn program(needed: bool) -> Vec<u8> {
    let mut bytes = vec![0u8; 64 + 2 * 56 + 32];
    bytes[..6].copy_from_slice(b"\x7fELF\x02\x01");
    bytes[32..40].copy_from_slice(&64u64.to_le_bytes());
    bytes[54..56].copy_from_slice(&56u16.to_le_bytes());
    bytes[56..58].copy_from_slice(&2u16.to_le_bytes());
    bytes[64] = 1;
    bytes[120] = 2;
    bytes[128..136].copy_from_slice(&176u64.to_le_bytes());
    bytes[152..160].copy_from_slice(&32u64.to_le_bytes());
    bytes[176] = u8::from(needed);
    bytes
}
#[test]
fn a_program_without_interpreter_or_libraries_is_self_contained() {
    let dir = tempfile::tempdir().unwrap();
    for (needed, expected) in [(false, true), (true, false)] {
        let path = dir.path().join(format!("program-{needed}"));
        std::fs::write(&path, program(needed)).unwrap();
        assert_eq!(self_contained(&path), expected);
    }
}
/// Native runs a code-mode model's tools in the host beside it, so a turn is covered only with the
/// reviewed host there.
#[test]
fn a_program_is_complete_only_with_the_reviewed_code_mode_host_beside_it() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let codex = dir.path().join("codex");
    let host = dir.path().join(CODE_MODE_HOST);
    std::fs::write(&codex, program(false)).unwrap();
    let reviewed = hex::encode(Sha256::digest(program(false)));
    assert!(!with_reviewed_host(&codex, &reviewed), "no host");
    std::fs::write(&host, program(false)).unwrap();
    assert!(with_reviewed_host(&codex, &reviewed));
    assert!(!with_reviewed_host(&codex, &"0".repeat(64)), "another host");
    std::fs::write(&host, program(true)).unwrap();
    let linked = hex::encode(Sha256::digest(program(true)));
    assert!(!with_reviewed_host(&codex, &linked), "a linked host");
    std::fs::write(&host, program(false)).unwrap();
    std::fs::write(&codex, program(true)).unwrap();
    assert!(!with_reviewed_host(&codex, &reviewed), "a linked program");
}

/// Codex takes instructions, tools or settings from each of these places. Every one is tried alone,
/// in folders that are not above one another, so no other rule can refuse it.
#[test]
fn nothing_codex_could_load_from_its_home_its_project_or_the_users_folders_may_be_there() {
    const ANYWHERE: [&str; 3] = ["AGENTS.md", "AGENTS.override.md", ".agents"];
    let tmp = tempfile::tempdir_in("/var/tmp").unwrap();
    let folder = |name: &str| {
        let path = tmp.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    };
    let (home, work) = (folder("codex/home"), folder("projects/work"));
    let users = ["HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME"].map(|key| (key, folder(key)));
    let env = (users.iter())
        .map(|(key, path)| (key.into(), path.as_os_str().into()))
        .collect();
    let absent = tmp.path().join("absent-system");
    let inspect = |home: &_| LocalGuard::inspect_with_system(home, &work, &env, &absent).map(drop);
    let mut places: Vec<_> = (ANYWHERE.into_iter().chain([".codex"]))
        .flat_map(|name| {
            let above = ["projects", "codex"].map(|parent| tmp.path().join(parent).join(name));
            above.into_iter().chain([work.join(name)])
        })
        .collect();
    let own = [
        "hooks",
        "plugins",
        "mcp.json",
        "cloud-config-bundle-cache.json",
    ];
    places.extend(ANYWHERE.into_iter().chain(own).map(|name| home.join(name)));
    for (_, root) in &users {
        let names = ANYWHERE.into_iter().chain(["codex", ".codex"]);
        places.extend(names.map(|name| root.join(name)));
    }
    assert_eq!(inspect(&home), Ok(()));
    for place in &places {
        for directory in [false, true] {
            if directory {
                std::fs::create_dir(place).unwrap();
            } else {
                std::fs::write(place, "sk-never-kept").unwrap();
            }
            assert_eq!(inspect(&home), Err(Refusal::ForeignLoader), "{place:?}");
            if directory {
                std::fs::remove_dir(place).unwrap();
            } else {
                std::fs::remove_file(place).unwrap();
            }
        }
    }
    assert_eq!(inspect(&home), Ok(()));
    // The usual home of Codex is its own when the attempt uses exactly that one.
    let usual = folder("HOME/.codex");
    assert_eq!(inspect(&usual), Ok(()));
    assert_eq!(inspect(&home), Err(Refusal::ForeignLoader));
}

/// Native unpacks its own skills into its home. Their names and contents are pinned, all of them.
#[test]
fn only_the_pinned_skills_of_native_itself_may_be_in_its_home() {
    const FACTS: &str =
        include_str!("../../../../cli_manifests/codex/reports/0.156.1/pilot-runtime-context.json");
    let facts: serde_json::Value = serde_json::from_str(FACTS).unwrap();
    let pinned: Vec<_> = (facts["after_config_reads"].as_array().unwrap().iter())
        .filter_map(|row| row["path"].as_str()?.strip_prefix("home/"))
        .filter(|path| path.starts_with("skills/"))
        .collect();
    assert!(!pinned.is_empty());
    let inspect = |files: &[&str]| {
        let tmp = tempfile::tempdir_in("/var/tmp").unwrap();
        let (home, work) = (tmp.path().join("home"), tmp.path().join("work"));
        for dir in [&home, &work] {
            std::fs::create_dir(dir).unwrap();
        }
        for file in files {
            let path = home.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "sk-never-kept").unwrap();
        }
        let env = [("HOME".into(), tmp.path().as_os_str().into())].into();
        let absent = tmp.path().join("absent-system");
        LocalGuard::inspect_with_system(&home, &work, &env, &absent).map(drop)
    };
    assert_eq!(inspect(&[]), Ok(()));
    for files in [&["skills/foreign/SKILL.md"][..], &pinned[..1], &pinned] {
        assert_eq!(inspect(files), Err(Refusal::ForeignLoader), "{files:?}");
    }
}

/// With the right content for every name that is there, only the missing one can tell.
#[test]
fn a_partial_set_of_pinned_skills_is_not_the_whole_set() {
    use sha2::{Digest, Sha256};
    let content = |name: &str| format!("the pinned content of {name}");
    let names = ["first/SKILL.md", "first/scripts/run.py", "second/SKILL.md"];
    let digest = |text: String| hex::encode(Sha256::digest(text));
    let expected = (names
        .iter()
        .map(|name| (name.to_string(), digest(content(name)))))
    .collect();
    let inspect = |files: &[(&str, String)]| {
        let root = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = root.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        assets::exactly(root.path(), &expected)
    };
    let all: Vec<_> = names.map(|name| (name, content(name))).into();
    assert_eq!(inspect(&all), Ok(()));
    assert_eq!(inspect(&[]), Err(Refusal::ForeignLoader));
    for left_out in 0..all.len() {
        let mut partial = all.clone();
        partial.remove(left_out);
        assert_eq!(inspect(&partial), Err(Refusal::ForeignLoader), "{left_out}");
        let mut changed = all.clone();
        changed[left_out].1.push('!');
        assert_eq!(inspect(&changed), Err(Refusal::ForeignLoader), "{left_out}");
    }
    let more = [all, vec![("second/more.md", content("more"))]].concat();
    assert_eq!(inspect(&more), Err(Refusal::ForeignLoader));
}
