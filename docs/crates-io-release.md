# Crates.io release guide

Rust library import paths remain the corresponding library crate names declared
by each published package.

All published crates use SPDX metadata `MIT OR Apache-2.0` and package both
`LICENSE-MIT` and `LICENSE-APACHE`.

## Next release: 0.4.0

Decided 2026-12-18. The next crates.io publication of these crates is
`0.4.0`, published from `main` after a `staging` → `main` promotion. Root
`VERSION` stays at `0.3.7` until release preparation bumps it.

`staging` already contains breaking public API changes relative to the
published `0.3.7` crates. They are listed under **Breaking** in the
`[Unreleased]` section of [CHANGELOG.md](../CHANGELOG.md). Publishing any
`0.3.x` version from `staging` would deliver them as a compatible update to
every consumer on `^0.3`. Do not publish `0.3.x` from `staging`.

### Pre-1.0 reading of ADR 0005

[ADR 0005](adr/0005-codex-jsonl-log-parser-api.md#api-stability) requires a
major version bump for breaking changes to the Codex parsing API's semantics
or public signatures. While the workspace version is `0.y.z`, the release
treats the minor component as the major one, matching Cargo's compatibility
rules: a breaking change moves `0.y.z` to `0.(y+1).0`. From `1.0.0` the ADR
applies as written. The same reading applies to every published crate in this
workspace, because they share one version.

### Changes to account for

- Breaking changes already on `staging`: see the CHANGELOG entries.
- [PR #378](https://github.com/atomize-hq/unified-agent-api/pull/378), when
  it lands, adds at least the following. Record them under **Breaking** in the
  same PR or in the compatibility review:
  - `ThreadEvent::ModelMetadataFallback`, a new variant of a public exhaustive
    enum (exhaustive matches fail with `E0004`).
  - A parsing-semantics change: Codex's first-record model-metadata fallback
    notice, previously a parse error, now parses as that variant.
  - Redacted `Display` text for JSONL parse and normalize errors, which no
    longer include the raw line.
  - A serialize-only `{"type":"model_metadata_fallback"}` marker that
    `ThreadEvent` deliberately cannot deserialize.
  - A defaulted type parameter on `AgentWrapperRunHandle`,
    `AgentWrapperRunControl` and `DynAgentWrapperEventStream` (normally
    compatible; can affect type inference).

### Release preparation requirements

Before bumping `VERSION` to `0.4.0`:

1. Run a consolidated compatibility review of every published crate against
   its published `0.3.7` release:
   - Run [cargo-semver-checks](https://github.com/obi1kenobi/cargo-semver-checks)
     against the published baseline, for example
     `cargo semver-checks check-release --workspace --baseline-version 0.3.7`,
     and resolve or record every finding.
   - Review behavior that API tooling does not see: parsing semantics, error
     text, serialization formats, event ordering and defaults.
   - Decide whether public enums and structs such as `ThreadEvent`,
     `NonTuiCommand`, `CliOverrides` and `CliOverridesPatch` should become
     `#[non_exhaustive]` in this release, so later additions stop being
     breaking. These decisions are deferred to this review.
2. Complete the **Breaking** section of the CHANGELOG with migration notes for
   every confirmed break.
3. Bump with `cargo run -p xtask -- version-bump 0.4.0`.

## Bump the release version

Use the xtask helper to update the release version in one pass:

`cargo run -p xtask -- version-bump <new-version>`

This updates:

- the root `VERSION` file
- `Cargo.toml` `[workspace.package].version`
- exact inter-crate publish pins such as `version = "=X.Y.Z"`

The command fails closed if the resulting manifests are not in sync.

<!-- generated-by: xtask onboard-agent; section: crates-io-release -->
## Published crates

This repository publishes 7 Rust packages for each root `VERSION` bump:

- `unified-agent-api-codex`
- `unified-agent-api-claude-code`
- `unified-agent-api-opencode`
- `unified-agent-api-gemini-cli`
- `unified-agent-api-aider`
- `unified-agent-api-wrapper-events`
- `unified-agent-api`

## Publish order

Always publish in this order:

1. `unified-agent-api-codex`
2. `unified-agent-api-claude-code`
3. `unified-agent-api-opencode`
4. `unified-agent-api-gemini-cli`
5. `unified-agent-api-aider`
6. `unified-agent-api-wrapper-events`
7. `unified-agent-api`
<!-- /generated-by: xtask onboard-agent; section: crates-io-release -->

The dependent crates (`wrapper-events` and `agent-api`) require the leaf crates
to be visible in the crates.io index before `cargo publish --dry-run` can
succeed for the same version.

## Automated publishing

This repository uses the `CRATES_IO_TOKEN` release secret for every crates.io
publish, including both first publish and subsequent version bumps.

The workflow in `.github/workflows/publish-crates.yml`:

1. The workflow computes the crates.io-publishable workspace graph from `cargo metadata`.
   Crates restricted to alternate registries (for example `publish = ["internal"]`)
   are excluded from this release plan.
2. For each crate at the target `VERSION`, it checks crates.io:
   - if `crate/version` already exists, the crate is skipped
   - if the crate/version does not exist, the crate is published with the
     protected `CRATES_IO_TOKEN`
3. After each publish, the workflow waits until downstream crates pass
   `cargo publish --dry-run` or the just-published crate version becomes visible
   in the registry.

### Required release secret

The GitHub `release` environment must define:

- `CRATES_IO_TOKEN`: crates.io API token used for all publish operations

The publish job passes that secret to `cargo publish` as the registry token for
every crate publish.

### Validation and plan preview

Release validation now includes:

1. `make preflight`
2. `python3 scripts/validate_publish_versions.py`
3. `python3 scripts/check_publish_readiness.py`
4. `python3 -m unittest discover -s scripts -p 'test_*.py'`
5. `python3 scripts/publish_crates.py --plan --root . --release-version <VERSION>`

The `--plan` output shows the computed dependency order and one of:

- `skip`
- `publish-with-token`

## Manual fallback

If the release workflow is unavailable, or if a maintainer needs to recover from
an environment secret or ownership issue, the same release can still be
published manually from a maintainer machine:

1. Run `make preflight`.
2. Run `python3 scripts/validate_publish_versions.py`.
3. Run `python3 scripts/check_publish_readiness.py` to verify SPDX license
   metadata and packaged license files.
4. Authenticate locally with `cargo login`.
5. Preview the computed order with:
   - `python3 scripts/publish_crates.py --plan --root . --release-version <VERSION>`
6. Publish crates in that order:
   - use a normal crates.io token for every crate publish

Rotate `CRATES_IO_TOKEN` after a bootstrap publish or on the normal secret
rotation schedule.

## Reruns and log expectations

The publish executor is idempotent across partial runs:

- `Skipping <crate>@<version>; already published.` means the exact version
  already exists on crates.io.
- `Publishing <crate>@<version> via publish-with-token.` means the crate is
  being published with the configured crates.io API token.

References:

- `https://crates.io/docs/trusted-publishing`
- `https://blog.rust-lang.org/2025/07/11/crates-io-development-update-2025-07/`

The GitHub Actions workflow in this repository passes the protected
`CRATES_IO_TOKEN` secret directly to `cargo publish`.
