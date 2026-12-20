use super::*;
fn fixture() -> (
    Observation,
    Expectations,
    Vec<CaseIdentity>,
    Vec<CaseResult>,
    Vec<FileRef>,
) {
    let case = CaseIdentity {
        name: "native/context-test".into(),
        executable_sha256: "a".repeat(64),
    };
    let source = FileRef {
        path: "approved/context-source.json".into(),
        sha256: "b".repeat(64),
    };
    let bindings = Fact::ALL
        .into_iter()
        .map(|fact| Binding {
            fact,
            source: source.clone(),
            corroboration: case.clone(),
        })
        .collect::<Vec<_>>();
    let launch = Launch {
        route: Route::InitialExec,
        spawned: false,
        binary_matches: true,
        cwd_matches: true,
        home_matches: true,
        environment_known: true,
    };
    let c = CaseContext {
        case: case.clone(),
        route: Route::InitialExec,
        local_before: true,
        local_after: true,
        launches: vec![
            launch.clone(),
            Launch {
                spawned: true,
                ..launch
            },
        ],
        config: None,
        thread_settings: None,
        turn_accepted: None,
        project_unchanged: None,
        authentication: None,
        self_contained: true,
        turn: None,
        bindings: bindings.clone(),
        missing: vec![],
        derived_defaults: vec![],
        diagnostics_valid: true,
    };
    let expected = Expectations {
        cases: vec![ExpectedCase {
            case: case.clone(),
            route: c.route,
            programs: vec![c.route],
            config: None,
            thread_settings: None,
            turn_accepted: None,
            project_unchanged: None,
            authentication: None,
            turn: None,
            bindings,
            derived_defaults: vec![],
        }],
    };
    (
        Observation {
            schema_version: 1,
            complete: true,
            cases: vec![c],
        },
        expected,
        vec![case.clone()],
        vec![CaseResult {
            case,
            outcome: CaseOutcome::Passed,
        }],
        vec![source],
    )
}
#[test]
fn context_requires_exact_cases_bound_facts_and_not_a_complete_flag() {
    let (obs, e, cases, results, inputs) = fixture();
    assert!(obs
        .validate(&e, &cases, &results, &inputs, &"f".repeat(64))
        .is_ok());
    for attack in 0..10 {
        let mut c = obs.clone();
        match attack {
            0 => c.cases[0].bindings.pop().map(|_| ()).unwrap(),
            1 => c.cases[0].local_after = false,
            2 => c.cases[0].launches[0].environment_known = false,
            3 => c.cases[0].route = Route::AppServer,
            4 => c.cases.push(c.cases[0].clone()),
            5 => c.cases[0].launches.reverse(),
            6 => c.cases[0].bindings[0].source.sha256 = "0".repeat(64),
            7 => c.cases[0].diagnostics_valid = false,
            8 => c.cases[0].bindings[0].corroboration.name = "other".into(),
            _ => c.schema_version = 2,
        };
        assert!(
            c.validate(&e, &cases, &results, &inputs, &"f".repeat(64))
                .is_err(),
            "attack {attack}"
        );
    }
    assert!(obs
        .validate(&e, &cases, &[], &inputs, &"f".repeat(64))
        .is_err());
    let mut failed = results;
    failed[0].outcome = CaseOutcome::Failed;
    assert!(obs
        .validate(&e, &cases, &failed, &inputs, &"f".repeat(64))
        .is_ok()); // A failed assertion does not erase directly observed context.
}
#[test]
fn named_defaults_require_correspondence_absence_precedence_and_native_case() {
    let (mut obs, mut e, cases, results, inputs) = fixture();
    let d = DerivedDefault {
        id: DefaultId::ToolRegistryErrorOnCollisions,
        value: false,
        source: inputs[0].clone(),
        upstream_commit: "b412ff32c417f855c2b2d1581b77058eed87c84b".into(),
        binary_sha256: "f".repeat(64),
        overrides_absent: true,
        precedence_established: true,
        corroboration: cases[0].clone(),
    };
    e.cases[0].derived_defaults.push(d.clone());
    obs.cases[0].derived_defaults.push(d);
    assert!(obs
        .validate(&e, &cases, &results, &inputs, &"f".repeat(64))
        .is_ok());
    for attack in 0..5 {
        let mut c = obs.clone();
        let mut expected = e.clone();
        let d = &mut c.cases[0].derived_defaults[0];
        match attack {
            0 => d.overrides_absent = false,
            1 => d.precedence_established = false,
            2 => d.binary_sha256 = "e".repeat(64),
            3 => d.upstream_commit = "0".repeat(40),
            _ => d.corroboration.name = "not-executed".into(),
        };
        // Even a source-owned matching expected claim cannot waive these fixed predicates.
        expected.cases[0].derived_defaults = c.cases[0].derived_defaults.clone();
        assert!(c
            .validate(&expected, &cases, &results, &inputs, &"f".repeat(64))
            .is_err());
    }
}
#[test]
fn malformed_context_errors_withhold_secret_values() {
    for raw in [
        br#"{"schema_version":"sk-sentinel"}"#.as_slice(),
        br#"{"schema_version":1,"complete":true,"cases":[],"secret":"sk-sentinel"}"#,
    ] {
        let err = Observation::parse(raw).unwrap_err();
        assert!(!err.contains("sentinel"));
    }
}
#[test]
#[cfg(target_os = "linux")]
fn local_guard_preserves_auth_and_rejects_aliases_loaders_and_nonsecret_drift() {
    use std::{collections::BTreeMap, ffi::OsString, fs};
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let home = tmp.path().join("home");
    let work = tmp.path().join("work");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&work).unwrap();
    fs::write(home.join("auth.json"), "sk-never-read-or-hashed").unwrap();
    fs::write(home.join("config.toml"), "model = 'gpt-5'\n").unwrap();
    let env: BTreeMap<OsString, OsString> =
        BTreeMap::from([("HOME".into(), tmp.path().as_os_str().into())]);
    let g = guard::LocalGuard::inspect_with_system(
        &home,
        &work,
        &env,
        &tmp.path().join("absent-system"),
    )
    .unwrap();
    fs::write(home.join("auth.json"), "refreshed-auth-native-owned").unwrap();
    assert!(g.recheck(&env).is_ok());
    fs::write(home.join("config.toml"), "model_provider = 'openai'\n").unwrap();
    assert_eq!(g.recheck(&env), Err(guard::Refusal::InputDrift));
    fs::write(home.join("config.toml"), "model='sk-secret-config'\n").unwrap();
    assert_eq!(
        guard::LocalGuard::inspect_with_system(
            &home,
            &work,
            &env,
            &tmp.path().join("absent-system")
        )
        .unwrap_err(),
        guard::Refusal::Config
    );
    fs::write(home.join("config.toml"), "").unwrap();
    fs::write(work.join("AGENTS.md"), "foreign instruction sk-secret").unwrap();
    assert_eq!(
        guard::LocalGuard::inspect_with_system(
            &home,
            &work,
            &env,
            &tmp.path().join("absent-system")
        )
        .unwrap_err(),
        guard::Refusal::ForeignLoader
    );
    fs::remove_file(work.join("AGENTS.md")).unwrap();
    assert!(guard::role(&work.join(".")).is_err());
    assert!(guard::role(&work.join("../work")).is_err());
    assert!(guard::LocalGuard::inspect(&home, &home, &env).is_err());
    #[cfg(unix)]
    {
        let alias = tmp.path().join("alias");
        std::os::unix::fs::symlink(&work, &alias).unwrap();
        assert!(guard::role(&alias).is_err());
    }
    assert_eq!(
        fs::read_to_string(home.join("auth.json")).unwrap(),
        "refreshed-auth-native-owned"
    );
}

