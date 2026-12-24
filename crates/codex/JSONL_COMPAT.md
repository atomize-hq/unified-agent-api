# JSONL Compatibility (Codex CLI parity)

Status: **Normative**  
Scope: normalization semantics for `ThreadEvent` JSONL parsing (streaming + offline)

This crate consumes Codex CLI `--json` output as a JSONL stream (one JSON object per stdout line).
The streaming APIs `CodexClient::stream_exec` and `CodexClient::stream_resume` yield a stream of
`Result<ThreadEvent, ExecStreamError>`.

This document is the single source of truth for **normalization behavior**. It applies to:

- Live streaming parsing (`stream_exec`, `stream_resume`)
- Offline JSONL log parsing APIs (ADR 0005)

## Normative language

This document uses RFC 2119-style requirement keywords (`MUST`, `MUST NOT`).

## Goals
- Prefer typed `ThreadEvent` parsing for ergonomics.
- Tolerate upstream drift (field renames, nesting changes, missing context) via normalization and
  unknown-field capture.
- Do not terminate the entire stream on the first malformed/unrecognized line when it is possible
  to continue.

## Line handling (normative)

- Parsers MUST ignore empty / whitespace-only lines (no events emitted for them).
- Parsers MUST tolerate Windows CRLF JSONL logs by trimming a single trailing `\r` from each line
  prior to JSON parsing (i.e., parse the logical line content, not the line ending).
- Parsers MUST NOT apply a full `.trim()` before JSON parsing. JSON parsing already tolerates
  leading/trailing whitespace, and preserving the original bytes improves debugging/audit fidelity.

## Normalization (what + when)

Normalization is applied to every non-empty JSONL line before attempting to deserialize it into
`ThreadEvent`. It is heuristic-driven (based on which fields are present/missing), not gated on an
explicit Codex CLI version.

### Event type aliases
The parser accepts multiple upstream names for the same typed variants:
- `thread.started` and `thread.resumed` → `ThreadEvent::ThreadStarted`
- `item.started` and `item.created` → `ThreadEvent::ItemStarted`
- `item.delta` and `item.updated` → `ThreadEvent::ItemDelta`

### Startup metadata notice

Immediately after a parsed `thread.started` or `thread.resumed`, Codex 0.156.1
can emit the following advisory before any turn exists.

```json
{"type":"item.completed","item":{"id":"item_0","type":"error","message":"Model metadata for `gpt-6.1-terra` not found. Defaulting to fallback metadata; this can degrade performance and cause issues."}}
```

Only the first subsequent nonempty record is eligible. The field set, item ID,
types and wording must match. The model slug may vary within `[A-Za-z0-9_./:-]+`.
Extra or duplicate fields disqualify the record. A malformed record consumes
the opportunity. All other inputs follow the ordinary parser rules.

The parser emits `ThreadEvent::ModelMetadataFallback` without an ID, raw
message or turn transition. Its serialized marker is output only. A native
event cannot claim that marker directly. The notice cannot settle a turn.
Display of parse and normalization errors includes the category and byte
count. Their underlying fields can contain private input.

### Context inference (thread/turn ids)
The stream maintains the most recently observed `thread_id` and `turn_id`:
- If a `turn.*` or `item.*` event is missing `thread_id` and a prior `thread.started`/`thread.resumed`
  established context, the missing `thread_id` is filled from context.
- If an `item.*` event is missing `turn_id` and a prior `turn.started` established context, the
  missing `turn_id` is filled from context.
- If `turn.started` is missing `turn_id`, a synthetic id `synthetic-turn-N` is generated.

Additional context rules (normative):
- When a `thread.started` or `thread.resumed` event is observed, parsers MUST:
  - set the current thread context to that `thread_id`, and
  - clear any existing current turn context (a new `turn.started` establishes the next one).
- Synthetic `turn_id` generation MUST use a monotonic counter scoped to the parser instance and MUST
  NOT reset on `thread.started` / `thread.resumed`. The counter resets only when the parser itself
  is reset (e.g., a fresh parser instance).

### Item envelope normalization
For `item.*` events, older Codex CLI versions may nest item fields under `{"item": {...}}`. The
parser normalizes by:
- Moving fields from `item` to the top level.
- Renaming `item.type` → `item_type`.
- For text-shaped items (`agent_message`, `reasoning`), wrapping legacy `content: "<string>"`
  payloads into the typed `{"text": "<string>"}` form expected by `TextContent`.
- If `item_type` is `file_change`, `web_search`, `todo_list`, `collab_tool_call` or `error` and
  `content` is missing, moving that type's own fields into `content`: `changes`; `query`, `action`,
  `results` and the status; `items`; `tool`, `sender_thread_id`, `receiver_thread_ids`, `prompt` and
  `agents_states`; `message` and `code`.
- If `item_type` is command-shaped and `content` is missing, synthesizing `content` from legacy
  fields like `text`, `command`, `aggregated_output`, `exit_code`, and `stderr`.

Item status: when the CLI sends none, `ItemSnapshot.status` MUST follow the event, so it is `Completed`
for `item.completed` and `InProgress` for `item.started`. Codex 0.156.1 sends none for web searches, to-do
lists and messages. A status that the CLI did send MUST NOT be overridden. `declined` is `ItemStatus::Declined`; a word this
crate does not know is `ItemStatus::Unknown`.

Codex 0.156.1 prints two `id` keys in one web search item. The last one is used. It is the same in the
started and the completed line, so both have the same `item_id`.

For delta-shaped item events (`item.delta` / `item.updated`), if `delta` is absent but `content` is
present, `content` is treated as the delta payload (`content` → `delta`).
For text-shaped deltas, legacy `delta: "<string>"` payloads are wrapped into
`{"text_delta": "<string>"}` for `TextDelta`.

### Field aliases
Common legacy field names are accepted during deserialization:
- `item_id`: `item_id` or `id`
- text deltas: `text` or `text_delta`
- command/file output: `aggregated_output` / `output` → `stdout`; `error_output` / `err` → `stderr`
- file change: `file_path` → `path`; `patch` → `diff`
- MCP tool call: `server` → `server_name`; `tool` → `tool_name`
- to-do step: `title` → `text`

## Unknown field capture
Many event/payload structs include an `extra: BTreeMap<String, serde_json::Value>` field annotated
with `#[serde(flatten)]`. Any fields not understood by the typed schema are preserved there (rather
than dropped silently) so callers can inspect or forward them.

## Unknown events

Valid JSON with a `type` MUST become an event, never an error:

- An unknown `type` becomes `ThreadEvent::Unknown { event_type, raw }`.
- An unknown item type becomes `ItemPayload::Unknown { item_type, raw }` or
  `ItemDeltaPayload::Unknown`, in the ordinary item event and with its id. Without an item id, or
  without a known thread and turn, it becomes `ThreadEvent::Unknown`.
- A known type in a shape the parser cannot read is kept in the same way. So is one that needs a thread
  or turn no earlier line named. `is_known_type` tells it from a new type.

`raw` holds the JSON as the CLI printed it and can contain private input. An unknown event is kept, so it is
not a lost event. It is never evidence that a turn or a run succeeded or ended.

## Error surfacing and stream behavior
- Each non-empty JSONL line produces exactly one parse outcome:
  - Success: a `ThreadEvent` when the line is JSON with a `type`, known or not.
  - Failure: an `ExecStreamError` when the line is not JSON, or has no `type`.
- Malformed lines do not stop the stream; subsequent lines are still read and emitted
  when possible.
- The stream can still terminate early for transport-level issues (e.g., stdout read failures or the
  Codex process exiting).
