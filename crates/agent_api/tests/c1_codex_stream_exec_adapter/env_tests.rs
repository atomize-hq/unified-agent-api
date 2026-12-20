use super::*;

#[tokio::test]
async fn request_env_overrides_config_env_and_parent_env_is_unchanged() {
    struct EnvGuard {
        key: &'static str,
        previous: Option<String>,
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            if let Some(value) = self.previous.as_ref() {
                std::env::set_var(self.key, value);
            } else {
                std::env::remove_var(self.key);
            }
        }
    }

    let key = "C1_PARENT_ENV_SENTINEL";
    let previous = std::env::var(key).ok();
    std::env::set_var(key, "original");
    let _guard = EnvGuard { key, previous };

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

    assert_eq!(
        std::env::var(key).ok().as_deref(),
        Some("original"),
        "expected backend to not mutate parent process environment"
    );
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
