# Codex Streaming Exec Contract (v1)

Status: **Normative**  
Scope: live streaming via `codex::CodexClient::stream_exec*` / `stream_resume*` / `stream_fork*`

## Normative language

This document uses RFC 2119-style requirement keywords (`MUST`, `MUST NOT`, `SHOULD`).

## Purpose

Define a **zero-ambiguity** contract for the Codex crate’s *live streaming* APIs,
specifically around:

- when runtime driver tasks begin executing
- how `timeout` is interpreted for streaming handles
- how termination is requested and observed

This contract is intentionally scoped to the `codex` crate’s streaming runtime behavior. It does
not define cross-backend universal semantics; see `docs/specs/unified-agent-api/run-protocol-spec.md`
for the `agent_api` run lifecycle rules.

## `agent_api.config.model.v1` mapping (pinned)

The model-selection extension key is owned by:

- `docs/specs/unified-agent-api/extensions-spec.md`

When `extensions["agent_api.config.model.v1"]` is accepted for a Codex exec, resume or fork run, the
Codex streaming wrapper MUST:

- emit exactly one `--model <trimmed-id>` pair,
- use the effective trimmed model id from the universal extension contract, and
- omit `--model` entirely when the key is absent.

Placement rules (pinned):

- The pair MUST appear after any wrapper-owned CLI overrides have been applied.
- The pair MUST appear before capability-guarded `--add-dir` emission.
- Resume and fork runs MUST preserve the same effective model id that a fresh exec run would emit; the
  wrapper MUST NOT silently drop an accepted model id on `stream_resume` or `stream_fork`.

Verification linkage (pinned):

- The SEAM-3 Codex mapping verification plan MUST include an argv-layout assertion proving these
  placement rules end to end:
  wrapper-owned CLI overrides first, then exactly one `--model <trimmed-id>` pair, then any accepted
  capability-guarded `--add-dir` emission.
- That verification MUST cover both fresh exec and resume flows so a resume-specific reordering or
  omission cannot drift from the normative contract.

Exclusion rules (pinned):

- This key MUST NOT, by itself, authorize any additional Codex CLI override beyond `--model`.
- Runtime rejection of the accepted model id remains backend-owned and MUST follow the safe
  `AgentWrapperError::Backend` translation requirements from
  `docs/specs/unified-agent-api/extensions-spec.md`.

Runtime rejection parity (pinned):

- If an accepted `agent_api.config.model.v1` value is rejected after the Codex streaming wrapper
  has already returned a run handle and the consumer-visible events stream is still open, the
  driver MUST emit exactly one terminal `AgentWrapperEventKind::Error` event carrying the same
  safe/redacted `message` that later appears in
  `AgentWrapperError::Backend { message }`, then close the stream.
- The completion error payload and the terminal error event MUST therefore carry byte-for-byte
  identical safe/redacted text for the rejection so downstream orchestrators can compare them
  deterministically.
- This event/completion parity requirement is owned by
  `docs/specs/unified-agent-api/extensions-spec.md`
  (`agent_api.config.model.v1`, "Runtime rejection behavior (v1, normative)").

## Effort, safety level, project switch and custom settings (pinned)

- `agent_api.config.effort.v1` is passed as `--config model_reasoning_effort="<word>"`. Through the shared
  API the wrapper MUST NOT add an effort, reasoning summary or verbosity of its own.
- `agent_api.exec.safety_level.v1` sets the approval policy to `never`. `full_access` is passed as
  `--sandbox danger-full-access`. The other two are passed as a permission profile, see "Safety levels and
  saved rules".
- `docs/specs/codex-custom-settings-contract.md` owns the rest. The lookup of the last session MUST get the
  same settings as the run that follows it.

## Safety levels and saved rules (pinned)

Codex saves rules in `rules/*.rules` in its home, in a trusted project and in `/etc/codex`. With `--sandbox`, a
command whose every part an allow rule matches runs **outside** the sandbox, also with `read-only`.

The safety levels `read_only` and `workspace_write` MUST keep such a command inside, on new, resumed and forked
runs. In the codex crate `CodexClientBuilder::enforce_sandbox(true)` does this for `stream_exec*`,
`stream_resume*` and `stream_fork*`, the custody methods included. Other methods of a client with this option
that could run the model MUST fail.

**What the run gets**, in place of `--sandbox`, as the last two `--config`:

```text
--config default_permissions="unified_agent_api"
--config permissions.unified_agent_api={ extends = ":read-only", filesystem = { "/unified-agent-api/no-such-path" = "deny" } }
```

