# ADR-0011 — Agent API Codex backend uses `codex::CodexClient::stream_exec` (streaming parity)
#
# Note: Run `make adr-fix ADR=docs/adr/0011-agent-api-codex-stream-exec.md` after editing to update
# the ADR_BODY_SHA256 drift guard.

## Status
- Status: Draft
- Date (UTC): 2026-02-20
- Owner(s): spensermcconnell

## Scope
This draft describes the original migration of the Codex backend to `codex exec`, which is now the only way
it runs Codex: new, resumed and forked sessions alike. The
[streaming contract](../specs/codex-streaming-exec-contract.md#unified-adapter-approval-intent-on-pinned-codex-01561)
governs those runs. Resuming or forking the last session first asks a short-lived `codex app-server` for its id,
which the [app-server contract](../specs/codex-app-server-jsonrpc-contract.md) governs. Runs follow the
[public API](../specs/unified-agent-api/contract.md),
[event schema](../specs/unified-agent-api/event-envelope-schema-spec.md) and
[run protocol](../specs/unified-agent-api/run-protocol-spec.md).

- Feature directory: `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/`
- Intended branch: `feat/agent-api-codex-stream-exec`
- Standards:
  - `/Users/spensermcconnell/__Active_Code/atomize-hq/substrate/docs/project_management/standards/ADR_STANDARD_AND_TEMPLATE.md`

## Related Docs
- Planning pack (to be created for execution readiness):
  - Spec manifest: `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/spec_manifest.md`
  - Plan: `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/plan.md`
  - Tasks: `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/tasks.json`
  - Slice specs:
    - `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/C0-spec.md`
    - `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/C1-spec.md`
    - `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/C2-spec.md`
  - Contract: `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/contract.md`
  - Adapter protocol: `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/codex-stream-exec-adapter-protocol-spec.md`
  - Platform parity: `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/platform-parity-spec.md`
  - Decision Register: `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/decision_register.md`
  - Impact Map: `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/impact_map.md`
  - Manual Playbook: `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/manual_testing_playbook.md`
  - Smoke scripts:
    - `scripts/smoke/agent-api-codex-stream-exec/linux-smoke.sh`
    - `scripts/smoke/agent-api-codex-stream-exec/macos-smoke.sh`
    - `scripts/smoke/agent-api-codex-stream-exec/windows-smoke.ps1`
  - Quality gate report: `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/quality_gate_report.md`
- Baseline universal contract:
  - `docs/adr/0009-unified-agent-api.md`
  - `docs/specs/unified-agent-api/contract.md`
  - `docs/specs/unified-agent-api/run-protocol-spec.md`
  - `docs/specs/unified-agent-api/event-envelope-schema-spec.md`
  - `docs/specs/unified-agent-api/capabilities-schema-spec.md`
  - `docs/specs/unified-agent-api/extensions-spec.md`
- Codex JSONL parsing contract (offline parsing; reused by streaming):
  - `docs/adr/0005-codex-jsonl-log-parser-api.md`
  - `docs/specs/codex-thread-event-jsonl-parser-contract.md`
- Wrapper ingestion boundary (not replaced):
  - `docs/adr/0007-wrapper-events-ingestion-contract.md`
  - `docs/specs/wrapper-events-ingestion-contract.md`
- Claude streaming parity context:
  - `docs/adr/0010-claude-code-live-stream-json.md`
- Current Codex universal backend implementation (to be refactored):
  - `crates/agent_api/src/backends/codex.rs#L221`
- Codex crate streaming API (to be used by `agent_api`):
  - `crates/codex/src/exec.rs#L63`

## Executive Summary (Operator)

ADR_BODY_SHA256: ac07806bd4ee9f44c5dbea0540067250fcd0ef0c48ea5f60c834422ee5363416

### Changes (operator-facing)
- Codex backend streaming parity in `agent_api`
  - Existing: `agent_api`’s Codex backend spawns `codex exec --json` directly and performs its own
    stdout ingestion loop using `tokio` + `BufReader(...).lines()` and `codex::JsonlThreadEventParser`.
  - New: `agent_api`’s Codex backend uses the Codex crate’s streaming API
    (`codex::CodexClient::stream_exec`) to obtain a typed event stream (`ThreadEvent`) plus a
    completion future, and then maps those typed events into the universal event envelope
    (`AgentWrapperEvent`) live.
  - Why: Ensure Codex and Claude backends share the same architectural “wrapper streaming handle”
    shape (typed events + completion), reduce duplicated spawn/IO logic in `agent_api`, and make
    onboarding future CLI agents mechanical: wrapper crate exposes a streaming handle; `agent_api`
    maps typed events into the universal envelope.
  - Links:
    - Current manual spawn + ingestion: `crates/agent_api/src/backends/codex.rs#L221`
    - Codex crate streaming API: `crates/codex/src/exec.rs#L63`
    - Claude wrapper streaming API (parity reference): `crates/claude_code/src/client/mod.rs#L156`
    - Universal run/stream finality rule (DR-0012): `docs/specs/unified-agent-api/run-protocol-spec.md`

## Problem / Context

- The repo now has two “streaming” backends under `agent_api` (`codex` and `claude_code`), but they
  do not share the same implementation shape:
  - Claude: wrapper crate exposes a streaming handle (typed events stream + completion future) and
    `agent_api` forwards mapped events live.
  - Codex: `agent_api` spawns the CLI directly and reimplements ingestion/spawn concerns locally.
- This shape mismatch undermines the “orthogonal wrapper onboarding” goal:
  - Adding a future agent is slower if `agent_api` must reimplement process management and
    per-line parsing logic per backend rather than consuming a wrapper-provided streaming handle.
- The Codex crate already defines the intended streaming surface (`CodexClient::stream_exec`)
  that produces typed events and a completion future, but `agent_api` is not using it.

## Goals

- Use the Codex wrapper's streaming methods for typed events and completion
  on the exec route, including resumed runs.
- Preserve the universal run contract invariants:
  - capability gating (`agent_api.*` ids)
  - event bounds enforcement (`event-envelope-schema-spec.md`)
  - completion gating / finality semantics (DR-0012).
- Preserve config precedence guarantees from ADR 0009:
  - backend config provides defaults
  - per-run request overrides defaults
  - request env overrides backend env keys.
- Keep safety posture unchanged:
  - `agent_api` MUST NOT emit raw backend line content in v1 (including through error strings).

## Non-Goals

- Replacing `wrapper_events` with `agent_api` (ADR 0007 remains authoritative for ingestion).
- Forcing identical tool payload schemas across agents (Codex vs Claude vs future agents).
- Introducing new universal event kinds beyond the existing envelope.
- Adding interactive/TUI support for Codex or Claude CLIs.

## Original exec API design

The original exec refactor preserved the public Rust surface. See the rollout
section for behavior changes in 0.4.0.

### Rust API (`agent_api`)
- `agent_api::backends::codex::CodexBackend` continues to:
  - register under `AgentWrapperKind("codex")`
  - advertise:
    - `agent_api.run`
    - `agent_api.events`
    - `agent_api.events.live`
    - `backend.codex.exec_stream`
    - `agent_api.exec.non_interactive`
    - `backend.codex.exec.sandbox_mode`
    - `backend.codex.exec.approval_policy`
- `AgentWrapperRunRequest` fields retain semantics:
  - `prompt`: required (non-empty)
  - `working_dir` and `timeout`: best-effort forwarded
  - `env`: applied only to the spawned backend process; MUST NOT mutate parent process env
  - `extensions`: fail-closed for unknown keys per `capabilities-schema-spec.md`.

### Error taxonomy (library contract)
- `AgentWrapperError` remains authoritative for `agent_api` consumers:
  - failures to start/stream MUST surface as `AgentWrapperError::Backend { message }` with
    redacted, bounded error messages.
- Redaction requirement (normative):
  - When the Codex crate reports parsing/normalization errors, `agent_api` MUST NOT embed the raw
    JSONL line in `AgentWrapperEvent.message` or `AgentWrapperError::Backend.message`.

### Config (`agent_api::backends::codex::CodexBackendConfig`)
- No new config files are introduced by this ADR.
- Existing config fields retain meaning:
  - `binary`: Codex CLI binary path
  - `codex_home`: optional `CODEX_HOME` override
  - `default_timeout`, `default_working_dir`, `env`.

### Platform guarantees
- Linux/macOS/Windows MUST be supported (GitHub-hosted runner parity is required; see ADR 0009’s
  platform parity planning under `.archived/project_management/next/unified-agent-api/platform-parity-spec.md`).
- Tests MUST NOT require a real Codex binary on CI runners (fixture/fake-binary strategy only).

## Architecture Shape

### Components
- `crates/agent_api`:
  - On the exec route, `backends::codex` must:
    - build a `codex::CodexClient` configured from backend config + per-run request
    - call the appropriate `stream_exec*` or `stream_resume*` method to obtain:
      - a typed `ThreadEvent` stream
      - a completion future (exit status + optional last message path/value)
    - map typed events into `AgentWrapperEvent` as events arrive
    - enforce bounds and redaction before emitting any universal event
    - preserve DR-0012 completion gating semantics (completion resolves only once the universal
      stream is final).
- `crates/codex` (required enabling work):
  - Provide an API to apply per-process environment overrides (so `agent_api` can respect
    `AgentWrapperRunRequest.env` while still using `CodexClient`).
  - This MUST be additive (no breaking changes to existing public structs).

### End-to-end flow for exec
- Inputs:
  - `AgentWrapperRunRequest` (prompt, working_dir, timeout, env, extensions)
  - `CodexBackendConfig` (binary, codex_home, defaults)
- Derived state:
  - merged working_dir/timeout/env (request overrides config)
  - a per-run `CodexClient` configured for JSON streaming
- Actions:
  - spawn `codex exec --json ...` via the Codex crate
  - stream typed `ThreadEvent` values
  - map → bound → emit `AgentWrapperEvent`s
  - await wrapper completion; resolve universal completion only after event stream termination
- Outputs:
  - `AgentWrapperRunHandle` with `events` + gated `completion`.

## Dependencies

Prerequisites:
  - `docs/adr/0009-unified-agent-api.md` implemented (baseline universal contract exists).
  - `crates/codex` streaming API exists (`CodexClient::stream_exec`).
Integration dependency notes:
  - If `crates/codex` requires additive API to support per-run env overrides, that change MUST land
    before `agent_api` can fully switch to `CodexClient::stream_exec` without regressing the
    universal contract.

## Security / Safety Posture

- Fail-closed rules:
  - If `extensions` contains any key not present in backend capabilities, the run MUST fail before
    spawning any backend process.
  - If the Codex process cannot be spawned, the run MUST fail with `AgentWrapperError::Backend`
    (no panics).
- Redaction invariants (v1):
  - `agent_api` MUST NOT emit raw backend lines in events or errors.
  - `agent_api` MUST NOT use `ExecStreamError::to_string()` as an emitted message when it may
    contain the raw JSONL line; emitted messages MUST be redacted summaries.
- Observability:
  - All events MUST carry `agent_kind = "codex"`.

## Validation Plan (Authoritative)

### Tests
- Unit tests (`crates/agent_api`):
  - Codex backend continues to advertise `agent_api.events.live`.
  - Streaming error redaction: ensure no raw JSONL lines appear in `AgentWrapperEvent.message`.
- Integration tests (`crates/agent_api`):
  - Fake-binary-based test that proves at least one event is emitted before completion resolves.
  - Env precedence test that proves request env overrides backend env keys for the spawned process.

### Manual validation
- Manual playbook lives in the feature planning pack:
  - `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/manual_testing_playbook.md`

### Smoke scripts
- Smoke scripts live in the feature planning pack:
  - `scripts/smoke/agent-api-codex-stream-exec/`

## Rollout / Backwards Compatibility
Preserve the public API and documented behavior within a compatible release
line. Apply the [shared compatibility policy](0009-unified-agent-api.md#rollout--backwards-compatibility)
to changes in defaults, routing, error handling and completion as well as to
Rust signatures. The additive requirement for per-process environment
overrides remains in force.

For 0.4.0, the facade keeps its concrete run types and the Codex backend's
unwind safety. Private observations use separate handles. On Codex 0.156.1,
ordinary initial and resumed runs use exec when `agent_api.exec.non_interactive`
is absent or true. With false, they use the native app-server and inherit its
approval defaults when no policy is supplied. Fork uses the app-server.
External sandbox routing retains its own rules. A failed native operation
cannot fall back to exec. A non-retrying error for the active turn now fails
the run. See the [migration notes](../../CHANGELOG.md) for caller choices.

## Decision Summary
- On the exec route, the universal Codex backend MUST consume the Codex
  wrapper's stream and completion handle. The wrapper owns JSONL ingestion.
- Execution-readiness A/B decisions (exec policy, redaction mapping, env override strategy, and
  `final_text` policy) are tracked in the feature pack’s decision register:
  - `.archived/project_management/packs/implemented/agent-api-codex-stream-exec/decision_register.md`