#[test]
fn nullable_members_are_required_and_explicit_null_is_preserved() {
    let (obs, _, _, _, _) = fixture();
    let valid = serde_json::to_value(&obs).unwrap();
    assert!(Observation::parse(&serde_json::to_vec(&valid).unwrap()).is_ok());
    let mut omitted = valid.clone();
    omitted["cases"][0]
        .as_object_mut()
        .unwrap()
        .remove("config");
    assert!(Observation::parse(&serde_json::to_vec(&omitted).unwrap()).is_err());
    // The parent journal decoder must reject omission too, before normalization.
    assert!(serde_json::from_value::<CaseContext>(omitted["cases"][0].clone()).is_err());
    let config = serde_json::json!({
        "model_gpt5":true,"provider_openai":true,"approval":null,"sandbox":null,
        "origins_present":false,"layers_complete":false,"requirements_empty":true
    });
    assert!(serde_json::from_value::<Config>(config.clone()).is_ok());
    for member in ["approval", "sandbox"] {
        let mut omitted = config.clone();
        omitted.as_object_mut().unwrap().remove(member);
        assert!(serde_json::from_value::<Config>(omitted).is_err());
    }
}
#[test]
#[cfg(target_os = "linux")]
fn local_guard_binds_effectful_environment_values_and_presence_without_secrets() {
    use std::{collections::BTreeMap, ffi::OsString, fs};
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let home = tmp.path().join("home");
    let work = tmp.path().join("work");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&work).unwrap();
    let env: BTreeMap<OsString, OsString> = BTreeMap::from([
        ("HOME".into(), tmp.path().as_os_str().into()),
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("TMPDIR".into(), "/tmp".into()),
        ("OPENAI_API_KEY".into(), "sk-must-not-retain".into()),
        ("TERM".into(), "xterm".into()),
    ]);
    let g = guard::LocalGuard::inspect_with_system(
        &home,
        &work,
        &env,
        &tmp.path().join("absent-system"),
    )
    .unwrap();
    for (key, value) in [
        ("HOME", "/tmp"),
        ("PATH", "/usr/bin"),
        ("TMPDIR", "/var/tmp"),
    ] {
        let mut changed = env.clone();
        changed.insert(key.into(), value.into());
        assert_eq!(
            g.recheck(&changed),
            Err(guard::Refusal::InputDrift),
            "{key}"
        );
        changed.remove(std::ffi::OsStr::new(key));
        assert_eq!(
            g.recheck(&changed),
            Err(guard::Refusal::InputDrift),
            "removed {key}"
        );
    }
    let mut refresh = env.clone();
    refresh.insert("OPENAI_API_KEY".into(), "sk-new-secret".into());
    refresh.insert("TERM".into(), "other-reviewed-terminal".into());
    assert!(g.recheck(&refresh).is_ok());
    let retained = format!("{g:?}");
    assert!(!retained.contains("must-not-retain"));
    assert!(!retained.contains("xterm"));
    refresh.remove(std::ffi::OsStr::new("OPENAI_API_KEY"));
    assert_eq!(g.recheck(&refresh), Err(guard::Refusal::InputDrift));
}

