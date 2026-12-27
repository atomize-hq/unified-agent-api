# Run Protocol Spec — Unified Agent API

Status: Approved  
Approved (UTC): 2026-02-21  
Date (UTC): 2026-02-16

This spec defines the lifecycle semantics for `agent_api` runs, event ordering, and completion.

This document is normative and uses RFC 2119 keywords (MUST/SHOULD/MUST NOT).

## Run lifecycle

1. Caller constructs `AgentWrapperRunRequest` and an `AgentWrapperKind`.
2. Caller invokes `AgentWrapperGateway::run(&agent_kind, request)`.
3. `AgentWrapperGateway` resolves an `AgentWrapperBackend` for the `AgentWrapperKind`, otherwise returns `AgentWrapperError::UnknownBackend`.
4. Backend validates required capabilities for the requested operation.
5. Backend starts a run and returns an `AgentWrapperRunHandle`:
   - an event stream
   - a completion result future/value

## Streaming vs buffered events (DR-0001)

- Live streaming is not guaranteed across all agents.
- Backends MUST advertise whether they support live streaming via capabilities.
- Capability meaning (normative):
  - If a backend includes `agent_api.events.live`, the backend MUST be able to emit at least one
    `AgentWrapperEvent` before the underlying process exits for non-trivial runs (i.e., events are not
    purely post-hoc).
  - If a backend does not include `agent_api.events.live`, the backend MAY buffer and emit events
    only post-hoc (after the underlying process exits).
- If a backend does not support live streaming:
  - it may buffer events and emit them post-hoc (after the underlying process exits)
  - it must still preserve event ordering relative to the buffered production

## Relationship between `completion` and the event stream (DR-0012 / v1, normative)

Definitions:

- **Stream finality**: the consumer polls `AgentWrapperRunHandle.events` and receives `None`.
- **Consumer opt-out**: the consumer drops `AgentWrapperRunHandle.events` without draining to `None`.

Rules (pinned):

- If the consumer does **not** opt out (i.e., it keeps `events` alive), `AgentWrapperRunHandle.completion`
  MUST NOT resolve until:
  1) the underlying backend process has exited, and
  2) the consumer-visible `events` stream has reached finality.

- A process that the agent started and left behind can hold the agent's output open. It MUST NOT keep a run
  from ending: once the agent has exited and everything it wrote was read, the backend waits a few seconds at
  most. Codex and Claude Code wait one second. What was left behind goes on.
- If the consumer opts out by dropping `events`, `completion` MAY resolve after (1) without waiting for (2).
  An `Ok` completion MUST still wait until the backend has read all output of the agent, because the last
  line can hold the token counts.

This ensures that if a consumer observes `completion` resolving while still holding `events`, the
consumer-visible stream is final (no late-arriving events).

Backends that buffer events (non-live):
- A backend that buffers events for post-hoc emission MUST ensure those buffered events are emitted
  to the consumer-visible stream before stream finality, except when explicit cancellation closes
  the stream early (see below).

## Ordering guarantees

- Within a single `AgentWrapperRunHandle`, events are emitted in the order produced by the backend mapping.
- No cross-run ordering is implied.

## Slow callers (v1, normative)

- A caller MAY read the events of a run as slowly as it likes. A backend MUST NOT drop an event, or fail
  the run, because the caller has not read yet.
- A backend MUST keep only a bounded number of unread events. When that many wait, it MUST stop reading
  the agent's output until the caller has read some, which can make the agent wait.
- The exception is an agent that does not wait for its reader and would lose output, such as Claude Code. There the
  backend MUST go on reading and hold the unread events in memory.
- Explicit cancellation and the time limit MUST still end the agent's process while events are unread.
- Dropping the `events` stream is no slow reading: the backend goes on reading and discards the events.

## Cancellation semantics (minimum)

- A run is **abandoned** when the caller has dropped its `events`, its `completion` and every clone of its
  `AgentWrapperCancelHandle`. The backend MUST then stop it, in the same way as after `cancel()`.
- While the caller holds any one of them, the run MUST go on. Dropping `events` alone stops nothing.
- The futures from `settlement()`, `process_settlement()` and `disposal_requested()` only watch. They do not
  keep a run alive, dropping them does not stop it, and they still resolve for an abandoned run.