- `workspace_write` extends `:workspace`. Codex keeps a command inside when the profile denies some path. That
  path does not exist, so nothing else changes. Codex does not document this effect.
- Extra folders stay `--add-dir`. With `read_only` they are not writable, as before.
- For `workspace_write` the user's own `sandbox_workspace_write` still counts. Its `writable_roots`,
  `network_access`, `exclude_slash_tmp` and `exclude_tmpdir_env_var` go into the profile, as Codex reads them
  only for `--sandbox`.
- Commands see `CODEX_PERMISSION_PROFILE` in their environment. Access is otherwise the same as with
  `--sandbox`: working folder, `.git`, `.codex`, `.agents`, `/tmp`, `$TMPDIR`, home and network.

**The question before the run.** One `codex app-server`, a process of the run with the same settings, folder and
environment, is sent `config/read` and `configRequirements/read`. It opens no session. The run MUST fail with
`the sandbox cannot be enforced: <reason>` (`NotStarted`), and MUST NOT fall back to `--sandbox`, when:

- an administrator's `allowed_sandbox_modes` lacks the mode, or `allowed_permission_profiles` is set and does not
  allow `unified_agent_api`. Codex would put a profile that rules can open in its place. An administrator can
  allow the profile by that name;
- the effective profile is not exactly the one above, because a managed setting, the user or a trusted project
  sets `default_permissions` or a profile of the same name;
- `sandbox_workspace_write` has a setting that is not named above, or Codex does not answer.

The crate also refuses, before any program: a sandbox mode other than these two, an approval policy other than
`never`, `approve_for_me`, `full_auto`, the bypass option, `--profile`, `--remote`, `--worktree`,
`ignore_user_config`, and a caller's own `default_permissions`, `permissions`, `profile`, `sandbox_mode` or
`sandbox_workspace_write`. The shared API refuses these settings already, see `codex-custom-settings-contract.md`.

A time limit of the shared API covers the question and the run together. In the crate each gets the client's own.

**What is covered:** commands the model runs with Codex's `exec_command` tool, those of its sub-agents
included. `apply_patch` never took an allow rule into account, and stays inside too.

**What is not:**

- MCP servers, `notify`, hooks and sign-in commands. They run outside the sandbox at every level.
- Runs without a safety level, with `backend.codex.exec.sandbox_mode`, with `full_access` or with external
  sandbox. They ask nothing and are started as before, so allow rules count for the first two.
- Runs with noninteractive false.
- A setting that changes between the question and the run.

Rules that forbid a command hold everywhere. `agent check codex` tests allow and forbid rules on all three kinds
of run, and the access. The limits of an administrator were tested by hand with 0.156.1 on Linux, from files in
`/etc/codex`. Limits from a cloud account or from macOS device management were not tested.

## Failures Codex reports itself (pinned)

- A stream `error`, an error item (started, updated or completed) and a failed item of no known tool
  kind each become one `AgentWrapperEventKind::Error` event on channel `error` with the fixed
  `message` `"codex stream error (details redacted)"`. Codex's own message and code MUST NOT be
  passed on.
- What the backend concludes from such a failure (a missing session, a rejected model or folder) MUST
  be decided from the original before it is redacted.
- When Codex exits badly, the backend MUST first read everything it printed, and then fail the run. The
  last `error` or `turn.failed` decides the reason. An earlier one is a failure Codex got over:

  | Reason | What Codex 0.156.1 says | `message` |
  |---|---|---|
  | `SignIn` | `401 Unauthorized`, or that the user has to sign in again | `"codex backend error: sign-in refused (details redacted)"` |
  | `UsageLimit` | `hit your usage limit`, or `Quota exceeded` | `"codex backend error: usage limit reached (details redacted)"` |
  | `RejectedModel` | `model_not_found` | `"model rejected by runtime"` |
  | `Crashed` | Nothing: it was killed, or reported no failure and every line could be read | `"codex exited non-zero: <status> (stderr redacted)"` |
  | `Other` | Anything else | the same |

  There is no code on this route, so the text decides. `agent check codex` compares it with the real program.

## A line nobody can read (pinned)

A line that is no text, no JSON or has no `type` becomes one Error event and adds one to `lost_events`.
Reading goes on with the next line, and the final answer and usage are kept. If the lost line was
`thread.started` or `turn.started`, later events do not say what they belong to: they arrive as `Unknown`,
and `usage` is `None`.

## Token usage (pinned)

