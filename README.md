# Unified Agent API (Rust)

This repository provides a unified Rust API over coding-agent CLIs, currently Codex and Claude Code.

## Start here

- How an agent is checked, updated and published: `docs/agent-workflow.md`
- Contributing entrypoint: `CONTRIBUTING.md`
- Documentation index: `docs/README.md`
- Normative contract index: `docs/specs/unified-agent-api/README.md`

## Repo summary

- `crates/agent_api/` - unified API surface and backend harness
- `crates/codex/` - Codex backend crate
- `crates/claude_code/` - Claude Code backend crate
- `crates/wrapper_events/` - shared event and adapter utilities
- `crates/xtask/` - repo automation and validation commands
- `cli_manifests/` - committed parity artifacts and publication evidence
- `docs/` - normative specs, ADRs, and guides

## Green gate

The repo green gate is:

```sh
cargo run -p xtask -- support-matrix --check
cargo run -p xtask -- capability-matrix --check
cargo run -p xtask -- capability-matrix-audit
make preflight
```

## License

This repository is dual-licensed under MIT or Apache-2.0, at your option. See `LICENSE-MIT` and `LICENSE-APACHE`.
