# Charter — Onboarding new CLI agent wrapper crates + `agent_api` backends

Status: Normative  
Date (UTC): 2026-02-20  
Owner(s): atomize-hq wrappers team

This charter defines the canonical rules for onboarding new CLI agent support in this repo.

It is designed to keep the system **orthogonal**:
- wrapper crates can evolve independently, and
- the universal facade (`agent_api`) can onboard new backends mechanically with minimal drift.

This charter says what a new agent needs. How an existing agent is checked and updated is in
[`docs/agent-workflow.md`](../agent-workflow.md).

## Goals

- Make adding “CLI Agent X” a deterministic process:
  - predictable contract surfaces
  - predictable validation and fake-binary evidence
  - predictable capability + extension declaration rules
- Keep the universal event envelope small and stable while allowing backend-specific expansion.
- Prevent cross-document contradictions by having exactly one owner doc per contract surface.

## Normative references

- `docs/specs/agent-registry-contract.md`
- `docs/specs/agent-support-checklist.md`
- `docs/specs/unified-agent-api/capabilities-schema-spec.md`
- `docs/specs/unified-agent-api/extensions-spec.md`

## Non-Goals

- Forcing semantic parity across all agents (capabilities differ; the API must represent that).
- Turning planning docs into a CI gate (planning artifacts are for humans and execution triads).

## Canonical architecture layers

### 1) Wrapper crates (per CLI agent)

Example: `crates/codex/`, `crates/claude_code/`.

A wrapper crate SHOULD provide:
- A deterministic spawn surface (builder + request types).
- A typed streaming surface:
  - `events: Stream<Item = Result<TypedEvent, ParseError>>`
  - `completion: Future<Output = Result<Completion, Error>>`
- A pure parsing API for offline JSONL/stream parsing (testable without spawning).
- A fake-binary or fixture strategy for cross-platform tests when the real CLI is unavailable.

A wrapper crate MUST:
- avoid leaking secrets by default (no raw-line echoing as “errors” in library APIs unless explicitly opted in),
- support deterministic disabling of interactive prompting when the upstream CLI supports it,
- document its CLI parity surface (what flags and flows are covered by the wrapper).

### 2) Universal facade (`crates/agent_api/`)

`agent_api` is the stable, agent-agnostic surface:
- `AgentWrapperRunRequest` (prompt/working_dir/timeout/env/extensions)
- `AgentWrapperEvent` (stable envelope + optional JSON `data`)
- `AgentWrapperCompletion` (exit status + optional `final_text`)
- capability gating for optional features

The universal API MUST:
- be safe by default:
  - bounded payloads
  - redacted error messages
  - no raw backend line leakage in v1
- preserve protocol invariants:
  - “completion finality” (DR-0012): completion resolves only once the event stream is final/dropped
- keep backend types out of the public API (guarded in CI).

## Capabilities + extensions rules (canonical)

### Capability ids

Rules are owned by:
- `docs/specs/unified-agent-api/capabilities-schema-spec.md`

### Capability promotion rule

To keep the universal facade orthogonal, any new `agent_api.*` capability id (except the allowlist
below) is only considered “promoted” once it is supported by **at least two published agent
backends**.

This is CI-enforced by:
- regenerating and diff-checking `docs/specs/unified-agent-api/capability-matrix.md`
  via `cargo run -p xtask -- capability-matrix`, and
- running `cargo run -p xtask -- capability-matrix-audit`.

Allowlist (may be supported by fewer than 2 backends):
- `agent_api.run`
- `agent_api.events`
- `agent_api.events.live`
- `agent_api.exec.non_interactive`
- `agent_api.tools.mcp.list.v1`
- `agent_api.tools.mcp.get.v1`
- `agent_api.tools.mcp.add.v1`
- `agent_api.tools.mcp.remove.v1`

The first four are the core ids for running, events and non-interactive execution. The four MCP
management ids are standard ids that `docs/specs/unified-agent-api/capabilities-schema-spec.md`
defines, and a backend advertises each only where its target supports it and, for `add` and
`remove`, where `allow_mcp_write` is set. Under default settings they can therefore be advertised
by fewer than two backends, or by none. The list above is the one `capability-matrix-audit` enforces.

