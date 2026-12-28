# Changelog

All notable changes to the repository-level Unified Agent API release are documented in this file.

This changelog tracks the root `VERSION` file and uses bare semantic versions (`MAJOR.MINOR.PATCH`).

## [Unreleased]

### Breaking

When upgrading from the published `0.3.7` crates (commit `416c0949`), review
the following source and behavior changes. Consumers of intermediate Git
revisions may have already encountered some of them.

#### Removed backends

- The OpenCode, Gemini CLI and Aider backends are gone, with their
  `opencode`, `gemini_cli` and `aider` features of `unified-agent-api`.
  `unified-agent-api-opencode`, `unified-agent-api-gemini-cli` and
  `unified-agent-api-aider` get no further releases; 0.3.7 stays on crates.io.
  This release publishes four packages instead of seven.

#### `unified-agent-api-codex`

- `CodexError` is now `#[non_exhaustive]`. Downstream matches require a
  fallback arm even after handling `InvalidNonTuiPassthrough`,
  `NonTuiServerRequiresSpawn` and `NonTuiCommandIsNotServer` (otherwise
  `E0004`). Treat unfamiliar errors as failures. Return a fixed diagnostic
  such as `_ => "Codex failed"` because messages can include arguments and output.
- `NonTuiCommand` is new since the published release and is
  `#[non_exhaustive]`. Git consumers matching every known command must now
  include a fallback too. Deny unfamiliar commands in policy checks. The
  supported set returned by `NonTuiCommand::all()` can grow.
- `ThreadEvent` is now `#[non_exhaustive]` and gains `ModelMetadataFallback` and
  `Unknown`. Existing exhaustive matches fail with `E0004` until they have a
  fallback arm. Handle the notice as an advisory status. It never settles a turn.
- Codex's model-metadata fallback notice, when it is the first nonblank record
  after a successfully parsed thread-open event, now parses as
  `ThreadEvent::ModelMetadataFallback`. It used to fail with a missing-turn
  normalization error. A repeat of the notice without turn context still fails.
- `ModelMetadataFallback` serializes as `{"type":"model_metadata_fallback"}`,
  which deliberately does not deserialize as `ThreadEvent`. Do not persist it as
  a native event, and never accept a raw marker as evidence of one. Keep the
  original JSONL under appropriate data controls (it can contain private MCP
  bodies), or store a separate application status record.
- Native flat MCP tool-call completions now parse as typed items with arguments
  and results; they used to fail for missing content. These bodies can hold
  private data, so keep them out of general events and logs.
- `Display` text for `ExecStreamError` parse and normalize errors no longer
  includes the raw line; it reports the category and byte count. Match the
  structured error category instead of the text. Error fields can still hold
  private data, and `RolloutJsonlError` still includes the raw line in its
  `Display` text.
- `CliOverrides` and `CliOverridesPatch` each have three new public fields:
  `approve_for_me`, `no_daemon` and `worktree`. Complete struct literals fail
  with `E0063`. Both types implement `Default`, as they did in 0.3.7, so use
  `..Default::default()` or set the fields to `FlagState::Inherit`. Patterns
  that destructure them need `..`.
- App-server transport: the JSON-RPC reader stops at malformed JSON and rejects
  app-server frames over 1 MiB, and raw app-server stdio is no longer mirrored.
- `CodexAppServer` loses `start_experimental`, `thread_fork`, `turn_start_v2` and
  `select_last_thread_id`, with `ThreadForkParams`, `ThreadForkResponse`,
  `ForkedThread`, `TurnStartParamsV2`, `UserInputV2` and `METHOD_THREAD_FORK`.
  Nothing used them any more. `with_capabilities` with
  `{"experimentalApi": true}` replaces the first, and `codex exec fork` forks a
  session.
- Users of intermediate Git revisions: the interactive app-server connection is
  gone, with `AppServerMessage`, `AppServerMessageStream`, `AppServerRequest`
  and what belongs to them, and so are the `spawn_*` constructors, the
  `config_read*` calls and the `*_v2` and `*_v3` thread and turn calls.
  `initialize` is private, because every constructor calls it.
- `CodexAppServer` shutdown closes stdin and waits for the process to exit,
  forcing cleanup after a two-second grace period.
- Ordinary MCP server shutdown still sends the shutdown request and queues the
  exit notification, but then requests termination and waits for checked
  settlement; termination can stop the writer before the exit notification is
  delivered. It used to return as soon as the exit notification was queued, so
  shutdown can now take longer and report cleanup errors.