#[test]
fn partial_child_context_is_content_bound_and_all_nullable_members_are_required() {
    let (obs, expected, cases, results, inputs) = fixture();
    for field in ["thread_settings", "turn_accepted", "project_unchanged"] {
        let mut omitted = serde_json::to_value(&obs).unwrap();
        omitted["cases"][0].as_object_mut().unwrap().remove(field);
        assert!(Observation::parse(&serde_json::to_vec(&omitted).unwrap()).is_err());
        let mut changed = obs.clone();
        if field == "turn_accepted" {
            changed.cases[0].turn_accepted = Some(true);
        } else if field == "project_unchanged" {
            changed.cases[0].project_unchanged = Some(true);
        } else {
            continue;
        }
        assert!(changed
            .validate(&expected, &cases, &results, &inputs, &"f".repeat(64))
            .is_err());
    }
}
#[test]
fn an_empty_system_directory_loads_nothing_and_any_entry_refuses() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = |name: &str| {
        let path = tmp.path().canonicalize().unwrap().join(name);
        std::fs::create_dir(&path).unwrap();
        path
    };
    let (home, work, system) = (dir("home"), dir("work"), dir("system"));
    let env = std::collections::BTreeMap::new();
    let inspect = || guard::LocalGuard::inspect_with_system(&home, &work, &env, &system);
    let guard = inspect().unwrap();
    std::fs::write(system.join("requirements.toml"), "").unwrap();
    assert_eq!(inspect(), Err(guard::Refusal::ForeignLoader));
    assert!(guard.recheck(&env).is_err());
    std::fs::remove_dir_all(&system).unwrap();
    std::fs::write(&system, "").unwrap();
    assert_eq!(inspect(), Err(guard::Refusal::ForeignLoader));
}
#[test]
fn settings_delivered_from_the_cloud_refuse_the_next_check() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let (home, work) = (root.join("home"), root.join("work"));
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(&work).unwrap();
    let env = std::collections::BTreeMap::new();
    let system = root.join("system");
    let guard = guard::LocalGuard::inspect_with_system(&home, &work, &env, &system).unwrap();
    assert!(guard.recheck(&env).is_ok());
    std::fs::write(home.join("cloud-config-bundle-cache.json"), "{}").unwrap();
    assert_eq!(guard.recheck(&env), Err(guard::Refusal::ForeignLoader));
}
#[test]
fn an_attempt_without_live_cases_has_no_context_to_approve() {
    let nothing = Observation {
        schema_version: 1,
        complete: true,
        cases: vec![],
    };
    let expected = Expectations { cases: vec![] };
    assert!(nothing
        .validate(&expected, &[], &[], &[], &"f".repeat(64))
        .is_err());
}

