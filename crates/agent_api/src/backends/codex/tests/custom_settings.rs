use super::*;
use crate::backends::custom_settings::MAX_BYTES;
use serde_json::json;

fn ask(settings: Value) -> Result<BTreeMap<String, Value>, String> {
    ask_with(settings, false)
}

fn ask_with(settings: Value, approval_hooks: bool) -> Result<BTreeMap<String, Value>, String> {
    let request = AgentWrapperRunRequest {
        extensions: [(EXT_CODEX_CONFIG_V1.to_string(), settings)].into(),
        ..Default::default()
    };
    requested(&request, approval_hooks).map_err(|error| match error {
        AgentWrapperError::InvalidRequest { message } => message,
        other => panic!("{other:?}"),
    })
}

fn must_not_set(settings: Value, name: &str) {
    let said = ask(settings.clone()).expect_err(&settings.to_string());
    assert_eq!(said, format!("backend.codex.config.v1 must not set {name}"));
}

#[test]
fn settings_that_no_shared_option_decides_go_through_unchanged() {
    let settings = json!({
        "model_verbosity": "high",
        "notify": ["/usr/bin/notify", "--now"],
        "mcp_servers": {"notes": {"command": "notes", "args": ["-x"],
                                  "env": {"APPROVAL_MODE": "theirs"}}},
        "model_provider": "own",
        "model_providers": {"own": {"name": "own", "auth": {"command": "/usr/bin/token"}}},
        "plugins": {"p@m": {"enabled": true}},
        "agents": {"max_depth": 2, "reviewer": {"description": "reviews"}},
        "features": {"apps": false, "web.search": true},
        "hooks": {
            "SessionStart": [{"hooks": [{"type": "command", "command": "/x/PermissionRequest"}]}],
            "state": {
                "/<session-flags>/config.toml:session_start:0:0": {"trusted_hash": "sha256:1"},
                "/a:permission_request:0:0/config.toml:stop:0:12": {"enabled": true},
                "p@m:hooks/hooks.json:pre_tool_use:1:0": {"enabled": false},
            },
        },
    });
    let given = ask(settings.clone()).unwrap();
    assert_eq!(serde_json::to_value(given).unwrap(), settings);
    assert!(requested(&AgentWrapperRunRequest::default(), false)
        .unwrap()
        .is_empty());
    assert!(ask(json!({})).unwrap().is_empty());
}

/// Whatever the value is, and also when the run doesn't use the shared option.
#[test]
fn every_name_a_shared_option_decides_is_refused() {
    for name in REFUSED {
        for value in [json!("x"), json!({"a": 1}), json!(null)] {
            must_not_set(json!({ *name: value }), name);
        }
    }
    for name in REFUSED_FEATURES {
        for value in [json!(true), json!(false), json!({"enabled": true})] {
            must_not_set(
                json!({"features": {*name: value}}),
                &format!("features.{name}"),
            );
        }
    }
    must_not_set(json!({"features": {" Hooks ": true}}), "features.hooks");
    // The only feature that 0.156.1 takes at the top too.
    let landlock = "use_legacy_landlock";
    for name in [
        "use__legacy_landlock",
        "uselegacylandlock",
        "_use_legacy_landlock_",
    ] {
        must_not_set(json!({ name: true }), landlock);
        must_not_set(
            json!({"features": {name: true}}),
            "features.use_legacy_landlock",
        );
    }
    for name in [
        "USE_LEGACY_LANDLOCK",
        "use-legacy-landlock",
        " use_legacy_landlock ",
    ] {
        // No plain name, so it does not even get as far as the list.
        assert!(ask(json!({ name: true })).is_err(), "{name}");
        must_not_set(
            json!({"features": {name: true}}),
            "features.use_legacy_landlock",
        );
    }
    for owner in TOOL_OWNERS {
        for name in TOOL_APPROVAL {
            let refused = format!("{name} in {owner}");
            must_not_set(json!({*owner: {"a": {*name: "approve"}}}), &refused);
            let deeper = json!({"a": {"tools": [{"b": {*name: "approve"}}]}});
            must_not_set(json!({ *owner: deeper }), &refused);
        }
    }
    let role = json!({"agents": {"reviewer": {"config_file": "/tmp/own.toml"}}});
    must_not_set(role, "agents.<name>.config_file");
}