`turn.completed` carries `usage` with `input_tokens`, `cached_input_tokens`, `output_tokens` and
`reasoning_output_tokens`. They become `AgentWrapperCompletion.usage`, and it is `None` when one is missing.
Codex counts the whole session here and says nothing of what it held before. A new session therefore covers
`Run`, and a resumed or forked one covers `Session`: the counts of a fork include those of the session it
began with. The tokens of sub-agents are not included.

## `agent_api.exec.add_dirs.v1` mapping (pinned)

The add-dir extension key is owned by:

- `docs/specs/unified-agent-api/extensions-spec.md`

When `extensions["agent_api.exec.add_dirs.v1"]` is accepted for a Codex exec, resume or fork run, the
Codex streaming wrapper MUST:

- emit one repeated `--add-dir <dir>` pair per normalized unique directory,
- preserve the normalized unique directory order from the universal extension contract, and
- omit `--add-dir` entirely when the key is absent.

Placement rules (pinned):

- For `stream_exec*`, `stream_resume*` and `stream_fork*`, the effective argv layout for accepted model/add-dir
  inputs MUST remain: wrapper-owned CLI overrides first, then exactly one `--model <trimmed-id>`
  pair when present, then repeated `--add-dir <dir>` pairs when present.
- Any accepted `--model <trimmed-id>` pair MUST appear before the first emitted `--add-dir`.
- The wrapper MUST NOT reorder the normalized directory list while emitting the repeated pairs.
- Fresh exec, resume and fork runs MUST emit the same effective repeated `--add-dir <dir>` sequence for
  the same normalized directory list; the wrapper MUST NOT silently drop accepted directories on
  `stream_resume` or `stream_fork`.

Exclusion rules (pinned):

- This key MUST NOT, by itself, authorize any additional Codex CLI override beyond the repeated
  `--add-dir` pairs.
- Runtime rejection of the accepted directory list remains backend-owned and MUST follow the safe
  `AgentWrapperError::Backend` translation requirements from
  `docs/specs/unified-agent-api/extensions-spec.md`.

## Forks (pinned)

A fork is one `codex exec`, like a new or a resumed run. `CodexClient::stream_fork_with_env_overrides_custody`
starts it with the same process owner as `stream_exec_with_env_overrides_custody` and
`stream_resume_with_env_overrides_custody`. The shared API adds the lookup for the last session, and nothing else.

**The command.** `exec fork` itself takes neither `--sandbox` nor `--add-dir`, so every option comes before the
word `fork`:

```text
codex [--config <name>=<value>]... <safety> exec --color never --skip-git-repo-check --json
      [--model <id>] [--add-dir <folder>]... --output-last-message <file> fork <session id> -
```

| What was asked for | `<safety>` |
|---|---|
| nothing | `--ask-for-approval never --sandbox workspace-write` |
| `read_only`, `workspace_write` | `--ask-for-approval never`, and two more `--config`, see "Safety levels and saved rules" |
| `full_access` | `--ask-for-approval never --sandbox danger-full-access` |
| external sandbox | `--dangerously-bypass-approvals-and-sandbox` |

- `--config` comes in this order: `approval_policy="never"` (not with external sandbox), then
  `model_reasoning_effort`, `projects` and the caller's own settings, sorted by name, then the two of the safety
  level. `projects` is always there.
- The prompt goes to stdin with one line break after it.
- A new run is the same command without `fork <session id> -`. A resumed one has `resume` for `fork`.

**Before the run.** Extra folders make the wrapper ask what this Codex can do: `--version`,
`features list --json`, `features list` and `--help`, each a process of the run. For the last session one
`codex app-server` lists the sessions, as described below for resume. The safety levels `read_only` and
`workspace_write` make it ask one `codex app-server` what applies. Nothing else is started.

**Environment and files.** The process gets the environment of the caller's process, the host's and the
request's values, `CODEX_HOME` when the host set one, and `CODEX_BINARY`. Its working folder is the request's.
`<file>` is a new name in the temporary folder of the caller's process, not of the request. Codex writes the
last answer there and the wrapper does not delete it.

**The new session.**

- `thread.started` is the first event. It names the new session, and the caller gets the session handle with
  it, before the model answers. If Codex reports the session that was to be forked, the run MUST be stopped and
  fail with `codex continued the session instead of forking it`.
- The forked session is not changed and can still be resumed or forked, and so can the new one.
- The fork takes over what was said and nothing else. Folder, safety level and extra folders are those of the
  request. Model and effort are those of the request, then of the host's configuration, then of Codex's
  settings, never those of the forked session.
- An id that names no session fails with `session not found`. One that is blank or starts with `-` MUST NOT
  reach Codex. Codex also takes the name a user gave a session.
