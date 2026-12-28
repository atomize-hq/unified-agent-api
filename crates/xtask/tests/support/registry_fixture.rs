//! Registries and a small workspace for tests that write files.

/// The committed agents.
#[allow(dead_code)]
pub const fn committed_registry() -> &'static str {
    include_str!("../../data/agent_registry.toml")
}

/// The committed agents and three made-up ones, `orchid`, `hazel_cli` and `acorn`, which keep the
/// tools honest about agents they were never written for. They have no compiled backend, so the
/// runtime advertising projection refuses this registry.
#[allow(dead_code)]
pub const fn stand_in_registry() -> &'static str {
    concat!(
        include_str!("../../data/agent_registry.toml"),
        include_str!("../fixtures/stand_in_agents.toml")
    )
}

/// One workspace per test process with the stand-in registry, for tests that only read it.
#[allow(dead_code)]
pub fn stand_in_workspace() -> &'static std::path::Path {
    static WORKSPACE: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    WORKSPACE
        .get_or_init(|| {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            let registry_path = root.join("crates/xtask/data/agent_registry.toml");
            std::fs::create_dir_all(registry_path.parent().unwrap()).unwrap();
            std::fs::write(registry_path, stand_in_registry()).unwrap();
            std::fs::write(root.join("Cargo.toml"), "[workspace]\nmembers = []\n").unwrap();
            let package = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
            let registry =
                xtask::agent_registry::AgentRegistry::parse(stand_in_registry()).unwrap();
            for entry in &registry.agents {
                let relative = format!("{}/current.json", entry.manifest_root);
                let destination = root.join(&relative);
                std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
                let stand_in = package
                    .join("tests/fixtures/stand-in")
                    .join(&entry.agent_id)
                    .join("current.json");
                let source = if stand_in.is_file() {
                    stand_in
                } else {
                    package.join("../..").join(relative)
                };
                std::fs::copy(source, destination).unwrap();
            }
            directory
        })
        .path()
}
