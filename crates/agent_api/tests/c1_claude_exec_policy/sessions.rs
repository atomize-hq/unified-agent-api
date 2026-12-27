/// A home in which Claude Code has a session of the folder this test runs in.
pub fn home_with_session() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let folder: String = std::env::current_dir()
        .unwrap()
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let folder = match folder.len() {
        ..=200 => folder,
        _ => format!("{}-hash", &folder[..200]),
    };
    let sessions = home.path().join("projects").join(folder);
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(sessions.join("sess-1.jsonl"), "{\"type\":\"user\"}\n").unwrap();
    home
}