/// A stopped attempt shows its failure when every case it reached was observed as approved. It need
/// not have reached the case that corroborates a fact, and it never counts as complete.
#[test]
fn a_stopped_attempt_shows_only_a_failure_it_observed() {
    let (mut obs, mut e, mut cases, mut results, inputs) = fixture();
    let unreached = CaseIdentity {
        name: "native/never-reached".into(),
        ..cases[0].clone()
    };
    cases.push(unreached.clone());
    e.cases.push(ExpectedCase {
        case: unreached.clone(),
        ..e.cases[0].clone()
    });
    e.cases[0].bindings[0].corroboration = unreached.clone();
    obs.cases[0].bindings = e.cases[0].bindings.clone();
    obs.complete = false;
    let binary = "f".repeat(64);
    let shows = |obs: &Observation, results: &[CaseResult]| {
        assert!(obs.validate(&e, &cases, results, &inputs, &binary).is_err());
        obs.counterexample(&e, &cases, results, &inputs, &binary)
            .is_ok()
    };
    assert!(!shows(&obs, &results), "nothing failed");
    results[0].outcome = CaseOutcome::Failed;
    assert!(shows(&obs, &results));
    for attack in 0..5 {
        let (mut obs, mut results) = (obs.clone(), results.clone());
        match attack {
            0 => obs.cases.clear(),
            1 => obs.cases.push(obs.cases[0].clone()),
            2 => obs.cases[0].local_after = false,
            3 => obs.cases[0].missing.push(Fact::EffectiveTurn),
            // A second case was reached, and nothing says in which context.
            _ => results.push(CaseResult {
                case: unreached.clone(),
                outcome: CaseOutcome::Passed,
            }),
        }
        assert!(!shows(&obs, &results), "attack {attack}");
    }
}

/// The reviewed home asks for settings no request does. Under any other home a matching turn would
/// not show whose settings were used.
#[test]
#[cfg(target_os = "linux")]
fn only_the_reviewed_home_is_used_for_a_live_attempt() {
    use std::{collections::BTreeMap, ffi::OsString, fs};
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let (home, work) = (tmp.path().join("home"), tmp.path().join("work"));
    fs::create_dir(&home).unwrap();
    fs::create_dir(&work).unwrap();
    let env: BTreeMap<OsString, OsString> =
        BTreeMap::from([("HOME".into(), tmp.path().as_os_str().into())]);
    let reviewed = |config: Option<&str>, login: bool| {
        let _ = fs::remove_file(home.join("config.toml"));
        let _ = fs::remove_file(home.join("auth.json"));
        if let Some(config) = config {
            fs::write(home.join("config.toml"), config).unwrap();
        }
        if login {
            fs::write(home.join("auth.json"), "never read").unwrap();
        }
        let absent = tmp.path().join("absent-system");
        guard::LocalGuard::inspect_with_system(&home, &work, &env, &absent)
            .and_then(|guard| guard.reviewed())
    };
    assert_eq!(reviewed(Some(expected::HOME_CONFIG), true), Ok(()));
    assert!(reviewed(Some(expected::HOME_CONFIG), false).is_err());
    assert!(reviewed(None, true).is_err());
    for (from, to) in [
        ("read-only", "workspace-write"),
        ("on-request", "never"),
        ("sandbox_mode = \"read-only\"\n", ""),
        ("\"file\"", "\"keyring\""),
    ] {
        assert_eq!(expected::HOME_CONFIG.matches(from).count(), 1, "{from}");
        let changed = expected::HOME_CONFIG.replace(from, to);
        assert!(reviewed(Some(&changed), true).is_err(), "{from}");
    }
}