- `check_execpolicy()` passes `--rules` instead of `--policy`, following Codex
  0.156.1; binaries that accept only `--policy` fail. Its output parsing also
  changed: a flat `decision` with `matchedRules` now yields that decision, and
  an empty `matchedRules` alone yields no match. Legacy nested output still
  parses.

#### `unified-agent-api-claude-code`

- `ClaudeNonTuiCommand` is new since the published 0.3.7 release and is
  `#[non_exhaustive]`. Git consumers matching every known command must add
  a fallback arm to avoid `E0004`. In command policies, deny unfamiliar
  commands because `ClaudeNonTuiCommand::all()` can grow.
- `ClaudeClientBuilder::claude_home` sets `CLAUDE_CONFIG_DIR` only, no longer `HOME` and the `XDG_*` folders, and
  `seed_profile_from` and `seed_profile_from_current_user_home` are gone. Nothing copies a user's sign-in.
- Streaming runs read Claude Code's output as fast as it writes, whatever the consumer does, and keep it in
  memory until it is read. Claude Code does not wait for its reader, and used to lose the end of a long run.

#### `unified-agent-api`

- **Every Codex run is `codex exec` now**, forks included. 0.3.7 forked through
  `codex app-server`. A fork gives text and thinking once per finished message,
  no longer in pieces, and says nothing while a command runs. It takes over
  what was said in the session and nothing else: not its extra folders, model
  or effort. See the
  [streaming exec contract](docs/specs/codex-streaming-exec-contract.md).
- A Codex run with `agent_api.tools.contents.v1` gives the text or the diff of
  every finished file edit. `codex exec` does not print them, so they are read
  from the log Codex keeps of the session. An edit that the log does not have
  shows its paths and kinds only.
- Codex refuses `agent_api.exec.non_interactive=false`, and any
  `backend.codex.exec.approval_policy` other than `never`, before anything
  starts. No run can ask for approval. Absent still means `true`.
- Users of intermediate Git revisions: `CodexBackend::with_interaction_handler`
  and the `CodexInteraction*` types are gone, and so are Codex runs through the
  app-server.
- Codex runs that resume or fork the `last` session now fail with
  `no session found` when the working directory has none. Codex itself starts a
  new session on a resume, and 0.3.7 reported it as a success. The adapter now
  lists the sessions through a short-lived `codex app-server` and resumes or
  forks the one it finds by id. This adds one process to such a run and to
  its process observations, and it needs a Codex whose app-server supports
  `thread/list`; the run fails if the list cannot be read.
- Resuming or forking a session id that Codex 0.156.1 does not know now fails
  with `session not found`. Its new wording was reported as a generic error.
- Resuming a Codex session by id, or the `last` one, fails with
  `codex resumed a different session` when Codex opens another. A session id
  counts as the same in any case, without hyphens, in braces or as `urn:uuid:`.
- A fork reports its new session as its first event, before the model answers.
  0.3.7 waited for a later notification. Do not read it as a started turn.
- Codex's own error text no longer reaches events. Stream errors, error items and
  failed items of no known tool kind say
  `codex stream error (details redacted)`, so notices such as a usage limit are
  no longer readable there.
- **A Claude Code run no longer takes the project's settings, `CLAUDE.md`, skills, agents, hooks and MCP servers**
  unless `agent_api.exec.project_settings.v1` is `true`. The user's own still apply.
- **A Claude Code run is protected now.** Its commands run in Claude Code's sandbox, and it may write in the working
  folder, the extra folders and the temporary folder only. Until now every run had
  `--permission-mode bypassPermissions`. On Linux this needs `bwrap` and `socat`, and a `TMPDIR` of at most 74 bytes.
  On Windows Claude Code has no sandbox, so a run needs one of the options below. See the
  [run contract](docs/specs/claude-code-session-mapping-contract.md).
- Claude Code takes `agent_api.exec.safety_level.v1` with the meaning it has for Codex.
- **A tool of an MCP server works in a sandboxed run only when its server says that it just reads**, on both agents,
  or, without a safety level, when the user allowed it. To learn that, Claude Code is asked before the run, which
  starts the servers twice. A tool that the user approved in Codex's settings no longer runs at `read_only` or
  `workspace_write`, and a Codex plugin that approves its own tools is turned off there.
- A time limit covers everything a run starts, the questions before it included, on both agents.
- **A run whose sandbox cannot start is refused**, on both agents, with the reason. Until now a Codex run went on, and
  each of its commands failed. The new `agent_api.exec.sandbox_unavailable.v1` = `run_without_sandbox` lets it run
  without one, with a warning event.
- Hooks that answer permission questions do not count next to the safety levels `read_only` and `workspace_write`, on
  both agents. The new `agent_api.exec.approval_hooks.v1` = `true` lets them, with a warning event.
