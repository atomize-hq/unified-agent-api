# Documentation Index

## Guides

- How an agent is checked, updated and published: `docs/agent-workflow.md`
- Releases to crates.io: `docs/crates-io-release.md`
- Notes for Substrate: `docs/integrations/substrate.md`

## Normative docs

- Unified Agent API contract index: `docs/specs/unified-agent-api/README.md`
- Runtime support contract: `docs/specs/unified-agent-api/runtime-support-contract.md`
- Normative contracts: `docs/specs/`
- Architecture decisions: `docs/adr/`
- What an agent must do to count as supported: `docs/specs/agent-support-checklist.md`
- Onboarding charter: `docs/specs/cli-agent-onboarding-charter.md`

## Repo entry docs

- Repo overview: `README.md`
- Contributor entrypoint: `CONTRIBUTING.md`

## Green gate

The repo green gate is:

```sh
cargo run -p xtask -- support-matrix --check
cargo run -p xtask -- capability-matrix --check
cargo run -p xtask -- capability-matrix-audit
make preflight
```
