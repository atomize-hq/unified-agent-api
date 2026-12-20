use super::*;

/// The caller's own values of the keys a run changes, put back when the test ends.
struct ParentEnv([(&'static str, Option<std::ffi::OsString>); 2]);
impl ParentEnv {
    const KEYS: [&'static str; 2] = ["C1_TEST_KEY", "C1_ONLY_CONFIG"];
    fn set() -> Self {
        let previous = Self::KEYS.map(|key| (key, std::env::var_os(key)));
        std::env::set_var(Self::KEYS[0], "caller");
        std::env::remove_var(Self::KEYS[1]);
        Self(previous)
    }
}
impl Drop for ParentEnv {
    fn drop(&mut self) {
        for (key, value) in &self.0 {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

#[tokio::test]
async fn request_env_overrides_config_env_and_parent_env_is_unchanged() {
    let _parent = ParentEnv::set();

    for session in SESSIONS {
        let mut config = config("env_assert", session);
        config.env.extend(
            [
                ("C1_TEST_KEY", "config"),
                ("C1_ONLY_CONFIG", "config-only"),
                ("FAKE_CODEX_ASSERT_ENV_C1_TEST_KEY", "request"),
                ("FAKE_CODEX_ASSERT_ENV_C1_ONLY_CONFIG", "config-only"),
            ]
            .map(|(key, value)| (key.to_string(), value.to_string())),
        );
        let mut request = request(session);
        request.env = [("C1_TEST_KEY".to_string(), "request".to_string())].into();
        let (_, completion) = run(config, request).await;
        assert!(completion.status.success());
    }

    let now = ParentEnv::KEYS.map(|key| std::env::var(key).ok());
    assert_eq!(now, [Some("caller".into()), None]);
}

#[tokio::test]
async fn request_env_override_wins_over_codex_home_injection_and_parent_codex_home_is_unchanged() {
    let original_codex_home = std::env::var_os("CODEX_HOME");

    let injected_home = unique_missing_dir_path("codex_home_injected_root");
    let override_home = unique_missing_dir_path("codex_home_override_root");

    for session in SESSIONS {
        let mut config = config("env_assert", session);
        config.codex_home = Some(injected_home.clone());
        let expected_home = override_home.to_string_lossy().to_string();
        config.env.extend(
            [
                ("C1_ISOLATED_KEY", "config"),
                ("C1_ISOLATED_CONFIG_ONLY", "config-only"),
                ("FAKE_CODEX_ASSERT_ENV_CODEX_HOME", &expected_home),
                ("FAKE_CODEX_ASSERT_ENV_C1_ISOLATED_KEY", "request"),
                (
                    "FAKE_CODEX_ASSERT_ENV_C1_ISOLATED_CONFIG_ONLY",
                    "config-only",
                ),
            ]
            .map(|(key, value)| (key.to_string(), value.to_string())),
        );
        let mut request = request(session);
        request.env = [
            ("CODEX_HOME".to_string(), expected_home),
            ("C1_ISOLATED_KEY".to_string(), "request".to_string()),
        ]
        .into();
        let (_, completion) = run(config, request).await;
        assert!(completion.status.success());
    }

    assert_eq!(
        std::env::var_os("CODEX_HOME"),
        original_codex_home,
        "expected backend to not mutate parent CODEX_HOME"
    );
}