- When there is no last session the run fails with `no session found`, and no new one is started.

**The end.** Time limit, cancellation, settlement and process observations are those of a new run. With a
lookup, its process is reported before the run's own.

`agent check codex` runs all its checks of a new run with forks too.

## Runtime semantics (v1, pinned)

### Spawn + driver start (pinned)

When a `codex::CodexClient` streaming method (e.g. `stream_exec`, `stream_resume`,
`stream_exec_with_env_overrides`) returns `Ok(...)`, the wrapper MUST:

- have already spawned the underlying `codex exec --json ...` process (or equivalent), and
- have started the internal driver tasks responsible for:
  - reading stdout (JSONL) and producing the typed event stream, and
  - waiting for process exit and producing the completion outcome.

Critically: starting and driving those tasks MUST NOT depend on the consumer polling/awaiting the
returned `completion` future.

Rationale: downstream orchestrators (e.g. Substrate) commonly drain `events` first and only await
`completion` later. Streaming timeouts and explicit termination must still take effect in that
pattern.

### Internal handoff backpressure (pinned)

If the streaming wrapper inserts an internal task or channel between the Codex event source and the
returned `events` stream, that handoff MUST preserve downstream backpressure.

Concretely:

- the wrapper MUST NOT eagerly drain Codex events into an unbounded in-memory queue ahead of
  consumer polling, and
- slow or absent polling of the returned `events` stream MUST eventually stall upstream event
  forwarding once the bounded handoff is full.

Rationale: live-driver startup is required, but it must remain compatible with the repo’s
bounded-memory posture and the pull-sensitive semantics expected by downstream consumers.

### Timeout semantics (pinned)

`CodexClientBuilder::timeout(...)` MUST be interpreted as a wall-clock bound on the streaming run
starting at handle creation time.

Concretely:

- The timeout countdown MUST start no later than the moment the streaming method returns `Ok(...)`.
- The timeout MUST NOT be delayed until the consumer first polls/awaits `completion`.

If the timeout triggers, the wrapper MUST request best-effort termination of the underlying child
process (e.g., via kill-on-drop and/or an explicit kill request).

### Output held open by others (pinned)

A process that Codex started and left behind can keep Codex's stdout or stderr open. Once Codex has exited,
the wrapper MUST read what is in the pipes and then wait at most one second for their end. It MUST NOT cut
off anything Codex wrote, however slowly the consumer reads.

### Explicit termination semantics (pinned)

For streaming entrypoints that expose a termination handle (e.g., `ExecStreamControl`):

- `ExecTerminationHandle::request_termination()` MUST be idempotent and best-effort.
- A termination request MUST be observed by the streaming driver regardless of whether the consumer
  is polling/awaiting `completion`.
- Once termination is requested, the wrapper MUST request best-effort termination of the underlying
  child process.
- If the consumer continues polling `events`, the `events` stream SHOULD reach finality (`None`)
  once the underlying process has been terminated and stdout has been fully observed/closed.

## Notes / non-goals

- This contract does not require that `completion` implies the `events` stream has been fully
  drained by the consumer.
- This contract does not supersede the universal `agent_api` completion gating rules (DR-0012);
  `agent_api` is responsible for enforcing those semantics at the universal boundary.


## Unified adapter approval intent on pinned Codex 0.156.1

The unified adapter's initial, resume and fork paths use exec when noninteractive is absent or true,
and retain the existing external-sandbox bypass route. Ordinary exec emits root
`--ask-for-approval never` and explicit `--config 'approval_policy="never"'`. The latter preserves
Never even when native AutoReview configuration removes exec's headless default. The configured
reviewer is unchanged. External bypass retains its existing validation, opt-in and warning and
MUST NOT receive conflicting approval overrides.

A resume or fork on the exec route always names a session id. Codex 0.156.1 answers `exec resume --last`
with a new session, and reports success, when no session matches. So for selector `last` the adapter
first runs one owned `codex app-server` with the run's binary, home, environment and working
directory, selects the last session of that directory as the interactive route does, ends that
process, and then starts `codex exec --json resume <id> -`, or the same with `fork`. A listed session whose own `cwd` is
another directory, or missing, is never selected. If a resuming exec then reports another session id, the
run is stopped and fails. The lookup starts no session and changes
no setting. Without a match the run fails with `no session found` and exec is never started. If the
lookup itself fails, which includes exiting badly, so does the run; it MUST NOT fall back to `--last`.
An id that is blank or starts with `-`, from the lookup or from the caller, MUST NOT reach exec,
which could read it as an option. A Codex without `thread/list`
therefore cannot resume `last`. One time limit covers the whole run, counted from the caller's
request: the checks that extra folders need, the lookup, the start of exec and exec itself. Nothing
begins once it has passed, and whatever was running is gone before the timeout is reported. Every
other streaming run counts its timeout from the start of exec's process, except that with the safety levels
`read_only` and `workspace_write` it counts from the caller's request too. Cancellation stops the
lookup, and process observations report its process before the run's own. An id that names no
session, including one that disappears after the lookup, is recognised by Codex's `no rollout found`
as well as by its earlier wording.

