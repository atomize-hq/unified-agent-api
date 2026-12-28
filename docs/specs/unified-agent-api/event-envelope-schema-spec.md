# Schema Spec — Unified Agent API Event Envelope

Status: Approved  
Approved (UTC): 2026-02-21  
Date (UTC): 2026-02-16

This spec defines the stable schema/invariants for `AgentWrapperEvent`.

This document is normative and uses RFC 2119 keywords (MUST/SHOULD/MUST NOT).

Definition (v1):
- “raw backend lines” means unparsed stdout/stderr line capture from the spawned CLI process.

## Fields (minimum)

- `agent_kind` (string-backed `AgentWrapperKind`)
- `kind` (`AgentWrapperEventKind`)
- `channel` (optional string)
- `text` (optional string; stable for `TextOutput` and `Reasoning`)
- `message` (optional string; stable for `Status` and `Error`)
- `data` (optional JSON value)

## Constraints

- `channel`:
  - optional
  - bounded length: implementation MUST enforce `len(channel) <= 128` (bytes, UTF-8)
  - intended for best-effort grouping (e.g., `"tool"`, `"error"`, `"status"`)
- `text`:
  - bounded: implementation MUST enforce `len(text) <= 65536` (bytes, UTF-8)
  - if a backend produces text larger than the bound, it MUST split it into multiple events of the
    same kind, for `TextOutput` and for `Reasoning` alike, in order, so each event satisfies the
    bound. The pieces joined are the exact text: a split MUST fall between two characters, and
    MUST NOT drop or repeat any. Each piece carries the same `data`
- `message`:
  - bounded: implementation MUST enforce `len(message) <= 4096` (bytes, UTF-8)
- `data`:
  - optional
  - bounded: implementation MUST enforce `serialized_json_bytes(data) <= 65536` (64 KiB)
  - MUST NOT contain raw backend lines in v1
  - MAY contain backend-specific structured payloads when safe and bounded

`serialized_json_bytes(value)` is defined as `serde_json::to_vec(value).len()`.

## Codex JSONL reply metadata

For a completed Codex JSONL agent message, the adapter attaches
`event_class = "reply"` and a `completed_agent_message` object to the
`TextOutput` data. The object carries `schema_version = 1`,
`kind = "completed_agent_message"`, `id_origin = "sdk_normalized"`,
`thread_id`, `turn_id`, `item_id` and the exact message `text`. These IDs
can be inherited or generated. Consumers MUST NOT use them as proof of
identity, delivery or authorization.

When the entire serialized data object exceeds 16,384 bytes, the adapter
keeps the reply class and replaces the nested object with
`{"schema_version":1,"kind":"completed_agent_message_unavailable","reason":"representation_limit"}`.
The ordinary text splitting rules still apply. Reasoning, partial messages
and tool events do not receive this object.

The startup metadata fallback described in
[JSONL compatibility](../../../crates/codex/JSONL_COMPAT.md) maps to a
`Status` event with a fixed notice. It carries no native input or turn outcome.

## Tools facet (structured.v1) (v1, normative)

When a backend advertises capability id `agent_api.tools.structured.v1`, it MUST attach a tools
facet in `AgentWrapperEvent.data` for every event where `kind ∈ {ToolCall, ToolResult}`.

This MUST apply even when the backend would otherwise omit `data`: for `ToolCall` and `ToolResult`
events, the backend MUST set `data = Some({ "schema": "agent_api.tools.structured.v1", "tool": { ... } })`.

This requirement is subject to the existing `data` size bound and enforcement behavior: if the tools
facet would exceed the 64 KiB serialized `data` bound, the backend MUST apply the baseline oversize
replacement (`{"dropped": {"reason": "oversize"}}`).

### Schema

```json
{
  "schema": "agent_api.tools.structured.v1",
  "tool": {
    "backend_item_id": "string|null",
    "thread_id": "string|null",
    "turn_id": "string|null",

    "kind": "string",
    "phase": "start|delta|complete|fail",
    "status": "pending|running|completed|failed|unknown",
    "exit_code": "integer|null",

    "bytes": { "stdout": "integer", "stderr": "integer", "diff": "integer", "result": "integer" },

    "tool_name": "string|null",
    "tool_use_id": "string|null",

    "input": { "text": "string", "truncated": "boolean" },
    "output": { "text": "string", "truncated": "boolean" }
  }
}
```

`input` and `output` are absent unless the run asked for them; see "Contents on request".

### Field rules (v1, normative)

- `tool.kind` is an open set.
- `bytes.*` are integer counts; use `0` when absent/unknown.
- `exit_code` is `integer|null`.
- `phase` says which event this is, and `status` how the call stands. A call that ended without success
  has phase `complete` or `fail` and status `failed`, so a consumer MUST read `status` for the outcome.
