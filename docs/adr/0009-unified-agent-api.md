# ADR 0009: Unified Agent API (Core + Feature-Gated Backends + Capabilities)

Date: 2026-02-16  
Status: Proposed  
Owner(s): spensermcconnell

## Scope

This proposal records the original introduction of the facade. The
[public API contract](../specs/unified-agent-api/contract.md),
[run protocol](../specs/unified-agent-api/run-protocol-spec.md) and
[event schema](../specs/unified-agent-api/event-envelope-schema-spec.md)
govern current behavior. The rollout section below covers the 0.4.0 transition.

- Feature directory: `.archived/project_management/next/unified-agent-api/` (planning + triads)
- Sequencing spine: `.archived/sequencing.json`
- Repo docs conventions: `docs/STYLE.md`

## Related Docs

- Existing ingestion contract ADR (reused, not replaced): `docs/adr/0007-wrapper-events-ingestion-contract.md`
- Existing workspace shape ADR (context): `docs/adr/0006-unified-agent-api-workspace.md`
- Feature plan/tasks:
  - `.archived/project_management/next/unified-agent-api/plan.md`
  - `.archived/project_management/next/unified-agent-api/tasks.json`
  - `.archived/project_management/next/unified-agent-api/session_log.md`
  - `.archived/project_management/next/unified-agent-api/decision_register.md`
- Spec manifest (derived, authoritative for spec set): `.archived/project_management/next/unified-agent-api/spec_manifest.md`
- Impact map (derived, authoritative for touch set + conflicts): `.archived/project_management/next/unified-agent-api/impact_map.md`
- CI checkpoint plan (derived, authoritative for bounded multi-OS gates): `.archived/project_management/next/unified-agent-api/ci_checkpoint_plan.md`
- Canonical spec docs (authoritative):
  - `docs/specs/unified-agent-api/contract.md`
  - `docs/specs/unified-agent-api/run-protocol-spec.md`
  - `docs/specs/unified-agent-api/event-envelope-schema-spec.md`
  - `docs/specs/unified-agent-api/capabilities-schema-spec.md`
  - `docs/specs/unified-agent-api/extensions-spec.md`
- Platform parity planning (derived, non-normative):
  - `.archived/project_management/next/unified-agent-api/platform-parity-spec.md`
- Manual/smoke validation:
  - `.archived/project_management/next/unified-agent-api/manual_testing_playbook.md`
  - `scripts/smoke/unified-agent-api/`
- Wrapper crates (inputs):
  - `crates/codex/`
  - `crates/claude_code/`
  - `crates/wrapper_events/`

## Executive Summary (Operator)

ADR_BODY_SHA256: 96476bc8b5a9696181fd5671ce30232705e90e76f0c1a95391b4946ddb5b091b

### Changes (operator-facing)

- Add a new “universal” Rust API crate for multi-agent usage
  - Existing: Consumers integrate per-agent (`codex`, `claude_code`) with different request builders, different streaming event types, and bespoke capability probing.
  - New: Consumers depend on a single crate (`agent_api`) with a unified run/event contract and explicit capability discovery; backend choice becomes a parameter (agent kind) plus optional capability-specific calls.
  - Why: Enables adding many CLI agents without reshaping consumer code or forcing a “least common denominator” API.
  - Links:
    - `docs/specs/unified-agent-api/contract.md`
    - `docs/adr/0009-unified-agent-api.md#architecture-shape`

## Problem / Context

This repo is expanding from a single wrapper (Codex) to multiple wrappers (Claude Code and future
agents). Today, each wrapper exposes its own builder/request types and its own streaming/event
shapes. Downstream consumers that want “pick an agent and run a task” must:

- write per-agent glue code (request mapping + env/defaults + parsing)
- branch their orchestration logic on agent type
- add one-off capability detection and custom flows per agent

We need a stable, orthogonal “universal API” layer that allows a consumer to:

1) select an agent backend by identity,  
2) run a standard task contract, and  
3) consume a unified event stream,  
while still allowing agent-specific capabilities without distorting the core API.

## Goals

- Provide a single Rust crate that exposes a unified async “run” contract across many agent CLIs.
- Make agent selection an input (not a type-level fork) for common operations.
- Make capability discovery explicit and queryable at runtime.
- Support extensions without breaking the core contract (agent-specific ops live behind capabilities).
- Preserve existing wrapper crates (`codex`, `claude_code`) as stable, independently usable libraries.

## Non-Goals

- Wrapping interactive/TUI modes for upstream CLIs (universal API targets headless flows only).
- Replacing `wrapper_events` with a new ingestion boundary (it remains the shared ingestion primitive).
- Defining a Substrate-style envelope or correlation model in this repo.
- Guaranteeing perfect semantic parity across agents (capabilities differ; the core API must reflect that).

## Original public API design

### Rust API surface

Introduce a new crate:

- `crates/agent_api` (package `unified-agent-api`, Rust crate `agent_api`)

Contract:

- The crate exposes:
  - a stable agent identity type (`AgentWrapperKind`) that is an **open set** (string-backed; supports unknown/future agents)
  - a unified async execution surface (`AgentWrapperGateway` + `AgentWrapperBackend` + `AgentWrapperRunHandle`)
  - a unified event envelope (`AgentWrapperEvent`) with a small stable core and an extension payload
  - an explicit capability model (`AgentWrapperCapabilities`) used to gate optional operations
- The crate MUST NOT require consumers to depend directly on `codex`/`claude_code` unless they enable
  the corresponding feature flags.

### Backend selection

