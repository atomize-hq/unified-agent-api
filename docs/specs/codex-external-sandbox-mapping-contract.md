# Codex External Sandbox Mapping Contract (v1)

Status: **Normative**  
Scope: concrete Codex backend mapping for the dangerous universal extension key
`agent_api.exec.external_sandbox.v1` across every kind of run (new / resume / fork).

## Normative language

This document uses RFC 2119-style requirement keywords (`MUST`, `MUST NOT`, `SHOULD`).

## Purpose

The Unified Agent API extensions registry owns the schema, defaults, and cross-key validation for
`agent_api.exec.external_sandbox.v1`:

- `docs/specs/unified-agent-api/extensions-spec.md`

This document defines the **Codex backend-owned**, testable mapping from an accepted
`agent_api.exec.external_sandbox.v1 == true` request into
the arguments of `codex exec`, whether it starts, resumes or forks a session.

## Baselines (referenced; not duplicated)

- Key semantics + validation + required warning event:
  - `docs/specs/unified-agent-api/extensions-spec.md`
- The whole command line of each kind of run:
  - `docs/specs/codex-streaming-exec-contract.md` ("Forks")
- Codex crate canonical flag spelling (`--dangerously-bypass-approvals-and-sandbox`):
  - `docs/specs/codex-wrapper-coverage-scenarios-v1.md` (Scenario 0: root flags)

## Preconditions (normative)

When `agent_api.exec.external_sandbox.v1` is requested:

- The key MUST be capability-gated and validated per `extensions-spec.md` (R0 fail-closed).
- The backend MUST remain non-interactive (MUST NOT hang on prompts).
- The request MUST NOT include any `backend.<agent_kind>.exec.*` keys (invalid per `extensions-spec.md`).

This document defines mapping only for the valid case where:

- the backend advertises the capability id, and
- the request passes validation and contradiction checks.

## Mapping (v1, pinned)

When `extensions["agent_api.exec.external_sandbox.v1"] == true` is accepted, the Codex backend
MUST, for new, resumed and forked sessions:

- apply the dangerous safety override by configuring the wrapper as:
  - `codex::CodexClientBuilder::dangerously_bypass_approvals_and_sandbox(true)`
- ensure the spawned argv contains exactly one `--dangerously-bypass-approvals-and-sandbox`.

Exactness (pinned):

- The spawned argv MUST NOT contain any of:
  - `--full-auto`
  - `--ask-for-approval`
  - `--sandbox`

Rationale: the dangerous bypass override collapses approval/sandbox behavior; mixing it with other
exec-policy flags creates ambiguous posture and makes tests non-deterministic.

Unavailable mapping primitive behavior (pinned):

- The backend MUST NOT attempt a fallback mapping (no spawn then retry with different flags).
- If the installed Codex binary rejects the pinned dangerous override, the backend MUST fail the
  run as `AgentWrapperError::Backend { message }` with a safe/redacted `message` (MUST NOT embed raw
  Codex output).

## The lookup of the last session

For selector `last` a resume or a fork first asks one `codex app-server` for the id. That process starts no
session and runs no model, so it gets no approval or sandbox option.