- Running without a sandbox needs the host's `allow_external_sandbox_exec`, like `full_access`. Approval hooks need that
  or the new host setting `allow_approval_hooks`, off by default, which permits nothing else. The capability
  `agent_api.exec.approval_hooks.v1` is advertised only when one of the two is on.
- Claude Code writes logs of its MCP servers to `~/.cache/claude-cli-nodejs`, which other users of the computer can
  read. The [run contract](docs/specs/claude-code-session-mapping-contract.md) says what they hold.
- **A sandboxed Claude Code run also adds one line, `**/.claude/.cc-writes/`, to the user's global git ignore file**, when
  its first command starts in a git repository. It writes npm's logs to `~/.npm/_logs` and makes the empty folders
  `~/.config/anthropic` and `~/.claude/bridge-spawn` too. Claude Code has no switch for any of these. See the same
  contract.
- Claude Code's MCP commands `get`, `add` and `remove` work on Linux and macOS too. A server is added for every
  folder, no longer for the working folder only, and can take its token from a variable. An `add` with environment
  values used to fail.
- Claude Code takes `agent_api.config.effort.v1`, `agent_api.exec.project_settings.v1`,
  `agent_api.tools.contents.v1`, and settings of its own in `backend.claude_code.config.v1`. See the
  [custom settings contract](docs/specs/claude-code-custom-settings-contract.md).
- Claude Code runs report usage, the reason of a failure, thinking, and the status of tools like Codex runs do.
  A failure that Claude Code reports with exit code 0 is a failure. A line that cannot be read is a lost event
  and does not end the run.
- `claude_home` is Claude Code's settings folder (`CLAUDE_CONFIG_DIR`) now, and `HOME` stays as it is. It was the
  home folder before, so move the sessions and settings that are in its `.claude` folder.
- Claude Code runs that resume or fork the `last` session fail when the working directory has none. Claude Code
  itself would start a new one.
- The refusal of an unknown Codex sandbox mode lists what is allowed and no longer
  repeats the value.

#### `unified-agent-api-wrapper-events`

- Codex event mapping and parser diagnostics changed with the parser changes
  above. Error summaries, `ClassifiedParserError::full_details()` and the
  opt-in `ErrorDetailSink` report a category and byte count instead of the
  original parse diagnostic and raw line.

#### All crates

- A run that is cancelled, dropped or out of time asks the agent to end (`SIGINT`) and kills it after five
  seconds, on Linux and macOS. It used to be killed at once, and Claude Code's commands went on without it. On
  Linux, what an agent leaves behind when it crashes is ended too.
- The `tokio` requirement rose from `1.38` to `1.51.6` wherever `tokio` is
  enabled. Re-resolve older lockfiles and check exact pins.
- Codex support metadata moved from `0.125.0` to `0.156.1` for all four
  published targets.

### Compatibility with 0.3.7

- `CodexBackend` retains `UnwindSafe` and `RefUnwindSafe`.
- `AgentWrapperRunHandle`, `AgentWrapperRunControl` and
  `DynAgentWrapperEventStream` keep their original event type. Users of the
  intermediate Git API for private Codex observations should switch to
  `CodexObservedRunHandle` and `CodexObservedRunControl`.
- Direct `ClaudeClient::print_stream_json` and `print_stream_json_control`
  callers can discard `completion` while reading `events`. Retain and await
  it after draining the stream to check the exit status. The new
  `print_stream_json_control_with_custody` method requests termination when
  callers drop a pending completion, even if they retain the stream.

## [0.3.7] - 2026-06-17

### Changed

- Expanded committed Codex runtime-support publication truth to include `aarch64-unknown-linux-musl`, `aarch64-apple-darwin`, and `x86_64-pc-windows-msvc` alongside `x86_64-unknown-linux-musl`, and regenerated the embedded `agent_api` runtime-support projection from committed manifest pointers.
- Promoted Codex support publication to use complete multi-target union snapshots and per-target reports for `0.125.0`, including explicit parity exclusions for the desktop-only `codex app` surface so macOS/Windows support truth matches the wrapper contract we actually ship.
- Hardened Codex maintenance automation so snapshot refresh and promotion flows no longer silently collapse multi-target truth back to Linux x64 only, and added regression coverage for support-matrix omission handling plus explicit validation-target metadata wiring.

## [0.3.6] - 2026-06-17

## [0.3.5] - 2026-05-07

## [0.3.0] - 2026-04-22

### Added