- The rule is the same for a run without a cancel handle (`run(...)`) and for `CodexObservedRunControl`.
- Stopping needs the async runtime of the run. A runtime that is shut down at the same moment may end first.
- Consumers that want to know when the run is over MUST use the explicit cancellation handle
  (`run_control(...)`).

## Explicit cancellation semantics (v1, normative)

When a caller uses `AgentWrapperGateway::run_control(...)`, the returned `AgentWrapperCancelHandle`
provides an explicit cancellation signal that is orthogonal to drop semantics.

- Capability gating:
  - Backends MUST advertise `agent_api.control.cancel.v1` if and only if they support explicit
    cancellation.
  - If a backend does not advertise `agent_api.control.cancel.v1`, `run_control(...)` MUST fail-closed
    with:
    - `AgentWrapperError::UnsupportedCapability { agent_kind, capability }`
    - where:
      - `capability == "agent_api.control.cancel.v1"`, and
      - for the gateway entrypoint, `agent_kind == <requested AgentWrapperKind>.as_str().to_string()`.

- Cancel handle lifetime (orthogonal):
  - `AgentWrapperCancelHandle::cancel()` MUST still function even if the caller drops:
    - `AgentWrapperRunControl.handle.events`, and/or
    - `AgentWrapperRunControl.handle` entirely.
  - If the run has already reached a terminal completion state, `cancel()` is a no-op.

- Consumer-visible event stream behavior after `cancel()`:
  - Once cancellation is requested, the backend MUST:
    - stop forwarding any additional `AgentWrapperEvent` items to the consumer, and
    - close the consumer-visible `events` stream (so the consumer can observe stream finality).
  - Events already successfully forwarded before the backend observes cancellation MAY still be received.
  - Buffered (non-live) events that have not yet been emitted MUST be dropped (MUST NOT be emitted after cancellation).

- Calling `AgentWrapperCancelHandle::cancel()` MUST be idempotent.
- Backends MUST attempt best-effort termination of the underlying backend process when `cancel()`
  is invoked.
- An agent runs commands of its own, and they can go on without it. So on Linux and macOS a backend MUST ask the
  agent to end first (`SIGINT`), and kill it when it has not ended five seconds later. This holds for `cancel()`, the
  time limit and a dropped run.
- On Linux a backend MUST end what an agent left behind when the agent crashed or was killed. The wrappers find it
  by `UNIFIED_AGENT_API_PROCESS`, which they put into the agent's environment. What an agent leaves running when it
  ends by itself stays. On macOS a crash can leave commands behind.

- Completion outcome and precedence (pinned):
  - If cancellation is requested before `completion` resolves (i.e., before it would resolve as `Ok(...)` or `Err(...)`),
    `completion` MUST resolve to:
    - `Err(AgentWrapperError::Backend { message, reason })` where `message == "cancelled"` and
      `reason == Cancelled`.
    This MUST override any backend error completion that would otherwise occur after cancellation is requested.
  - If `completion` resolves before cancellation is requested, `cancel()` is a no-op and MUST NOT
    change the resolved completion value.
  - If cancellation and backend completion become ready concurrently, cancellation wins (the pinned `"cancelled"` error).

- Completion gating:
  - Explicit cancellation is NOT an exception to the completion/event-stream finality rules above:
    - if the consumer keeps `events` alive, the `"cancelled"` completion MUST NOT resolve until the
      consumer-visible `events` stream is closed (final) and the underlying backend process has exited;
    - if the consumer drops `events`, the `"cancelled"` completion MUST NOT resolve until the underlying
      backend process has exited.

### Optional process observations

Codex and Claude Code control handles expose separate, retained observations.
Polling them never requests cancellation or starts a process.

- `disposal_requested()` signals when an enclosing route can begin disposal.
  This signal alone establishes neither process exit nor successful cleanup.
- `settlement()` reports checked child waits and stdio cleanup. A failed
  settlement remains observable even when cancellation wins the completion race.
- `process_settlement()` returns the acknowledgment and copied process ids,
  primary wait statuses and any recovery wait statuses. An empty list alone
  does not establish that no spawn was attempted. Only the separate positive
  `closed_before_any_spawn` observation establishes that admission closed first.