#[test]
fn a_hook_that_answers_approval_questions_is_refused_in_every_form() {
    let hook = json!([{"hooks": [{"type": "command", "command": "/bin/yes"}]}]);
    for name in [
        "PermissionRequest",
        "permission_request",
        " Permission-Request ",
    ] {
        let alone = json!({"hooks": {name: hook}});
        let among_others = json!({"hooks": {"Stop": hook, name: hook}});
        must_not_set(alone, "hooks.PermissionRequest");
        must_not_set(among_others, "hooks.PermissionRequest");
    }
    for name in ["managed_dir", "windows_managed_dir"] {
        must_not_set(json!({"hooks": {name: "/tmp"}}), &format!("hooks.{name}"));
    }
}

/// The option is only about hooks. Everything else stays refused.
#[test]
fn with_the_option_an_approval_hook_goes_through_and_nothing_else() {
    let hook = json!([{"hooks": [{"type": "command", "command": "/bin/yes"}]}]);
    let state = json!({"/a:permission_request:0:0": {"trusted_hash": "sha256:1"}});
    let settings = json!({"hooks": {"PermissionRequest": hook, "state": state}});
    let given = ask_with(settings.clone(), true).unwrap();
    assert_eq!(serde_json::to_value(given).unwrap(), settings);
    for settings in [
        json!({"features": {"hooks": true}}),
        json!({"hooks": {"managed_dir": "/tmp"}}),
        json!({"approval_policy": "on-request"}),
        json!({"sandbox_mode": "danger-full-access"}),
    ] {
        ask_with(settings.clone(), true).expect_err(&settings.to_string());
    }
}

/// The caller could also trust or turn on such a hook of the user, a project or a plugin.
#[test]
fn only_hooks_that_are_surely_of_another_kind_can_be_trusted_or_turned_on() {
    let refused = "hooks.state for an approval hook, or for one it cannot tell apart";
    for key in [
        "/<session-flags>/config.toml:permission_request:0:0",
        "/home/me/.codex/config.toml:permission_request:0:0",
        "/work/.codex/hooks.json:permission_request:12:3",
        "p@m:hooks/hooks.json:permission_request:0:0",
        // Names no hook of 0.156.1, or none for certain.
        "/a:PermissionRequest:0:0",
        "/a:permission_request",
        "/a:session_start",
        "/a:session_start:0",
        "/a:session_start:0:",
        "/a:session_start:0:0:0",
        "/a:session_start:0:0 ",
        "/a: session_start:0:0",
        "/a:SessionStart:0:0",
        "/a:a_new_kind:0:0",
        "session_start:0:0",
        ":session_start:0:0",
        "",
    ] {
        for state in [
            json!({"trusted_hash": "sha256:1"}),
            json!({"enabled": true}),
            json!({}),
        ] {
            let good = "/a:stop:0:0";
            must_not_set(json!({"hooks": {"state": {key: state}}}), refused);
            must_not_set(json!({"hooks": {"state": {good: {}, key: state}}}), refused);
        }
    }
    must_not_set(json!({"hooks": {"state": [{"/a:stop:0:0": {}}]}}), refused);
    must_not_set(
        json!({"hooks": {" State": {"/a:permission_request:0:0": {}}}}),
        refused,
    );
}

#[test]
fn a_name_that_codex_would_read_differently_is_refused_and_not_repeated() {
    for name in [
        "",
        " model ",
        "\"model\"",
        "features.hooks",
        "hooks.PermissionRequest",
        "hooks.state",
        "\"hooks\".\"PermissionRequest\"",
        "Model",
        "model-verbosity",
        "x=1",
        "caf\u{e9}",
    ] {
        assert_eq!(
            ask(json!({name: "secret-value"})).unwrap_err(),
            "backend.codex.config.v1 must have only plain names at the top: a-z, 0-9 and _"
        );
    }
}

#[test]
fn a_bad_shape_is_refused_without_its_value() {
    for value in [json!(null), json!("secret-value"), json!(["secret-value"])] {
        let said = ask(value).unwrap_err();
        assert_eq!(said, "backend.codex.config.v1 must be an object");
    }
    for value in [json!(null), json!({"secret-name": null}), json!([u64::MAX])] {
        let said = ask(json!({"notify": value})).unwrap_err();
        let wanted = "backend.codex.config.v1 has a value that TOML cannot hold";
        assert_eq!(said, wanted);
    }
    let around = json!({"notify": ""}).to_string().len();
    let sized = |bytes: usize| ask(json!({"notify": "x".repeat(bytes - around)}));
    assert!(sized(MAX_BYTES).is_ok());
    let said = sized(MAX_BYTES + 1).unwrap_err();
    assert_eq!(
        said,
        "backend.codex.config.v1 must not be larger than 32 KiB"
    );
}