- Codex:
  - `status` is the one Codex sent: in progress → `running`; completed → `completed`; failed, declined or
    interrupted → `failed`; any other word → `unknown`. When Codex sends none, it follows the event.
  - `tool_use_id` is the item id, the same in every event of one call.
  - `tool_name` is the tool's name as the model knows it: `shell` for a command,
    `apply_patch` for a file change, `web_search`, `update_plan` for a to-do list,
    `mcp__<server>__<tool>` for an MCP tool, and Codex's own name in snake case for a sub-agent call
    (`spawn_agent`, `wait`). It MAY be `null` only in a `delta` or `fail` event for which Codex names no
    tool; the start of the same call has it.
  - The name MUST be built only from the fields that name the server and the tool, never from arguments,
    results or error text. Dots, hyphens, slashes and other printable characters are kept. A name that is
    empty, longer than 256 bytes or holds a control character is replaced as a whole by `(unusual name)`.
- Claude Code:
  - `status` is `running` for a call, and for its result `failed` or `completed`, as Claude Code says it.
  - `tool_use_id` and `backend_item_id` are the id of the call, the same in both events. `thread_id` and
    `turn_id` are `null`.
  - `tool_name` is Claude Code's own name (`Bash`, `mcp__<server>__<tool>`), under the same rules as above. A
    result names no tool, so it has the name of its call, or `null` when the call's line was lost.
  - `exit_code` is `null` when Claude Code gives no number: for a command in the background, and for a code
    it does not count as a failure, such as 1 of `grep`.
  - A call that is still being written is not told. It comes once, whole.
  - The tools of a sub-agent are told like any other. Its words are `Status` events without text: they are for
    the agent that started it, and are in the result of that call.

Safety (v1, normative):
- The tools facet is metadata-only unless the run asked for contents.
- Without that request `AgentWrapperEvent.data` MUST NOT include raw tool inputs/outputs, raw backend
  lines, diffs/patches, or tool payload JSON. With it, they MUST appear in `tool.input` and
  `tool.output` only. Raw backend lines are never included.

### Contents on request (v1, normative)

A run asks with [`agent_api.tools.contents.v1`](extensions-spec.md). Then:

- `input` is on `ToolCall` events and `output` on `ToolResult` events. A field is absent when the CLI gave
  nothing for it, so its absence is no sign that a tool did or returned nothing.
- `text` is the CLI's text, or JSON when the CLI gave something else.
- Each text is limited by its size inside a JSON string, so that both together stay under the `data`
  bound. A longer one is cut between two characters and has `truncated: true`; nothing is added to it.
- Codex gives:

| Tool | `input` | `output` |
|---|---|---|
| Command | The command line | Its whole output, when it has ended |
| File change | The changed paths and kinds | The same, each with the text of a new or deleted file (`content`), or the diff of a changed one (`unified_diff`) and its new path if it moved (`move_path`). See below |
| Web search | The query | Results, when Codex gives any. 0.156.1 gave none |
| To-do list | The list | The last list |
| Sub-agent | The task given to it | The state of each sub-agent. Its answer comes with a later `wait` call |
| MCP tool | The arguments | The result, or the error |

- Claude Code gives the same, in the same shape, with these differences:

| Tool | `input` | `output` |
|---|---|---|
| File change | All arguments, so also the new text | The path and kind, with the text of a new file (`content`) or the diff of a changed one (`unified_diff`) |
| Web search | The query | The results |
| Sub-agent | The task given to it | Its answer |
| Any other tool | The arguments | What the model was given |

`codex exec` prints only the paths and kinds of a file change. The rest is read from the log Codex keeps of
the session below its home, and only when the run asked for contents. A caller can rely on this:

- An edit gets its own text or none. It is matched by session, time, order and paths. Edits of an earlier
  run of the same session are never given.
- When the log does not have the edit, its paths and kinds are given as before. That is no error. The run
  waits for the log for one second at most, and only once.
- An edit that failed while it was made has a `failed` outcome, and its text is what it was meant to write.
- One limit covers all files of an edit together. A text that was cut is no longer valid JSON.

### Codex private MCP observations (normative)

A trusted consumer MAY opt in per controlled run with
`run_control_with_mcp_observations` and one exact MCP server name. On Codex
exec, resume and fork JSONL, a completed call with arguments, an object result and no
reported error MAY accompany its own `ToolResult` as a private typed value.
The observation MUST use the same ordered, bounded delivery and cancellation
path. Synthetic events, other servers and ordinary
controlled runs MUST NOT carry observations.

The name of the called server and tool is not private: it is in `tool_name` of the generic event, in
observed and in ordinary runs alike. Both kinds of run MUST give the same generic event data, except for
contents on request: in an observed run, `input` and `output` MUST stay absent for every call of the
observed server, also a failed one. A private value is therefore delivered at most once, and never by a
generic event. An ordinary run that asks for contents gets them for every server.

