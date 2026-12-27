//! Independent full-set oracle transcribed from the implementations at
//! 2992389f8cbdbb5e9f7bc1e107f5dc4ee773e810, before the shared-model bridge.
use std::collections::BTreeSet;

pub fn expected(
    agent: &str,
    os: &str,
    arch: &str,
    write: bool,
    sandbox: bool,
    hooks: bool,
) -> BTreeSet<String> {
    let mut ids = BTreeSet::from([
        "agent_api.run",
        "agent_api.events",
        "agent_api.events.live",
        "agent_api.config.model.v1",
    ]);
    // Added on purpose after that revision, like what both have below.
    if agent == "codex" {
        ids.insert("backend.codex.config.v1");
    }
    if agent == "claude_code" {
        ids.insert("backend.claude_code.config.v1");
    }
    if matches!(agent, "codex" | "claude_code") {
        ids.extend([
            "agent_api.tools.contents.v1",
            "agent_api.config.effort.v1",
            "agent_api.exec.project_settings.v1",
            "agent_api.exec.safety_level.v1",
            "agent_api.exec.sandbox_unavailable.v1",
            "agent_api.session.resume.v1",
            "agent_api.session.fork.v1",
            "agent_api.control.cancel.v1",
            "agent_api.tools.structured.v1",
            "agent_api.tools.results.v1",
            "agent_api.artifacts.final_text.v1",
            "agent_api.session.handle.v1",
            "agent_api.exec.add_dirs.v1",
            "agent_api.exec.non_interactive",
        ]);
        let mcp = if agent == "codex" {
            matches!((os, arch), ("linux", "x86_64") | ("macos", "aarch64"))
        } else {
            matches!(
                (os, arch),
                ("linux", "x86_64") | ("macos", "aarch64") | ("windows", "x86_64")
            )
        };
        if mcp {
            ids.extend(["agent_api.tools.mcp.list.v1", "agent_api.tools.mcp.get.v1"]);
            if write {
                ids.extend([
                    "agent_api.tools.mcp.add.v1",
                    "agent_api.tools.mcp.remove.v1",
                ]);
            }
        }
        if sandbox {
            ids.insert("agent_api.exec.external_sandbox.v1");
        }
        // Either setting permits it.
        if sandbox || hooks {
            ids.insert("agent_api.exec.approval_hooks.v1");
        }
    }
    match agent {
        "codex" => ids.extend([
            "backend.codex.exec_stream",
            "backend.codex.exec.approval_policy",
            "backend.codex.exec.sandbox_mode",
        ]),
        "claude_code" => {
            ids.insert("backend.claude_code.print_stream_json");
        }
        _ => panic!("unknown baseline backend {agent}"),
    }
    ids.into_iter().map(str::to_owned).collect()
}
