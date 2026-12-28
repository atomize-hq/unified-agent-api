use super::*;

// A wrapper-only agent that is not an agent_api runtime backend: no `backend_module`, no claims.
const NON_RUNTIME: &str = r#"
[[agents]]
agent_id = "wrapper_only"
display_name = "Wrapper only"
crate_path = "crates/wrapper_only"
manifest_root = "cli_manifests/wrapper_only"
package_name = "unified-agent-api-wrapper-only"
canonical_targets = ["linux-x64"]

[agents.wrapper_coverage]
binding_kind = "generated_from_wrapper_crate"
source_path = "crates/wrapper_only"

[agents.capability_declaration]
always_on = []
backend_extensions = []

[agents.publication]
support_matrix_enabled = false
capability_matrix_enabled = false

[agents.release]
docs_release_track = "crates-io"
"#;

fn with_non_runtime() -> String {
    format!("{SEEDED_REGISTRY}{NON_RUNTIME}")
}

fn err(raw: &str) -> String {
    AgentRegistry::parse(raw)
        .expect_err("registry must be rejected")
        .to_string()
}

#[test]
fn non_runtime_entry_parses_without_backend_module() {
    let registry = AgentRegistry::parse(&with_non_runtime()).expect("parse");
    let entry = registry.find("wrapper_only").expect("entry");
    assert_eq!(entry.backend_module, None);
    let without_backend = registry
        .agents
        .iter()
        .filter(|a| a.backend_module.is_none());
    assert_eq!(without_backend.count(), 1);
}

#[test]
fn non_runtime_entry_refuses_every_capability_claim() {
    let cases = [
        (
            with_non_runtime().replacen(
                "always_on = []\nbackend_extensions = []\n\n[agents.publication]\nsupport_matrix_enabled = false",
                "always_on = [\"agent_api.run\"]\nbackend_extensions = []\n\n[agents.publication]\nsupport_matrix_enabled = false",
                1,
            ),
            "declare capabilities",
        ),
        (
            with_non_runtime().replacen(
                "backend_extensions = []\n\n[agents.publication]\nsupport_matrix_enabled = false",
                "backend_extensions = [\"wrapper_only.extra\"]\n\n[agents.publication]\nsupport_matrix_enabled = false",
                1,
            ),
            "declare capabilities",
        ),
        (
            with_non_runtime().replacen(
                "support_matrix_enabled = false\ncapability_matrix_enabled = false",
                "support_matrix_enabled = false\ncapability_matrix_enabled = true",
                1,
            ),
            "enable capability publication",
        ),
    ];
    for (raw, expected) in cases {
        let message = err(&raw);
        assert!(
            message.contains("wrapper_only") && message.contains(expected),
            "expected `{expected}`, got: {message}"
        );
    }
}

#[test]
fn built_in_cannot_declare_itself_non_runtime() {
    let raw = SEEDED_REGISTRY.replacen(
        "backend_module = \"crates/agent_api/src/backends/codex\"\n",
        "",
        1,
    );
    let message = err(&raw);
    assert!(
        message.contains("`codex`") && message.contains("compiled built-in backend"),
        "{message}"
    );
}
