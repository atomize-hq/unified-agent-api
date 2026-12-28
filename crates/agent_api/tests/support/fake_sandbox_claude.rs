//! A `claude_code` backend whose sandbox always works. See `fake_sandbox.rs`.
use std::path::PathBuf;

use agent_api::backends::claude_code::{ClaudeCodeBackend, ClaudeCodeBackendConfig};

#[path = "fake_sandbox.rs"]
mod programs;

pub fn claude(mut config: ClaudeCodeBackendConfig) -> ClaudeCodeBackend {
    let path = || programs::path();
    config.env.entry("PATH".into()).or_insert_with(path);
    config.binary = config.binary.map(with_answer);
    ClaudeCodeBackend::new(config)
}

/// Puts a program in front of a script, which answers the question for the settings of a run as Claude
/// Code does when nobody has any. The program of the crate answers it itself.
fn with_answer(binary: PathBuf) -> PathBuf {
    let is_script = std::fs::read(&binary).is_ok_and(|text| text.starts_with(b"#!"));
    if !is_script {
        return binary;
    }
    let sandbox = r#"{"enabled":true,"failIfUnavailable":true,"allowUnsandboxedCommands":false,"autoAllowBashIfSandboxed":true,"filesystem":{"disabled":false},"allowAppleEvents":false}"#;
    let answer = format!(
        r#"{{"type":"control_response","response":{{"response":{{"effective":{{"sandbox":{sandbox}}},"sources":[]}}}}}}"#
    );
    let first = binary.with_extension("first");
    let text = format!(
        "#!/bin/sh\ncase \"$*\" in *'--input-format stream-json'*) echo '{answer}'; exit 0;; esac\nexec '{}' \"$@\"\n",
        binary.display()
    );
    std::fs::write(&first, text).expect("write the program");
    let mode = std::fs::metadata(&binary)
        .expect("the script")
        .permissions();
    std::fs::set_permissions(&first, mode).expect("make it a program");
    first
}
