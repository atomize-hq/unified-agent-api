use std::fs;

#[test]
fn publication_validates_registry_before_reading_markdown() {
    let root = tempfile::tempdir().unwrap();
    let registry = root.path().join("crates/xtask/data/agent_registry.toml");
    fs::create_dir_all(registry.parent().unwrap()).unwrap();
    fs::write(registry, "invalid = [").unwrap();

    let expected = xtask::support_matrix::derive_rows(root.path()).unwrap_err();
    assert_eq!(
        xtask::support_matrix::generate_publication_artifacts(root.path()).unwrap_err(),
        expected
    );
}