With `agent_api.exec.non_interactive=false`, initial/resume use one owned native app-server process:
`thread/start` or `thread/resume`, followed by `turn/start`. A fork then uses `thread/fork` followed by
`turn/start`, and only then. No failed native operation falls back to exec, creates a new session on resume failure,
or substitutes another approval policy. Handler registration alone does not change routing.

Explicit `never`, `on-request`, `untrusted` and the pinned granular object are forwarded unchanged
at thread and turn start. Absent policy remains absent, preserving native defaults and reviewer
selection through the existing home/configuration environment, with one exception.

**The exception.** Codex takes an absent policy from the project's trust: `untrusted`, which asks before most
commands, or `on-request`. While `agent_api.exec.project_settings.v1` is off, this backend marks the project as
untrusted. That is a choice about settings and MUST NOT change approvals. So the adapter MUST send `on-request`
at thread and turn start when all of these hold, and otherwise nothing:

- the run is interactive, starts a new session, and names no approval policy and no safety level. A resumed
  or forked session keeps the policy saved with it;
- the project switch is off, so the mark is this backend's;
- Codex reports no `approval_policy` from any setting. The project's own does not count, because its settings
  are off;
- no source but this backend marked as untrusted the working folder or, when that has no mark, the
  repository's root (in a git worktree the main checkout's). Such a mark counts in every spelling of the
  folder. `config/read` with `includeLayers` lists the marks by source;
- `configRequirements/read` does not exclude `on-request`.

When one of these cannot be read for certain, nothing is sent and Codex's stricter rule stays. The reviewer
is not changed (tested with `approvals_reviewer`).

Granular policy requires boolean
`sandbox_approval`, `rules`, and `mcp_elicitations`; optional boolean `request_permissions` and
`skill_approval` preserve native false defaults, including explicit false. Unknown/malformed fields
are rejected. Noninteractive true still rejects any explicit policy other than Never. Historical
`on-failure` remains accepted by validation but returns a truthful redacted native unsupported-policy
error on this pinned runtime. It is never aliased to another policy.

The native route preserves request-over-backend model precedence, working directory and environment/home precedence, deterministic last/id selection, session handles,
actual completed assistant final text, event bounds and completion after cleanup. Explicit zero
timeout disables the deadline. The one run deadline includes initialization, config reads, selection,
thread/turn acceptance, callbacks and execution. Cancellation and process cleanup do not depend on
consumer event polling.

For initial/resume, the native process receives the selected `sandbox_mode` as a startup config
override. `config/read` for the effective absolute cwd and `configRequirements/read` supply the
native current configuration. The adapter supplies the complete `runtimeWorkspaceRoots` at thread
start/resume, including when no additional directories were requested. Its ordered, first-occurrence
deduplicated vector is `[cwd] + normalized requested add_dirs + legacy ambient writable_roots`,
with the last term included only when both native `default_permissions` and requirements
`allowedPermissionProfiles` are absent or null. These predicates mirror the pinned runtime's
explicit legacy sandbox override and profile selection; native Codex still enforces permissions.
Malformed configuration fails safely. Roots are not filesystem-canonicalized, dropped, or confused
with an incremental `runtimeWorkspaceRoots` alias. Supplying the current complete vector also
prevents resume from restoring an obsolete persisted root vector.

See the [native interaction contract](codex-interaction-contract.md) for callback ownership,
file-change context, structured responses, limits and refusal. The transport of a fork
with noninteractive false is defined by the [app-server contract](codex-app-server-jsonrpc-contract.md).

Migration: callers setting noninteractive false now receive app-server defaults instead of exec's
implicit Never. Set an explicit supported native policy when that intent matters, and register an
application handler if client interaction is expected. Existing default/unattended and external
bypass callers retain their routes. No approval UI or policy evaluator is supplied by UAA.

These adapter translation requirements do not qualify support depth. Source-bound fixtures and
isolated offline configuration observations do not prove successful model execution, real native
approval execution or independent adequacy.
