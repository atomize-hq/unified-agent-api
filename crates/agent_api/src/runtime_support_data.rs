// This file is derived from committed repo truth.
// Validate it with `cargo test -p xtask --all-targets`.

const CLAUDE_CODE_RUNTIME_SUPPORT: &[EmbeddedRuntimeSupportRecord] = &[
    EmbeddedRuntimeSupportRecord {
        target_triple: "darwin-arm64",
        latest_validated: Some("2.1.274"),
    },
    EmbeddedRuntimeSupportRecord {
        target_triple: "linux-x64",
        latest_validated: Some("2.1.274"),
    },
    EmbeddedRuntimeSupportRecord {
        target_triple: "win32-x64",
        latest_validated: Some("2.1.274"),
    },
];
const CODEX_RUNTIME_SUPPORT: &[EmbeddedRuntimeSupportRecord] = &[
    EmbeddedRuntimeSupportRecord {
        target_triple: "aarch64-apple-darwin",
        latest_validated: Some("0.156.1"),
    },
    EmbeddedRuntimeSupportRecord {
        target_triple: "aarch64-unknown-linux-musl",
        latest_validated: Some("0.156.1"),
    },
    EmbeddedRuntimeSupportRecord {
        target_triple: "x86_64-pc-windows-msvc",
        latest_validated: Some("0.156.1"),
    },
    EmbeddedRuntimeSupportRecord {
        target_triple: "x86_64-unknown-linux-musl",
        latest_validated: Some("0.156.1"),
    },
];

const RUNTIME_SUPPORT: &[(&str, &[EmbeddedRuntimeSupportRecord])] = &[
    ("claude_code", CLAUDE_CODE_RUNTIME_SUPPORT),
    ("codex", CODEX_RUNTIME_SUPPORT),
];
