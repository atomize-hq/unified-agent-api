<!-- generated-by: xtask agent-maintenance renderer; source-of-truth: governance/maintenance-request.toml -->

# Handoff

This file is the canonical contributor execution contract for `codex` maintenance.

## Before you start: freeze this packet

The nightly watcher regenerates this packet every night for as long as this agent's
validated pointer trails upstream. Regeneration rewrites the request and force-pushes this
branch back to base, which destroys work committed to the branch and invalidates a closeout
bound to the previous request even when that closeout was never committed. Declare the freeze
**before your first adjudication**, not before the closeout command.

Commit exactly one file, to `staging` and never to this packet branch: the branch is inside the
tree the force-push replaces, so a marker carried there is destroyed by the operation it exists
to block.

```sh
git switch staging && git pull --ff-only
mkdir -p docs/agents/lifecycle/codex-maintenance/governance/automation-stand-down
cat > docs/agents/lifecycle/codex-maintenance/governance/automation-stand-down/0.156.1.toml <<'TOML'
schema_version = 1
agent_id = "codex"
target_version = "0.156.1"
reason = "closeout in progress"
request_recorded_at = "2026-12-21T12:48:27Z"
TOML
git add docs/agents/lifecycle/codex-maintenance/governance/automation-stand-down/0.156.1.toml
git commit docs/agents/lifecycle/codex-maintenance/governance/automation-stand-down/0.156.1.toml -m "chore(codex): stand automation down for 0.156.1"
git push origin staging
git switch -
```

The `git add` is required because the marker is always a new file, and the path on `git commit` is
what keeps everything else out of the commit. If `git switch` refuses, your tree is dirty: this
step runs before any packet work, so commit or stash that work first.

Confirm the freeze is live, from this branch:

```sh
cargo run -p xtask -- maintenance-stand-down-check --agent codex --target-version 0.156.1 --from-ref origin/staging
```

Nothing releases the freeze but retirement. Closing this PR, pushing to it, approving it and
merging it all leave it in force; the promotion PR for `0.156.1` removes the marker.

## Packet origin

- detected_by: `.github/workflows/agent-maintenance-release-watch.yml`
- current_validated: `0.156.1`
- target_version: `0.156.1`
- latest_stable: `0.157.0`
- version_policy: `latest_stable_minus_one`
- source_kind: `github_releases`
- source_ref: `openai/codex`
- dispatch_kind: `packet_pr`
- dispatch_workflow: `agent-maintenance-open-pr.yml`
- branch_name: `automation/codex-maintenance-0.156.1`

## Support-surface audit