- Added the first Gemini CLI proving-run surfaces across the workspace: `crates/gemini_cli/` for canonical headless `stream-json` execution, `cli_manifests/gemini_cli/` for committed manifest-root evidence, and the `crates/agent_api` Gemini backend with bounded event/completion redaction coverage.
- Added registry-backed agent enrollment and governed scaffold generation for approved agents, including `xtask onboard-agent --write`, transactional workspace mutation planning, and generated Gemini onboarding packet outputs.
- Added the M4 post-onboarding maintenance lane in `xtask`: `check-agent-drift`, `refresh-agent`, and `close-agent-maintenance`, plus the dedicated `docs/agents/lifecycle/<agent>-maintenance/` packet shape and the first OpenCode maintenance proving run.

### Changed

- Rebased control-plane enrollment onto `crates/xtask/data/agent_registry.toml`, including package-name conflict validation, canonical-target parity enforcement, capability-matrix projection checks against runtime backend truth, and registry-ordered release-doc generation.
- Recorded the first real approved-agent proving run in the generated Gemini onboarding packet, including closeout metrics, release touchpoints, and regenerated support/capability publication artifacts.
- Refactored the unified agent API contract, adapter wiring, and event-handling surfaces so Codex, Claude Code, OpenCode, and Gemini all flow through the same hardened backend harness boundaries.

### Fixed

- Hardened approval and closeout governance by rejecting cross-pack approval artifacts, duplicate package names, non-canonical request or closeout linkages, and symlink/path-escape writes during onboarding and proving-run closeout.
- Fixed agent-scoped maintenance drift so unrelated broken manifest roots no longer block the selected agent, and fixed maintenance refresh ordering so `docs/crates-io-release.md` follows registry publish order instead of Cargo workspace member order.

## [0.2.3] - 2026-04-18

### Added

- Added the first OpenCode integration surfaces across the workspace: `crates/opencode/` for canonical `opencode run --format json` flows, `cli_manifests/opencode/` for committed manifest-root evidence, and the `crates/agent_api` OpenCode backend with resume, fork, model, and redaction coverage.
- Added `cargo run -p xtask -- support-matrix` plus committed support-matrix publication artifacts so maintainers can see manifest support, backend support, unified support, and passthrough visibility without inferring it from scattered reports.
- Added dedicated regression coverage for OpenCode wrapper parsing/streaming behavior, backend mapping and fail-closed boundaries, support-matrix derivation/publication, and agent-api backend type leak detection.

### Changed

- Aligned the manifest docs, validator specs, runbooks, execution packs, and UAA spec text around one target-first support contract that keeps manifest support, backend support, unified support, and passthrough visibility separate while keeping OpenCode promotion out of scope by default.
- Extracted wrapper-coverage normalization and root-intake logic into shared `xtask` modules so Codex, Claude Code, and OpenCode intake and publication checks use the same layout and drift rules.
- Hardened CI and release wiring so `make preflight`, the artifact validation jobs, and the publish workflow all understand the new OpenCode root and crate alongside the existing Codex and Claude Code release surfaces.

## [0.2.2] - 2026-04-15

## [0.2.1] - 2026-04-14

### Added

- Added `cargo run -p xtask -- version-bump <new-version>` to update the root `VERSION`, workspace package version, and exact inter-crate publish pins in one pass.
- Added `xtask` integration coverage for the new version bump flow so invalid semver input and release-surface rewrites are tested directly.

### Changed

- Aligned `xtask` itself with the workspace version source of truth to avoid a separate tool-only version drift surface.
- Synced the publishable workspace crates and exact sibling dependency pins to the `0.2.1` release line.
- Hardened publish readiness bootstrap handling so dependent crates do not fail local readiness checks before newly bumped leaf crate versions are visible on crates.io.
- Restricted manual crates.io publish workflow dispatches to `main` so maintainers cannot publish unmerged branch content by mistake.

## [0.2.0] - 2026-04-14

### Added

- Established the repository-level Unified Agent API surface in `crates/agent_api/`, spanning Codex and Claude Code backends behind one shared contract.
- Added core orchestration features now present on `staging`, including session resume and fork flows, explicit cancellation, MCP management, `add_dirs`, and backend model selection.
- Added contract-first documentation under `docs/specs/unified-agent-api/` plus ADR coverage for the backend harness, session extensions, external sandbox policy, model selection, and terminal automation surfaces.

### Changed

- Aligned the repo identity and entrypoint docs around the Unified Agent API naming instead of the older wrapper-only framing.
- Hardened parity and regression coverage for backend capability publication, runtime rejection handling, and CLI drift detection across the workspace.

### Notes

- This is the first root-level changelog entry. It captures the current `staging` baseline at the point the repository-level `VERSION` and `CHANGELOG.md` files were introduced.
