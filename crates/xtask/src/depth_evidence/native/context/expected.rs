//! The reviewed home of a live Codex run. No request asks for its pair of approval policy and sandbox,
//! so a turn that ran with the home's settings instead of the request's cannot pass.

/// The complete `config.toml` of the dedicated Codex home a live attempt uses. Its model is
/// [`super::REVIEWED_MODEL`]. Account plugins and apps stay off, so a signed-in account loads nothing
/// into the turn that this review did not see.
pub const HOME_CONFIG: &str = "\
model = \"gpt-6-sol\"
model_reasoning_effort = \"high\"
model_provider = \"openai\"
approval_policy = \"on-request\"
sandbox_mode = \"read-only\"
cli_auth_credentials_store = \"file\"

[features]
apps = false
plugins = false
remote_plugin = false
";
/// The reasoning effort of the reviewed home.
pub const REASONING_EFFORT: &str = "high";
/// SHA-256 of `codex-code-mode-host` from the Codex 0.156.1 release archive
/// `codex-code-mode-host-x86_64-unknown-linux-musl.tar.gz` (archive
/// `sha256:a929daa9f6a0bddc00c0c9e6402df117b125acd96f9d554f6c99c32c7e66c608`). Native runs the
/// tools of every model it offers this sign-in through that host, so it sits beside the binary.
pub const CODE_MODE_HOST_SHA256: &str =
    "45ba654b0e145406f3316be4729b886980ce811aa2e3b6ed4e033dd41ab524f1";