### Extension keys

Core extension key registry + ownership rules are owned by:
- `docs/specs/unified-agent-api/extensions-spec.md`

Required invariants:
- Every supported extension key MUST be advertised in `AgentWrapperCapabilities.ids`.
- Backends MUST fail-closed on unknown extension keys before spawning.
- Every extension key MUST have exactly one authoritative owner document:
  - `agent_api.*` keys are owned by the universal registry
  - `backend.<agent_kind>.*` keys are owned by the backend’s contract/spec docs

## Streaming event mapping rubric (recommended buckets)

To keep onboarding orthogonal, treat backend output as mapping into these buckets:

- **TextOutput**: assistant text (snapshots and deltas)
- **ToolCall**: tool use intent/start (command execution, file ops, MCP tool call, web search, etc.)
- **ToolResult**: tool result/finish (where a backend provides a stable “result” event)
- **Status**: lifecycle markers (thread/turn start/complete, progress)
- **Error**: redacted backend errors (transport, parse, normalize, tool failures)
- **Unknown**: parseable but unmapped events (safe placeholder)

Rules of thumb:
- Prefer “best-effort parity” rather than forcing identical payload schemas.
- Use `data` only for stable, bounded, redacted payloads; never for raw backend lines.

## Non-interactive + sandbox posture (canonical)

Backends should be automation-safe by default, and hosts should be able to override explicitly per run.

Core key:
- `agent_api.exec.non_interactive` (owned by `extensions-spec.md`)

Backend-specific exec-policy knobs (pattern):
- `backend.<agent_kind>.exec.*` keys (owned by backend contract/spec docs)

## What a new agent needs

No command does these steps yet. In an order that works:

1. An entry in `crates/xtask/data/agent_registry.toml` ([registry contract](agent-registry-contract.md)), with the
   `maintenance.release_watch` block that says where its releases are, and a manifest folder `cli_manifests/<agent>/` with its `RULES.json`.
2. A wrapper crate at the entry's `crate_path`, with `README.md`, `LICENSE-APACHE` and `LICENSE-MIT`:
   - builder and request types
   - typed streaming events and completion
   - an offline parser
   - fixtures or a fake program for tests
3. A backend in `crates/agent_api` that maps typed events to the shared ones, keeps the limits and the redaction,
   completes after the last event (DR-0012), and advertises its capabilities and extension keys. Its id goes into
   `BUILT_IN_AGENTS` in `crates/xtask/src/agent_registry.rs`.
4. A wrapper coverage manifest that says which of the CLI's commands and flags are supported.
5. Tests in `agent_api` that need no real CLI: an event arrives before completion, no raw line leaks, and runs
   never wait for a person by default.
6. A snapshot adapter (`<agent>-snapshot`), and an `acquisition` block in `RULES.json`. For every target in
   `union.expected_targets` the block MUST declare:
   - the release source (`github_releases` or `npm`) and its settings
   - the runner, the download, its archive shape and the program's path in it
   - the snapshot command and its flag for the program
   - the validation commands

   `acquisition.targets` and `union.expected_targets` MUST name the same targets, and `union.required_target` MUST be
   one of them. To see the resolved plan:

   ```sh
   cargo run -p xtask -- manifest-acquisition-plan --agent <agent_id> --version <semver>
   ```
7. An adapter for `agent check` in `crates/xtask/src/agent_check/`, listed in `AGENTS` in its `mod.rs`, and recordings of the real CLI.

The agent is supported at a version when `agent check` passes every row of the
[support checklist](agent-support-checklist.md) for it, and a maintainer approved the change.

## CI expectations (must stay green)

`.github/workflows/ci.yml` MUST stay green. It includes:

- the tests of the whole workspace, on Linux. A Mac is checked by hand with `agent check`
- the tests of `unified-agent-api` without any agent turned on
- the guard that no backend type is part of the public API of `agent_api`