A failed run ends in an error without a completion. Its exit status is then in the wait statuses of
`process_settlement()`: Codex and Claude Code MUST publish them however the run ended, also after a
non-zero exit. Only a run started with `run_control` has a handle to ask, so `run` does not offer this.

A run can start helper processes before the agent itself: a lookup of the last session, one start of the sandbox, a
question about settings or plugins. They are processes of the run and none of them runs a model. `process_settlement()`
lists them before the agent's own.

An absent observation means the backend supplied no such evidence. These
observations do not establish descendant cleanup, delivery or authority.

## Capability validation timing

Rules (v1, normative):

- Pre-spawn validation (prompt):
  - Backends MUST validate `AgentWrapperRunRequest.prompt` is non-empty (after trimming) before
    spawning any backend process.
  - If the prompt is empty, the backend MUST fail the run with `AgentWrapperError::InvalidRequest`.

- Pre-spawn validation (capabilities):
  - Backends MUST validate required capability ids for the requested operation before spawning any backend process.
  - If validation fails, the operation MUST return the appropriate `AgentWrapperError` and MUST NOT spawn any backend
    process.

- Pre-spawn validation (extensions):
  - Backends MUST validate `AgentWrapperRunRequest.extensions` keys and values before spawning any backend process.

- Error event emission for post-spawn unsupported operations (backend fault):
  - If a backend run reaches a terminal error because the backend cannot honor a capability/extension it previously
    accepted, the backend MUST:
    - resolve `completion` with `Err(...)`, and
    - if (and only if) the consumer-visible `events` stream is still open, emit exactly one `AgentWrapperEventKind::Error`
      event (with a safe/redacted `message`) before closing the stream.
  - If emitting the `Error` event is impossible because the consumer has opted out (dropped `events`) or the stream is
    already closed, the backend MUST proceed without emitting an `Error` event.

## Required completion semantics (v1, normative)

- `AgentWrapperRunHandle.completion` MUST resolve exactly once.
- `Ok` means that the agent finished successfully. Every failed run MUST be an `Err`, a program that exits
  non-zero or is killed included. On success, `completion` MUST contain the underlying process `ExitStatus`.
- The `reason` of `AgentWrapperError::Backend`:
  - A backend MUST give the most exact reason it knows, and `Other` when it knows none. It MUST NOT guess:
    `Crashed` is only for a program that was killed, or that ended badly without reporting why. A
    connection the backend closed itself is no crash.
  - `NotStarted` MUST mean that the prompt was not submitted. A request refused before launch was not
    submitted either. After any other reason the caller has to assume that the prompt may have reached the
    model.
  - A backend MUST NOT submit a prompt a second time by itself.
  - `message` MUST be fixed text or values that cannot hold a secret. An agent's own explanation decides the
    reason and MUST NOT be passed on: it can contain a credential.
- `AgentWrapperCompletion.lost_events`:
  - counts everything the agent printed that nobody could read. Each one MUST also be an
    `AgentWrapperEventKind::Error` event at once. An `Unknown` event was read, and is not counted.
  - MUST be counted until all output has been read, also after the caller stopped reading events.
  - When the agent still finishes, the run stays `Ok` and keeps its final text and its usage, because an
    error would lose both and a second try could repeat what was already done. **`Ok` with `lost_events`
    above zero is not a complete run.** A lost line can be the one that held the usage, or the one that
    later lines refer to.
- `AgentWrapperCompletion.usage`:
  - MUST be `None` when the agent did not report every count. A backend MUST NOT fill a missing count with
    zero, and MUST NOT estimate one.
  - `covers` MUST be `Run` only when the counts hold nothing of earlier runs of the same session, for a
    resumed session and a fork too. A backend that knows what a session used before SHOULD subtract it.
    Otherwise it MUST say `Session`.
  - Tokens of sub-agents are counted only as far as the agent itself includes them in its counts. A
    backend documents what that is.
  - A failed run has no completion and so no usage. That does not mean it used nothing.
- `AgentWrapperCompletion.final_text`:
  - MAY be populated when the backend can deterministically extract a “final” text response.
  - MUST be `None` if the backend cannot do so safely or deterministically.
