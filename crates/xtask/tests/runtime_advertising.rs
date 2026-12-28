use std::{path::PathBuf, process::Command};

use xtask::{
    agent_registry::{AgentRegistry, REGISTRY_RELATIVE_PATH},
    runtime_advertising::projection::{host_for_target, project, Model, AGENTS},
};

#[path = "../../agent_api/tests/runtime_advertising/expected.rs"]
mod baseline;

fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn registry_text() -> String {
    std::fs::read_to_string(workspace().join(REGISTRY_RELATIVE_PATH)).unwrap()
}

fn models(registry: &str) -> Vec<Model> {
    project(&AgentRegistry::parse(registry).unwrap()).unwrap()
}

#[test]
fn the_committed_data_is_what_the_registry_generates() {
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["runtime-advertising-model", "--check"])
        .current_dir(workspace())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn stale_data_is_refused_and_not_rewritten() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join(xtask::runtime_advertising::DATA);
    let registry = temp.path().join(REGISTRY_RELATIVE_PATH);
    for path in [&data, &registry] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    let committed =
        std::fs::read_to_string(workspace().join(xtask::runtime_advertising::DATA)).unwrap();
    std::fs::write(&data, &committed).unwrap();
    std::fs::write(&registry, registry_text()).unwrap();
    xtask::runtime_advertising::check_in_workspace(temp.path()).unwrap();

    let changed = registry_text().replacen(
        "config_key = \"allow_mcp_write\"",
        "config_key = \"allow_external_sandbox_exec\"",
        1,
    );
    std::fs::write(&registry, changed).unwrap();
    let error = xtask::runtime_advertising::check_in_workspace(temp.path()).unwrap_err();
    assert!(error.contains("is stale"), "{error}");
    assert_eq!(std::fs::read_to_string(&data).unwrap(), committed);
}

#[test]
fn every_host_and_configuration_gives_the_expected_capabilities() {
    let models = models(&registry_text());
    assert_eq!(models.len(), AGENTS.len());
    for model in &models {
        for os in ["linux", "macos", "windows", "other"] {
            for arch in ["x86_64", "aarch64", "other"] {
                for settings in 0..8 {
                    let [write, sandbox, hooks] = [1, 2, 4].map(|bit| settings & bit != 0);
                    assert_eq!(
                        model.capabilities(os, arch, write, sandbox, hooks),
                        baseline::expected(&model.agent_id, os, arch, write, sandbox, hooks),
                        "{} {os} {arch} write={write} sandbox={sandbox} hooks={hooks}",
                        model.agent_id
                    );
                }
            }
        }
    }
}

#[test]
fn alternative_guards_for_one_id_are_unioned_and_unknown_targets_are_not_false() {
    let needle = "[agents.publication]";
    let extra = "[[agents.capability_declaration.config_gated]]\ncapability_id = \"agent_api.tools.mcp.add.v1\"\nconfig_key = \"allow_external_sandbox_exec\"\ntargets = [\"x86_64-unknown-linux-musl\"]\n\n";
    let models = models(&registry_text().replacen(needle, &format!("{extra}{needle}"), 1));
    let codex = models.iter().find(|m| m.agent_id == "codex").unwrap();
    for (write, sandbox, expected) in [
        (false, false, false),
        (true, false, true),
        (false, true, true),
        (true, true, true),
    ] {
        assert_eq!(
            codex
                .capabilities("linux", "x86_64", write, sandbox, false)
                .contains("agent_api.tools.mcp.add.v1"),
            expected
        );
    }
    assert!(host_for_target("unsupported-target").is_err());
}
