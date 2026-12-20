# Current Codex pilot: exact effect-classification proposals

**Status since 2026-12-20:** the maintainer approved all 207 assignments of the table below for
Codex 0.156.1 on `x86_64-unknown-linux-musl`. They are installed in
[`agent_registry.toml`](../../../crates/xtask/data/agent_registry.toml), each with its own
rationale. The registry is the authority. The rest of this document is the proposal they were
approved from, so what it calls proposed or unresolved describes the time before. The approval
assigns templates. It verifies no obligation: that takes the registered live run and its review.

Baseline: staging `6eac22fd70077e20b031eea32593b478c9f79912` (PR #301), pinned
Codex 0.156.1, `x86_64-unknown-linux-musl` only. This is a review inventory, not P,
a second executable policy inventory, installed rows or qualification. Every cell below
is a **proposed** whole-regime assignment, pending its prerequisites and individual
maintainer approval under rule6 of the [depth contract](../../specs/support-depth-contract.md).
The previous30 approved initial rows remain historical; they are not silently extended
to managed routes. The older [appendix](support-depth-complete-pilot-classifications.md)
retains original aliases, arity, provenance and wrapper levels for these same94 identities.

## Exact population

Initial owns globals + exec + app-server:71 identities. Resume owns globals + exec
ancestor + resume + app-server:94. Fork owns globals + app-server:42. Total207
operation/surface edges,94 distinct identities. `—` means outside that operation's
population, never EXCLUDED or removed from acquisition. Normalized-out and claim-only
units remain. The readiness regression compares these exact table memberships with the
real acquired P/O; there is no command-prefix classifier.

The approved operation-template baseline includes MANAGED on all three operations:
17 initial +18 resume +18 fork =53 operation/obligation/target tuples, not53 test cases.
These table proposals add no template outside that approved baseline. Additional runtime
effects can still require new obligations; a count cannot waive them.

## Whole regimes and remaining prerequisites

All cells are governed by the fixed typed adapter boundary in the [current route document](support-depth-codex-pilot-readiness.md).
All five selectors, unattended/interactive/external safety branches and last/id cases remain due.
Initial/resume exec and app-server variants share one operation population and one basis;
no variant can inherit an exec-only no-effect conclusion. BASE and mapped `M` remain due.

- **Typed values:** preserve the production adapter's model, private cwd/add-dir, prompt,
  selector, approval and sandbox validation. Preserve native granular decisions and native
  rejections; do not substitute a policy or enable automatic approval. Explicit ids preserve
  their bytes. The production serializer chooses exact CLI/RPC placement. A global/local
  spelling is not blanket permission to emit that option at another path.
- **Unexposed CLI intent:** deny every caller-supplied raw argv/value, including help/version,
  alternate provider/profile, hooks/trust bypass, feature toggles, listener/remote/auth,
  thread-source, image, worktree, output-schema and all-session switches. Absence and defaults
  remain part of each row. Such a denied-intent proposal is CORE with real rejection/no-effect
  proof still due, not EXCLUDED, NA, debt or removal. The obsolete claim-only `--full-auto`
  remains unresolved until version-bound rejection and wrapper-claim correspondence are proved.
- **Generated configuration:** only the source-owned controlled config and the adapter's
  actual approval/sandbox/reasoning translations are candidates. Arbitrary strings, home,
  overlays or profile/provider/features changes must fail the future isolated guard before
  native invocation. No generic SDK caller restriction is added here. Binding emitted values
  alone does not prove effective native defaults.
- **Mutation:** ADMIN covers actual last-message output, native initialization state and
  bundled artifacts, session persistence and partial effects on failure. Worktree/other output
  intent remains denied; conservative historical ADMIN assignments are retained as proposals.
- **Protocol:** MANAGED covers owned stdio, correlation, interaction delivery, bounded events,
  cancellation and cleanup. CLI transport flags remain denied; app-server's default stdio
  needs native evidence. SESSION covers resume/fork identity and no-match behavior. Internal
  listing adds no public QUERY promise. No CLI RPC SurfaceIdentity is fabricated.

**Unresolved for every affected cell:** effective runtime feature/default semantics, native
provider endpoint/auth intent, native loader and bundled skill behavior, actual adapter child
boundary observations, full allowed/denied guards, packet-specific native execution and
independent adequacy. The [runtime observation](support-depth-codex-runtime-context.md)
establishes only its listed facts. In particular, tool_registry remains unobserved, the native
feature listing forces six values true despite false config, and startup creates files.
Until these prerequisites and individual row approval exist, all207 candidate edges remain
classification_required in the diagnostic. This table does not install or clear any row.

## Exact proposed template assignments

| surface_kind | command_path | surface_id | run-initial | run-resume | run-fork |
| --- | --- | --- | --- | --- | --- |
| `global_flags` | `codex` | `--add-dir` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--approve-for-me` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--ask-for-approval` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--cd` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--config` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--dangerously-bypass-approvals-and-sandbox` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--dangerously-bypass-hook-trust` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--disable` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--enable` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--full-auto` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--help` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--image` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--local-provider` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--model` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--no-alt-screen` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--no-daemon` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--oss` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--profile` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--remote` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--remote-auth-token-env` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--sandbox` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--search` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--strict-config` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--version` | CORE | CORE | CORE |
| `global_flags` | `codex` | `--worktree` | CORE+ADMIN | CORE+ADMIN | CORE+ADMIN |
| `commands` | `codex exec` | `exec` | CORE | CORE | — |
| `flags` | `codex exec` | `--add-dir` | CORE | CORE | — |
| `flags` | `codex exec` | `--approve-for-me` | CORE | CORE | — |
| `flags` | `codex exec` | `--cd` | CORE | CORE | — |
| `flags` | `codex exec` | `--color` | CORE | CORE | — |
| `flags` | `codex exec` | `--config` | CORE | CORE | — |
| `flags` | `codex exec` | `--dangerously-bypass-approvals-and-sandbox` | CORE | CORE | — |
| `flags` | `codex exec` | `--dangerously-bypass-hook-trust` | CORE | CORE | — |
| `flags` | `codex exec` | `--disable` | CORE | CORE | — |
| `flags` | `codex exec` | `--enable` | CORE | CORE | — |
| `flags` | `codex exec` | `--ephemeral` | CORE | CORE | — |
| `flags` | `codex exec` | `--help` | CORE | CORE | — |
| `flags` | `codex exec` | `--ignore-rules` | CORE | CORE | — |
| `flags` | `codex exec` | `--ignore-user-config` | CORE | CORE | — |
| `flags` | `codex exec` | `--image` | CORE | CORE | — |
| `flags` | `codex exec` | `--json` | CORE | CORE | — |
| `flags` | `codex exec` | `--local-provider` | CORE | CORE | — |
| `flags` | `codex exec` | `--model` | CORE | CORE | — |
| `flags` | `codex exec` | `--oss` | CORE | CORE | — |
| `flags` | `codex exec` | `--output-last-message` | CORE+ADMIN | CORE+ADMIN | — |
| `flags` | `codex exec` | `--output-schema` | CORE | CORE | — |
| `flags` | `codex exec` | `--profile` | CORE | CORE | — |
| `flags` | `codex exec` | `--sandbox` | CORE | CORE | — |
| `flags` | `codex exec` | `--skip-git-repo-check` | CORE | CORE | — |
| `flags` | `codex exec` | `--strict-config` | CORE | CORE | — |
| `flags` | `codex exec` | `--thread-source` | CORE | CORE | — |
| `flags` | `codex exec` | `--version` | CORE | CORE | — |
| `flags` | `codex exec` | `--worktree` | CORE+ADMIN | CORE+ADMIN | — |
| `positional_args` | `codex exec` | `PROMPT` | CORE | CORE | — |
| `flags` | `codex exec resume` | `--all` | — | CORE+SESSION | — |
| `flags` | `codex exec resume` | `--config` | — | CORE | — |
| `flags` | `codex exec resume` | `--dangerously-bypass-approvals-and-sandbox` | — | CORE | — |
| `flags` | `codex exec resume` | `--dangerously-bypass-hook-trust` | — | CORE | — |
| `flags` | `codex exec resume` | `--disable` | — | CORE | — |
| `flags` | `codex exec resume` | `--enable` | — | CORE | — |
| `flags` | `codex exec resume` | `--ephemeral` | — | CORE | — |
| `flags` | `codex exec resume` | `--help` | — | CORE | — |
| `flags` | `codex exec resume` | `--ignore-rules` | — | CORE | — |
| `flags` | `codex exec resume` | `--ignore-user-config` | — | CORE | — |
| `flags` | `codex exec resume` | `--image` | — | CORE | — |
| `flags` | `codex exec resume` | `--json` | — | CORE | — |
| `flags` | `codex exec resume` | `--last` | — | CORE+SESSION | — |
| `flags` | `codex exec resume` | `--model` | — | CORE | — |
| `flags` | `codex exec resume` | `--output-last-message` | — | CORE+ADMIN | — |
| `flags` | `codex exec resume` | `--output-schema` | — | CORE | — |
| `flags` | `codex exec resume` | `--skip-git-repo-check` | — | CORE | — |
| `flags` | `codex exec resume` | `--strict-config` | — | CORE | — |
| `flags` | `codex exec resume` | `--thread-source` | — | CORE | — |
| `flags` | `codex exec resume` | `--worktree` | — | CORE+ADMIN | — |
| `positional_args` | `codex exec resume` | `PROMPT` | — | CORE | — |
| `positional_args` | `codex exec resume` | `SESSION_ID` | — | CORE+SESSION | — |
| `subcommands` | `codex exec resume` | `resume` | — | CORE+SESSION | — |
| `commands` | `codex app-server` | `app-server` | CORE+ADMIN+MANAGED | CORE+ADMIN+MANAGED | CORE+ADMIN+MANAGED |
| `flags` | `codex app-server` | `--analytics-default-enabled` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--code-mode-host` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--config` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--disable` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--enable` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--help` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--listen` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--stdio` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--strict-config` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--ws-audience` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--ws-auth` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--ws-issuer` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--ws-max-clock-skew-seconds` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--ws-shared-secret-file` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--ws-token-file` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
| `flags` | `codex app-server` | `--ws-token-sha256` | CORE+MANAGED | CORE+MANAGED | CORE+MANAGED |
