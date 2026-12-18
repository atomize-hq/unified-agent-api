# Changelog

All notable changes to the repository-level Unified Agent API release are documented in this file.

This changelog tracks the root `VERSION` file and uses bare semantic versions (`MAJOR.MINOR.PATCH`).

## [Unreleased]

### Breaking

Changes since the published `0.3.7` crates (commit `416c0949`) that are
incompatible with them. Release decision (to be rewritten as release notes
during 0.4.0 preparation): the next crates.io publication is **0.4.0**, and no
0.3.x version may be published from `staging`. See
[the release decision](docs/crates-io-release.md#next-release-040). The
consolidated 0.4.0 compatibility review completes this list and settles the
[open API decisions](docs/crates-io-release.md#open-decisions-before-release),
which may change some entries.

`main` also reports `0.3.7` but is hundreds of commits ahead of the published
crates. These notes compare against the published archives. Users of an
intermediate Git revision can see further differences. For example, the whole
`NonTuiCommand` enum is new relative to the published crates, but the nine
variants added on `staging` since `main` break exhaustive matches for users of
a `main` Git revision.

#### `unified-agent-api-codex`

- `CodexError` has three new variants: `InvalidNonTuiPassthrough`,
  `NonTuiServerRequiresSpawn` and `NonTuiCommandIsNotServer`. Exhaustive
  `match` expressions fail with `E0004` until they handle them. Their messages
  can include command tokens, so do not echo them unfiltered.
- `ThreadEvent` has a new variant, `ModelMetadataFallback`. Exhaustive matches
  fail with `E0004`. Treat it as an advisory status: it never settles a turn.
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

#### `unified-agent-api`

- Codex app-server errors in universal runs: retrying errors are reported as
  redacted status events, and other errors as redacted error events. A
  non-retrying error for the active turn now ends the run with a failed
  completion; 0.3.7 forwarded it and kept waiting for the turn. Direct
  `CodexAppServer` users still receive the original messages and parameters.
- `CodexBackend` no longer implements `UnwindSafe` or `RefUnwindSafe`, because
  it stores an interaction callback even when none is registered. Bounds that
  require them fail with `E0277`. Under review: see the open decisions.
- `AgentWrapperRunHandle`, `AgentWrapperRunControl` and
  `DynAgentWrapperEventStream` gained a defaulted type parameter. Code that
  builds an untyped empty stream, such as `Box::pin(futures::stream::empty())`,
  can fail with `E0282`. Annotate it as `DynAgentWrapperEventStream` or use
  `empty::<AgentWrapperEvent>()`; both forms work on 0.3.7 too. Under review:
  see the open decisions.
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

#### `unified-agent-api-claude-code`

- Direct `ClaudeClient::print_stream_json` and `print_stream_json_control`
  callers must keep the `completion` future alive while consuming `events`.
  Dropping only `completion` now terminates the child process, which can end
  the event stream before the final result. In 0.3.7 the stream ran to the
  end. Await `completion` after draining `events`. The universal
  `unified-agent-api` handle has separate semantics and is not affected. This
  was reproduced for `print_stream_json`; `print_stream_json_control` shares
  the same completion guard. Under review: see the open decisions.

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