The observation is outside the serialized envelope. Its inputs and results
can contain secrets and MUST NOT be copied to generic events, diagnostics or
logs. Consumers must check their own tool schema, execution context and
permissions. Normalized IDs and a successful tool result alone establish
neither authority nor durable delivery. The wrapper provides no replay or
deduplication guarantee.

### Recommended `tool.kind` values (non-normative)

- Codex built-ins: `command_execution`, `file_change`, `mcp_tool_call`, `web_search`, `todo_list`,
  `collab_tool_call` (a call to a sub-agent)
- Claude Code has the same for its own: `Bash` is a `command_execution`, `Edit`, `Write` and `NotebookEdit` are
  a `file_change`, `WebSearch` a `web_search`, `TodoWrite` and the `Task…` list tools a `todo_list`, and
  `Agent` a `collab_tool_call`
- `tool_use` for every other tool

## Session handle facet (handle.v1) (v1, normative)

When a backend advertises capability id `agent_api.session.handle.v1`, it MUST surface the current
run’s backend-defined session/thread identifier as a small JSON facet.

This facet is emitted:
- once as an early `AgentWrapperEventKind::Status` event `data` payload as soon as the id is known
  and satisfies the field rules below (including the facet-level bound), and
- attached to `AgentWrapperCompletion.data` whenever a completion is produced and the id is known
  and satisfies the field rules below (including the facet-level bound).

### Schema

```json
{
  "schema": "agent_api.session.handle.v1",
  "session": { "id": "string" }
}
```

### Field and emission rules (v1, normative)

- `schema` MUST equal `agent_api.session.handle.v1`.
- `session.id` MUST be a non-empty string after trimming.
- Additional bound (facet-level):
  - `len(session.id) <= 1024` bytes (UTF-8).
  - If violated, the backend MUST omit the facet (MUST NOT truncate, since truncation breaks
    round-tripping for resume-by-id) and SHOULD emit a safe `Status` warning.
- An id that violates the facet-level bound MUST be treated as “not known” for purposes of the
  emission points below (event stream + completion).
- The id MUST come from typed parsed backend events and MUST NOT be derived by parsing raw
  stdout/stderr lines.
- The facet is metadata-only and MUST NOT include raw backend lines.
- The facet says which session a run uses and nothing more. Callers MUST NOT conclude from it that
  the turn was accepted or that the run will succeed, and a run that fails afterwards does not take
  it back.

Emission points:

- Event stream:
  - The backend MUST emit exactly one `AgentWrapperEventKind::Status` event carrying the facet in
    `AgentWrapperEvent.data` once the id is known and satisfies the field rules above (including
    the facet-level bound).
  - If a backend cannot reliably attach the facet to an existing `Status` event, it MUST emit a
    synthetic `Status` event immediately after capturing the id.
- Completion:
  - If the backend produces an `AgentWrapperCompletion` and the id is known and satisfies the field
    rules above (including the facet-level bound), it MUST attach the facet to
    `AgentWrapperCompletion.data`.

## Enforcement behavior (v1, normative)

- If `channel` exceeds the bound, the backend MUST set `channel=None` for that event.
- If `message` exceeds the bound, the backend MUST enforce the following algorithm (ensuring valid UTF-8):
  - Let `suffix = "…(truncated)"`.
  - If `bound_bytes > len(suffix_bytes)`:
    - truncate message to `bound_bytes - len(suffix_bytes)` bytes (UTF-8 safe) and append `suffix`.
  - Else:
    - set `message` to `"…"` truncated to `bound_bytes` bytes.
- If `data` exceeds the bound, the backend MUST replace it with:
  - `{"dropped": {"reason": "oversize"}}`

## Completion payload bounds (v1, normative)

`AgentWrapperCompletion.data` MUST follow the same size limit and enforcement behavior as `AgentWrapperEvent.data`:

- bounded: `serialized_json_bytes(data) <= 65536`
- if oversized: replace with `{"dropped": {"reason": "oversize"}}`

## Kind mapping rules

- Backends map their native event types to the stable kinds.
- If the backend cannot classify an event, it must use `Unknown`.
- `message` of an `Unknown` event names the native type, because nothing else says what it was. The
  name comes from the CLI's output, so a backend MUST pass on only a short, plain identifier and use fixed
  text for any other. Names pass when they have at most 64 characters, all of them letters or
  `_`, `.` and `/`, start with a small letter and have no two capitals in a row. The message says so when
  a known type had an unexpected shape. The native content MUST NOT be passed on.
- An `Unknown` event is kept, so it is not a lost event, and it does not fail a run. Callers MUST NOT take
  it as evidence that a run succeeded or ended.

## Channel suggestions (non-normative)

Recommended channel values when applicable:
- `tool`
- `error`
- `status`
- `assistant`
- `user`

## Safety (normative)

- Backends MUST NOT emit raw line content from upstream processes in v1.
- If a downstream consumer needs raw lines, it MUST capture them at the ingestion boundary itself
  (outside `AgentWrapperEvent.data`), rather than expanding the universal event contract.