- required: `true`
- pre-run debt count: `2`
- expected post-run debt count: `2`
- discovered upstream surface rows: `0`
- preexisting unsupported rows: `2`
- required uplifts this run:
- none
- deferred preexisting gaps:
- `codex completion` `completion` via `requires_new_architectural_seam` (TODOS.md#close-codex-completion-maintenance-gap)
- `codex completion` `SHELL` via `requires_new_architectural_seam` (TODOS.md#close-codex-completion-maintenance-gap)


## Support depth

This packet is bound to the frozen record `cli_manifests/codex/reports/0.156.1/depth-record.json`.

- policy identity: `3285d50b6dd943a160b309ff369ae56bd63b4e879eb0405a86ae8622a35d5b75`
- obligations identity: `efc6026219070a40e6fe6907c55ce17e3f91b481260846725304b8eb45f24c22`

An executor inside the relay follows the prompt's own Support depth section. The steps below are
maintainer actions, run in this order from outside a relay session.

1. Decide every row in the record's `obligations.classification_required`. Decisions go in
   `crates/xtask/data/agent_registry.toml`, and the packet is then prepared again.
2. Generate the native profile and land it on `staging` through a reviewed pull request. The executor
   is the GitHub account that will run the live cases, and the reviewer of the test links is never the
   executor. Replace the three values in capitals:

   ```sh
   cargo run -p xtask -- depth-native-profile --executor-login LOGIN --executor-id ACCOUNT_ID --reviewer REVIEWER
   ```

3. Run the live cases from a clean checkout of the packet branch, with that profile in it. This posts a
   start comment on the packet PR and uses a native home made for this run, signed in and with exactly
   the reviewed configuration. The operator guide says how to prepare that home and the project.
   Replace the four values in capitals:

   ```sh
   cargo run -p xtask -- depth-native-collect --live --register --binary NATIVE_BINARY --codex-home DEDICATED_HOME --working-dir DISPOSABLE_PROJECT --attempt ATTEMPT
   ```

4. Commit and push the attempt's files, then prepare the sign-off:

   ```sh
   cargo run -p xtask -- depth-native-prepare-finish --attempt ATTEMPT --evidence-commit COMMIT
   ```

   The command posts nothing. It prints one comment with two statements, every attestation set to
   false: what the attempt ran, and the adoption of the independently reviewed mappings. Correct the
   attestations you can confirm and post the comment on the packet PR.
5. Start the relay below. It stages the signed-off evidence for the executor. Without a signed-off and
   adopted attempt every obligation reads `unverified`, and closeout refuses.
6. Close out, then promote, with `gh` signed in. Both commands read the packet PR again and refuse
   evidence they cannot confirm.

## Relay contract

Guarded lifecycle command names appear below as contract metadata or as instructions for an actor outside the relay. An agent executing this packet inside a relay session must not invoke them.

- maintained agent packet: `codex`
- local execution host: `local Codex CLI host via execute-agent-maintenance`
- executor surface: `execute-agent-maintenance`
- request artifact: `docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml`
- prompt template path: `docs/agents/lifecycle/codex-maintenance/governance/execute-agent-maintenance-prompt.md`
- prompt sha256: `9ce8eb5bc2709621bd51737a4000392aad3a2fb9d7d35a614eb90200e15252ec`
- canonical handoff: `docs/agents/lifecycle/codex-maintenance/HANDOFF.md`
- derivative pr summary: `docs/agents/lifecycle/codex-maintenance/governance/pr-summary.md`
- exact closeout artifact: `docs/agents/lifecycle/codex-maintenance/governance/maintenance-closeout.json`
- branch linkage: `automation/codex-maintenance-0.156.1`
- manual closeout required: `true`

## Writable surfaces

- `docs/agents/lifecycle/codex-maintenance/**`
- `crates/codex/**`
- `crates/agent_api/**`
- `cli_manifests/codex/artifacts.lock.json`
- `cli_manifests/codex/snapshots/0.156.1/**`
- `cli_manifests/codex/reports/0.156.1/**`
- `cli_manifests/codex/versions/0.156.1.json`
- `cli_manifests/codex/wrapper_coverage.json`
- `cli_manifests/support_matrix/current.json`
- `docs/specs/unified-agent-api/support-matrix.md`
- `crates/agent_api/src/runtime_support_data.rs`
- `docs/specs/unified-agent-api/non-tui-support-debt.md`
- `docs/specs/codex-wrapper-coverage-scenarios-v1.md`

## Read-only inputs

- `docs/agents/lifecycle/codex-maintenance/OPS_PLAYBOOK.md`
- `docs/agents/lifecycle/codex-maintenance/CI_WORKFLOWS_PLAN.md`
- `docs/agents/lifecycle/codex-maintenance/governance/execute-agent-maintenance-prompt.md`
- `.github/workflows/agent-maintenance-open-pr.yml`

## Ordered repo commands

- `cargo fmt --all`
- `cargo run -p xtask -- codex-validate --root cli_manifests/codex`
- `cargo run -p xtask -- support-matrix --check`
- `cargo run -p xtask -- capability-matrix --check`
- `cargo run -p xtask -- capability-matrix-audit`
- `make preflight`

## Exact green gates

- `cargo fmt --all`
- `cargo run -p xtask -- codex-validate --root cli_manifests/codex`
- `cargo run -p xtask -- support-matrix --check`
- `cargo run -p xtask -- capability-matrix --check`
- `cargo run -p xtask -- capability-matrix-audit`
- `make preflight`

## Recovery

Packet recovery is a maintainer action run from outside a relay session. An agent executing this packet inside a relay session must not run any command named in this Recovery section, including its notes.

- recreate packet command: `cargo run -p xtask -- refresh-agent --request docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml --write`
- reopen pr body path: `docs/agents/lifecycle/codex-maintenance/governance/pr-summary.md`
- reopen pr branch: `automation/codex-maintenance-0.156.1`
- notes:
- If PR creation fails after packet generation, rerun packet regeneration from the frozen request and reopen the PR from the generated pr-summary path.
- If the local execution-host preflight (local Codex CLI host via execute-agent-maintenance) fails, fix the Codex binary/auth state and rerun `execute-agent-maintenance --dry-run` before write mode.

## Dry-run to write relay

Starting the relay is a maintainer action run from outside a relay session. An agent executing this packet inside a relay session must not run either command. The maintainer uses the `run_id` printed by the dry-run output, replacing `RUN_ID_FROM_DRY_RUN` before invoking write mode.

```sh
cargo run -p xtask -- execute-agent-maintenance --dry-run --request docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml
cargo run -p xtask -- execute-agent-maintenance --write --request docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml --run-id RUN_ID_FROM_DRY_RUN
```

## Exact closeout command

After the declared green gates pass, the actor handed the packet PR records the closeout. An agent executing this packet inside a relay session must not run this command.

```sh
cargo run -p xtask -- close-agent-maintenance --request docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml --closeout docs/agents/lifecycle/codex-maintenance/governance/maintenance-closeout.json
```

## Exact maintained-agent prompt

```md
# Packet PR Maintenance Prompt (`0.156.1`)

This template renders the exact maintained-agent prompt for `codex` packet execution.
`docs/agents/lifecycle/codex-maintenance/HANDOFF.md` remains canonical and `governance/pr-summary.md` is derivative.

@codex

## Goal

Execute the automated maintenance packet for `codex` target `0.156.1`.

## Frozen request contract

- Read `docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml` before changing code or docs.
- Read the packet-owned `support_surface_audit` block before deciding whether the run can succeed.
- Treat `docs/agents/lifecycle/codex-maintenance/HANDOFF.md` as canonical for writable surfaces, read-only inputs, ordered commands, green gates, and recovery.
- Treat `.github/workflows/agent-maintenance-open-pr.yml` as the opening workflow source.
- Never invoke `execute-agent-maintenance`, `prepare-agent-maintenance`, or `refresh-agent`. If this prompt was delivered by `execute-agent-maintenance`, that process is the executor and is already running; lifecycle queries remain available. `HANDOFF.md` is the agent's contract for writable surfaces, read-only inputs, ordered commands, green gates, and the freeze step; its relay and recovery sections describe maintainer actions that start or recreate a run, and its closeout section identifies the closeout actor.
- Do not write outside the execution contract frozen in the request packet.

## Manifest inputs

- `cli_manifests/codex/README.md`
- `cli_manifests/codex/VALIDATOR_SPEC.md`
- `cli_manifests/codex/RULES.json`
- `cli_manifests/codex/SCHEMA.json`
- `cli_manifests/codex/current.json`
- `cli_manifests/codex/latest_validated.txt`
- `cli_manifests/codex/wrapper_coverage.json`

## Required workflow

1. Compare the current validated baseline from `cli_manifests/codex/latest_validated.txt` against the target `0.156.1` artifacts.
2. Use `support_surface_audit` to classify newly discovered non-TUI surface, preexisting non-TUI debt, required uplifts, and allowed deferrals.
3. For each `deferred_preexisting_gaps` row that also appears in `required_uplifts_this_run`, decide whether its `defer_reason` still holds at `0.156.1`. If it does, re-authorize that identity's existing debt row or rows in `docs/specs/unified-agent-api/non-tui-support-debt.md` in place:
   - set `authorized_at_version` to `0.156.1`;
   - set `scope_target_triples` so the rows together cover exactly the targets whose `cli_manifests/codex/reports/0.156.1/coverage.<target>.json` lists the surface, with no target in two rows;
   - set `authorization_evidence_ref` to `cli_manifests/codex/reports/0.156.1/coverage.any.json`.

   Change no other field and add no row. If the blocker no longer holds, treat the row as an uplift.
4. Land bounded wrapper/backend/manifest/publication updates for every remaining row in `required_uplifts_this_run`. Newly discovered surface is never deferred (maintenance-request contract field invariant 3), and no debt row may be added.
5. Refresh or create version-scoped manifest artifacts under `cli_manifests/codex/snapshots/0.156.1/`, `cli_manifests/codex/reports/0.156.1/`, and `cli_manifests/codex/versions/0.156.1.json` as required by the packet.
6. An agent executing this packet inside a relay session does not run `close-agent-maintenance` or `prepare-agent-closeout`; after the declared green gates pass, the actor handed the packet PR records the closeout.

## Support depth

This section applies when the request has a `[support_depth]` table. Where it conflicts with the workflow above, follow this section.

- `cli_manifests/codex/reports/0.156.1/depth-record.json` is the frozen record this packet must satisfy. Its `policy` states what each operation promises. Its `obligations` states what each promise must prove.
- Do not change the record's `event`, `policy`, `obligations` or `acceptance_entries`. Promises, selected operations and classifications are maintainer decisions.
- Every file in `obligations.acquired_inputs` is frozen, wrapper and backend source included, and so is `docs/specs/unified-agent-api/non-tui-support-debt.md`. The host refuses the whole run if one of them changes. If an uplift or a debt row needs such a change, do not make it. Record the row and the change it needs in `docs/agents/lifecycle/codex-maintenance/governance/maintainer-follow-up.md`. A maintainer lands the change and prepares the packet again.
- Before the green gates, run `cargo run -p xtask -- depth-evidence-assemble`. It writes the record's `execution` part and its receipt files from evidence the host already authenticated. Never write or edit those yourself.
- If that command refuses, leave `execution` unchanged, copy the printed reason into `maintainer-follow-up.md` and continue. The obligations then stay `unverified`, which is a valid result for this run.
- Do not run `depth-native-collect` or `depth-native-prepare-finish`. Live runs and their sign-off are maintainer actions.

## Done criteria

- Changes stay within the writable surfaces frozen in `docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml`.
- Every row in `required_uplifts_this_run` is uplifted, or is a preexisting debt row re-authorized at `0.156.1`; newly discovered surface is never deferred.
- `cargo run -p xtask -- codex-validate --root cli_manifests/codex` passes.
- `cargo run -p xtask -- maintenance-audit-status --request docs/agents/lifecycle/codex-maintenance/governance/maintenance-request.toml` exits 0.
- The remaining ordered commands and green gates from `docs/agents/lifecycle/codex-maintenance/HANDOFF.md` pass or are captured in maintainer follow-up notes.

```
