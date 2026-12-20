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
- `ThreadEvent` stays exhaustive and gains `ModelMetadataFallback`. Existing
  exhaustive matches fail with `E0004`. Handle the notice as an advisory
  status. It never settles a turn.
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

#### `unified-agent-api`

- Codex app-server errors in universal runs: retrying errors are reported as
  redacted status events, and other errors as redacted error events. A
  non-retrying error for the active turn now ends the run with a failed
  completion; 0.3.7 forwarded it and kept waiting for the turn. Direct
  `CodexAppServer` users still receive the original messages and parameters.
- Codex runs with `agent_api.exec.non_interactive=false` now use one owned
  native app-server process for initial and resumed runs (outside the external
  sandbox route); fork already used the app-server. An omitted approval policy
  inherits app-server defaults instead of exec's implicit `Never`, and a failed
  native operation does not fall back to exec. To keep the old exec route, set
  `non_interactive=true`; it accepts no explicit policy other than `never`. To
  stay interactive with a specific approval policy, set a supported one
  explicitly (`never`, `on-request`, `untrusted` or the granular object;
  historical `on-failure` returns an unsupported-policy error on Codex
  0.156.1), and register an interaction handler if client interaction is
  expected. See the
  [streaming exec contract](docs/specs/codex-streaming-exec-contract.md).
- Codex runs that resume the `last` session on the exec route now fail with
  `no session found` when the working directory has none. Codex itself starts a
  new session in that case, and 0.3.7 reported it as a successful resume. The
  adapter now lists the sessions through a short-lived `codex app-server` and
  resumes the one it finds by id. This adds one process to such a run and to
  its process observations, and it needs a Codex whose app-server supports
  `thread/list`; the run fails if the list cannot be read.
- Resuming or forking a session id that Codex 0.156.1 does not know now fails
  with `session not found`. Its new wording was reported as a generic error.
- Interactive and forked Codex runs give each step before the turn up to 60
  seconds, within the run's own timeout. The limit was 3 seconds for most of
  them, so a busy machine could fail a healthy run.

- Resuming a Codex session by id, or the `last` one, fails with
  `codex resumed a different session` when Codex opens another. On the
  app-server route this happens before the turn starts. A session id counts as
  the same in any case, without hyphens, in braces or as `urn:uuid:`.
- On the app-server route the session handle event comes as soon as Codex names
  the session, before the turn is accepted. It used to wait for a later
  notification. Do not read it, or the first event, as a started turn.
- A lost app-server connection, or output that is not valid protocol, is now
  `codex app-server rpc error` (or `codex app-server handshake failed` before
  the server is ready). Both were `approval required`, which is now only a
  refused request or an exceeded interaction limit.
- Without an interaction handler, and in unattended runs, a native request is
  refused at once, also while Codex still owes the answer that names the session
  or turn. Such a run used to end at its timeout.
- When ending the app server fails as well, the result of `run_control` keeps the
  reason and adds `; codex app-server cleanup failed (transport)` or
  `(protocol)`, like the error event. It used to say only
  `codex MCP process settlement failed`.
- Codex's own error text no longer reaches events. Stream errors, error items and
  failed items of no known tool kind say
  `codex stream error (details redacted)`, so notices such as a usage limit are
  no longer readable there.
- The refusal of an unknown Codex approval policy or sandbox mode lists what is
  allowed and no longer repeats the value.

#### `unified-agent-api-wrapper-events`

- Codex event mapping and parser diagnostics changed with the parser changes
  above. Error summaries, `ClassifiedParserError::full_details()` and the
  opt-in `ErrorDetailSink` report a category and byte count instead of the
  original parse diagnostic and raw line.

#### All crates

- The `tokio` requirement rose from `1.38` to `1.51.6` wherever `tokio` is
  enabled. Re-resolve older lockfiles and check exact pins.
- Codex support metadata moved from `0.125.0` to `0.156.1` for all four
  published targets.

### Compatibility with 0.3.7

- `CodexBackend` retains `UnwindSafe` and `RefUnwindSafe`. The new interaction
  callback must be `RefUnwindSafe`. Its returned future has no such bound.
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
