# Crates.io release guide

Rust library import paths remain the corresponding library crate names declared
by each published package.

All published crates use SPDX metadata `MIT OR Apache-2.0` and package both
`LICENSE-MIT` and `LICENSE-APACHE`.

## Next release: 0.4.0

Decided 2026-12-18. The next crates.io publication of these crates is
`0.4.0`, and the next `staging` → `main` promotion must publish it. Complete
the [release preparation requirements](#release-preparation-requirements) and
bump `VERSION` to `0.4.0` on `staging` before opening that promotion. A
promotion without the bump publishes nothing and leaves `main` with
unpublished breaking changes. A manual publication follows the same
requirements. Root `VERSION` stays at `0.3.7` until preparation bumps it.

`staging` already contains breaking public API changes relative to the
published `0.3.7` crates. They are listed under **Breaking** in the
`[Unreleased]` section of [CHANGELOG.md](../CHANGELOG.md). Publishing any
`0.3.x` version from `staging` would deliver them as a compatible update to
every consumer on `^0.3`. Do not publish `0.3.x` from `staging`.

### Changes to account for

The breaking changes confirmed against the published `0.3.7` crates are listed
under **Breaking** in the CHANGELOG, with migration notes. They come from a
compatibility review on 2026-12-18 of all seven published archives against
`staging` at `bd15d45c`, after #378. It ran `cargo-semver-checks` 0.52.0,
compiled consumer probes against both versions, and ran behavioral probes on
Linux x86-64.

The published crates were built from commit `416c0949`. `main` also reports
`0.3.7` but is hundreds of commits ahead of it, so compare against the
published archives (`--baseline-version 0.3.7`), never against `main`.

Every change that lands on `staging` after `bd15d45c` is in scope too. Recheck
the delta to the final `staging` commit before the bump.

### Open decisions before release

The compatibility review settles these before the bump. Until then, the
CHANGELOG describes the current `staging` behavior:

- **`CodexBackend` unwind safety.** Restore `UnwindSafe` and `RefUnwindSafe`,
  for example with a `RefUnwindSafe` bound on the interaction callback and its
  erased trait object, after handler compatibility tests; or record a
  deliberate facade exception. Do not assert unwind safety without a basis.
- **Generic run types.** Keep the defaulted type parameter and document the
  `E0282` migration, or keep the old concrete names as fixed aliases and give
  the typed variants distinct names.
- **`#[non_exhaustive]`.** Decide for `NonTuiCommand` before its first
  publication, and for `CodexError` with a documented catch-all path. Keep
  `ThreadEvent` exhaustive unless unknown events get safe handling first: a
  wildcard arm must never imply success, authority or completion, and
  `#[non_exhaustive]` alone cannot make unknown serialized tags readable.
  `CliOverrides` and `CliOverridesPatch` must stay constructible with
  `..Default::default()`, which `#[non_exhaustive]` would forbid; that needs
  alternate constructors or builders and a migration plan first.
- **Claude completion lifetime.** Confirm whether dropping only the completion
  future of `print_stream_json` or `print_stream_json_control` should cancel
  the run. If so, document it on the public handle types; either way, add a
  regression test that keeps `events` and drops `completion`. Preserve checked
  cleanup and the separate universal cancellation contract.
- **ADR reconciliation.** [Draft ADR 0011](adr/0011-agent-api-codex-stream-exec.md)
  says the `agent_api` public API stays stable for downstream consumers, and
  [proposed ADR 0009](adr/0009-unified-agent-api.md) says existing crates must
  remain compatible. The breaking changes above conflict with both statements.
  Choosing 0.4.0 does not resolve that; reconcile the ADRs with the current
  normative contracts.

### Release preparation requirements

Before bumping `VERSION` to `0.4.0`:

1. Run a consolidated compatibility review of every published crate against
   its published `0.3.7` release:
   - Run [cargo-semver-checks](https://github.com/obi1kenobi/cargo-semver-checks)
     against the published baseline, for example
     `cargo semver-checks check-release --workspace --baseline-version 0.3.7 --release-type patch`,
     and resolve or record every finding. Patch mode reports every
     incompatibility the checker can detect while the manifests still say
     `0.3.7`. It does not cover behavior or every type-inference change (the
     `E0282` break needed a consumer probe).
   - Review behavior that API tooling does not see: parsing semantics, error
     text, serialization formats, event ordering and defaults.
   - Settle the [open decisions](#open-decisions-before-release), including
     which public types become `#[non_exhaustive]`.
2. Complete the **Breaking** section of the CHANGELOG with migration notes for
   every confirmed break, and rewrite its introduction as release notes:
   `version-bump` moves the `[Unreleased]` text into the `[0.4.0]` section
   unchanged.
3. Bump with `cargo run -p xtask -- version-bump 0.4.0` on `staging`, before
   the promotion.
4. After `0.4.0` is published, replace this "Next release" section with the
   next release decision or remove it. Keep the
   [pre-1.0 reading](#pre-10-reading-of-adr-0005), which other documents link
   to.

## Pre-1.0 reading of ADR 0005

Recorded 2026-12-18 with the 0.4.0 decision. This section is permanent.

[ADR 0005](adr/0005-codex-jsonl-log-parser-api.md#api-stability) requires a
major version bump for breaking changes to the Codex parsing API's semantics
or public signatures. While the workspace version is `0.y.z`, the release
treats the minor component as the major one, matching Cargo's compatibility
rules: a breaking change moves `0.y.z` to `0.(y+1).0`. From `1.0.0` the ADR
applies as written. The same reading applies to the
[parser contract](specs/codex-thread-event-jsonl-parser-contract.md#stability-and-compatibility-guarantees-normative)
and to every published crate in this workspace, because they share one
version.

This reading decides only which version a break requires. It does not relax
compatibility obligations stated elsewhere, such as those in
[ADR 0009](adr/0009-unified-agent-api.md) and
[ADR 0011](adr/0011-agent-api-codex-stream-exec.md); the compatibility review
checks each break against them.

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
4. Preview the computed order with:
   - `python3 scripts/publish_crates.py --plan --root . --release-version <VERSION>`
5. Publish through the same executor, with a normal crates.io token in
   `CRATES_IO_TOKEN`:
   - `CRATES_IO_TOKEN=<token> python3 scripts/publish_crates.py --execute --root . --release-version <VERSION>`

Rotate `CRATES_IO_TOKEN` after a bootstrap publish or on the normal secret
rotation schedule.

## Release constraint

`release-constraint.json` at the repository root is the machine-readable
release constraint:

- `published_version`: the latest version published to crates.io.
- `minimum_next_version`: the lowest version the next publication may use.
- `reason`: why the constraint exists.

A release version is allowed when it equals `published_version` (ordinary
development and idempotent publish reruns) or when its `MAJOR.MINOR.PATCH`
core is at least `minimum_next_version`, so `0.4.0-rc.1` is allowed under a
`0.4.0` minimum. Every other version is refused. These steps enforce it:

- `cargo run -p xtask -- version-bump <version>` refuses before changing any
  file.
- `python3 scripts/validate_publish_versions.py` refuses the root `VERSION`.
  It runs in PR and merge-queue CI, `make preflight`, the publish workflow's
  validation job and steps 1–2 of the manual fallback, so an incompatible bump
  fails on its PR.
- `python3 scripts/publish_crates.py` refuses `--plan` and `--execute` before
  any registry access. It checks the constraint of the Cargo workspace that
  contains `--root`, and at `published_version` it only reruns that release:
  it refuses to publish any crate that has no release at that version. The
  publish workflow and the manual fallback both publish through it.

A direct `cargo publish` from a maintainer machine bypasses these checks.
Always publish through `scripts/publish_crates.py`.

The file is valid only with exactly these keys (no duplicates), schema
`release-constraint-v1`, Semantic Versioning 2.0.0 values and
`minimum_next_version` above `published_version`; a malformed file refuses
every release. Without the file there is no constraint.

### Retiring or renewing the constraint

Changing or removing the file is a release-policy change that no check can
tell apart from a premature one, so review it as such. Before approving one,
confirm on crates.io that `minimum_next_version` has been published.

After `minimum_next_version` has been published to crates.io, remove
`release-constraint.json` in a reviewed PR, or set `published_version` to the
newly published version and `minimum_next_version` to the next required
version if another incompatible release is already pending. Until then, keep
the file; it does not block development at `published_version`.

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