- A consumer selects a backend by `AgentWrapperKind` at runtime.
- The universal API does not force a compile-time enum expansion for new agents.

### Capability model

- `AgentWrapperCapabilities` declares:
  - which “core” operations are available (e.g., prompt/run with streaming events)
  - which optional extensions are available (named capabilities, string-backed)
- If an operation is invoked that is not supported, the call fails with a structured
  `UnsupportedCapability { agent_kind, capability }` error (not a panic, not a silent no-op).

### Event stream contract

The event stream is a unified, minimal contract:

- Each event includes:
  - `agent_kind` (string-backed identity)
  - `kind` (TextOutput/ToolCall/ToolResult/Status/Error/Unknown)
  - `channel` (optional; best-effort)
  - stable core payload fields:
    - `text` (for `TextOutput`)
    - `message` (for `Status` and `Error`)
  - `data` (optional `serde_json::Value` for bounded, agent-specific structured payload)
- The universal contract does not require identical tool payload schemas across agents.
- Agent-specific structured payload is permitted only in `data` and must be bounded and safe-by-default; v1 forbids raw backend line capture (see Security).

### Defaults and environment isolation

- The universal API MUST NOT mutate the parent process environment.
- Per-run environment overrides are passed only to the spawned backend process.
- Timeouts are explicit:
  - if unset, backend defaults apply (wrapper crate defaults remain the source of truth)

## Architecture Shape

### Components

- `crates/agent_api`:
  - Core types/traits:
    - `AgentWrapperKind` (open set identity)
    - `AgentWrapperCapabilities`
    - `AgentWrapperRunRequest` (core request with extension options)
    - `AgentWrapperEvent` (unified event envelope)
    - `AgentWrapperBackend` (trait)
    - `AgentWrapperGateway` (backend registry + routing)
  - Feature-gated backends (no default features):
    - `agent_api/codex` feature: backend implemented via `codex` crate
    - `agent_api/claude_code` feature: backend implemented via `claude_code` crate
  - Optional runtime support feature:
    - `agent_api/tokio` feature for tokio-backed streaming utilities (if needed)

### End-to-end flow

- Inputs:
  - `AgentWrapperKind`
  - `AgentWrapperRunRequest` (core request + optional extension options)
- Derived state:
  - backend resolution (`AgentWrapperGateway`)
  - capability validation (`AgentWrapperCapabilities`)
- Actions:
  - spawn backend wrapper client (`codex` or `claude_code`) and start the run
  - map backend-specific events into `AgentWrapperEvent`
- Outputs:
  - `AgentWrapperRunHandle`:
    - `events` stream of `AgentWrapperEvent`
    - `completion` future for the final result

## Sequencing / Dependencies

- Sequencing entry: `.archived/sequencing.json` → add a new track
  sourced by this ADR under `.archived/project_management/next/unified-agent-api/`.
- Dependencies:
  - Reuses `wrapper_events` patterns (feature-gated adapters, normalized event kinds).
  - Adding the facade must preserve direct use of `codex` and `claude_code`.

## Security / Safety Posture

- Fail-closed rules:
  - Unsupported operations return `UnsupportedCapability` errors.
  - If backend resolution fails (unknown agent kind with no registered backend), return a structured
    `UnknownBackend` error.
- Secret handling:
  - The universal API does not retain or emit raw backend output in v1.
  - v1 MUST NOT retain or emit raw backend lines.
    - Definition: “raw backend lines” means unparsed stdout/stderr line capture from the spawned CLI
      process.
- Observability:
  - Events must carry `agent_kind`.
  - Correlation ids (when needed) MUST be carried only in bounded, backend-specific structured payloads (`AgentWrapperEvent.data`), not as a universal v1 field.

## Validation Plan (Authoritative)

### Tests

- Unit tests (in `crates/agent_api`):
  - backend registry routing and unknown-backend errors
  - capability gating behavior (supported vs unsupported)
  - event mapping invariants (kind/channel presence rules)
- Integration tests:
  - “sample/fixture” runs that do not require installed binaries (mirror the existing approach used
    by wrapper examples/fixtures where applicable).

### Manual validation

- Manual playbook will be created under `.archived/project_management/next/unified-agent-api/` once the
  ADR is accepted and the triad feature scaffold exists.

## Rollout / Backwards Compatibility

Introducing the facade required no migration for direct wrapper users. Once
published, the facade and wrappers share the same compatibility boundary.
Within a compatible release line, preserve their public APIs and documented
behavior. Review incompatible changes against the published packages, check
the applicable contracts and document the migration in the
[changelog](../../CHANGELOG.md). The [release policy](../crates-io-release.md#pre-10-reading-of-adr-0005)
sets the required version step.

For 0.4.0, callers of the facade must update matches and struct literals, expect
failed runs as errors, and choose time limits, project settings and sandbox
behavior where the new defaults don't fit. The changelog lists them. Direct Codex
callers must update matches on errors, events and items, handle the new
advisory thread event and unknown events, and supply defaults for new override fields. The
[parser contract](../specs/codex-thread-event-jsonl-parser-contract.md) still
governs record handling. Direct Claude Code callers can continue reading the
stream after dropping completion. Cancellation on pending completion drop
requires the explicit custody API. Both wrappers remain usable independently.

## Decision Summary

- This ADR is intentionally self-contained: this repo’s existing ADR set does not use a separate
  Decision Register pattern. If the universal API work expands into multiple competing designs, a
  feature-local `decision_register.md` will be introduced under
  `.archived/project_management/next/unified-agent-api/`.
