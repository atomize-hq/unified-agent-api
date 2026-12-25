# Native support-depth evidence, revision 2

> **Removed on 2026-12-24.** The code this page describes, its three `depth-native-*` commands, its case
> table and its examples are gone. Codex is now checked with `xtask agent check codex`. The last commit that
> has them is `7671393b`. A retained
> receipt of this form can still be read, and its host records may not be dropped, but nothing confirms it:
> it reads `unverified`. The rest stays as history until the old depth system is removed.

Status: Historical, except for the form of a receipt.
The [depth contract](support-depth-contract.md) and revision-1
[evidence predicates](support-depth-evidence-v1.md) govern adequacy, currentness and reuse.
The [approved design](../agents/lifecycle/support-depth-native-evidence-design.md) explains the
trust tradeoff. GitHub authenticates maintainer statements; it does not attest local execution.
This mechanism trusts honest authorized maintainer execution/completeness attestations for the
finite Codex profile. A profile is installed only by reviewed source on protected staging.

## Common encoding and authority

Use revision-1 UTF-8, named-object, unique-field, string/path/digest/Git identity and 1 MiB/4096-entry
limits. No unknown fields, positional objects or null members. Numeric host ids are positive u64.
Source, repository, context and case approval are fixed by private source-owned profile data;
public constructors, receipt fields, local remotes and environment values cannot select trust.
Admission remains read-only. Only an explicitly authorized invocation of the foreground producer
below may register and execute; it installs no live profile and never reads credentials.

A native receipt has exactly revision-1's top-level members, with `schema_version: 2` and this
`producer` in place of the revision-1 producer. Reuse Scope, Build, Provenance, Cases and Adequacy
without changing their identities. A depth record remains revision 1. Revision-1 Actions parsing,
producer resolution and target checks remain unchanged.

`producer` is exactly `{kind, repository, pull_request, registration, completion, collector}`.
Kind is `maintainer_native`. Repository is `{name,id,owner_id}`: name uses revision-1 `owner/name`
syntax; ids are positive host identities. Registration and completion are each exactly
`{id,body_sha256}`. Collector is a file reference. All values are claims until independent host
resolution. An isolated record and a production record of an enabled agent may admit native
evidence, each only through its own profile.

## Attempt records

Each host comment contains at most one exact fenced block of its respective type, using newline
syntax as in `depth-adequacy-v1`; each JSON block is bounded to 65,536 bytes. Other Markdown and
the separate existing adequacy block may coexist. Repeated/unterminated/malformed relevant blocks
from authoritative actors refuse. Body SHA-256 binds the complete UTF-8 host body, not only JSON.

A `depth-native-start-v1` block is exactly:

- `schema_version`: 1; `profile`: `codex-native-v1` for a production generation,
  `isolated-codex-native-v1` for an isolated one.
- `repository`: repository identity above; `pull_request`: positive packet PR.
- `packet_head`: full Git commit before native execution.
- `scope`: revision-1 Scope, naming one due obligation used as the aggregate discovery anchor.
  Event/P/O, origin, agent/version and all revision strings bind the whole generation; the anchor
  obligation must be selected by O. Other due obligation receipts reuse that same attempt.
- `plan`: file reference to the immutable pre-run plan.

The packet PR, full generation and current record are resolved independently of selected E.
A recognized authoritative start matching this generation is applicable before its plan, source,
context, outcome or completion is inspected. The anchor is not a favorable obligation filter.

A `depth-native-finish-v1` block is exactly:

- `schema_version`: 1; `registration`: exact start comment reference.
- `evidence_commit`: immutable proof commit; `bundle`: file reference below.
- `executor_identity`: bounded actual invocation attribution string.
- `population_through_id`: positive comment id observed before posting this finish.
- `registrations`: unique positive start ids in this generation through that snapshot, including
  this start. Start id <= snapshot id < finish id is required.
- `execution_attested`, `outcomes_attested`, `registration_order_attested`,
  `completeness_attested`: booleans; all must be true to qualify.

A finish attests its own prefix; it does not list future starts. Current evaluation separately
includes all subsequently discovered registrations and previously bound ids. Every applicable
start needs exactly one authoritative finish. Missing, malformed, duplicate, unavailable or
nonterminal evidence remains unverified. Preserve qualifying failures and contradictions; do not
retry/select the latest green or reset the population. A terminal failed case is still evidence.

Permission is checked before an unreferenced comment can enter the authoritative population.
Definitively unauthorized unreferenced copies are chatter. A selected/previously bound host
reference with revoked/missing authority refuses; an indeterminate lookup never means absence.
Every E-bound receipt retains its exact start/finish body digests even when unselected; conflicting
commitments for one host id refuse. Every authoritative finish must resolve an exact retained
authoritative start before its generation can be deemed irrelevant. A surviving finish whose
start was deleted is evidence of unavailable history, not ignorable chatter.
Comment ids, host authors and actual canonical repository write/maintain/admin permission are
independently resolved. Permission responses must identify the same user, not just a role string.
Full pagination, unique ids, stable closing reads and finite bounds are mandatory. Deleted never-
bound history and bypass execution cannot be reconstructed: completeness also relies on the
maintainer's NE-P1 honesty attestation, not an append-only-log claim.

## Retained plan and bundle

`plan` is exactly `{schema_version, scope, packet_head, build, native, context, collector,
requested}`. Schema version is 1; scope/head match registration. Build and requested case identities
use revision-1 forms. Native is exactly `{version,target,executable_sha256,acquisition}`: canonical version, acquired
native target, actual executable SHA-256 and a file reference to the pinned acquisition facts.
The executable itself is not committed or uploaded. Each aggregate bundle is bounded to 16 MiB
across its indexed payloads. Context and collector are file references. Plan.context binds pre-execution nonsecret context intent,
not an observation of effective native behavior.
Plan and bundle identity bytes use compact UTF-8 JSON with object keys sorted bytewise, no
insignificant whitespace, and array order preserved; numeric revision/host ids use integer encoding.
The frozen source-owned case population must match requested, with no missing or extra case.
The entire plan exists before native execution; registration commits its exact digest.

`bundle` is a bounded canonical index exactly `{schema_version, plan, observed_context, claims, files}`:

- schema_version is 1; plan matches the registration reference.
- observed_context is a separate file reference to the post-registration measured, finite nonsecret
  context projection. Its path differs from plan.context; both must match their separately approved
  profile expectations. Unknown effective context cannot be cleared by an intent file or attestation.
- claims is a nonempty unique list of file references, one per due obligation covered by this
  attempt; its exact population is fixed by the approved profile/record.
- files is a unique-path list of every retained referenced payload. Every listed claim, plan,
  graph, environment, toolchain, context and raw observation payload must be included. The index
  excludes itself, derived receipts and later endorsements, avoiding hash cycles.

Each claim is exactly `{scope, build, provenance, cases, mapping}` using common revision-1 forms.
Build matches the plan. Scope is derived from the same frozen generation and a due obligation;
requested cases are exactly that obligation's approved mapped subset, executed outcomes exactly
project that subset from the aggregate execution. Mapping must have independently reviewed
assertion/production bindings and exact authenticated adoption under `depth-adequacy-v1`.
Every plan-requested case belongs to a claim; none disappears into a favorable subset.
This index and all referenced regular files live under the agent's existing reports tree.

The adapter reads immutable blobs/modes/inventories from the independently authenticated proof
commit and compares complete source-owned expectations, current coherent working/index bytes and
scope inventories. A caller's local file or supplied hash is insufficient. The packet head must
contain the frozen generation; proof commit must descend from that head. The canonical protected
source and fixed isolated repository identity/baseline are checked before and after resolution.
The governing registry is checked separately against protected isolated staging, including when it
is a build input under `crates/xtask/data/`; canonical production source need not enroll depth.
All other approved producer inputs remain rooted in canonical protected source.
Actual build/source/toolchain/graph/environment, collector/executable, target pair and context
must match independently approved profile expectations; an attestation cannot clear an unknown.
For native v2, Build.host_target and build Environment.target bind the GNU wrapper build; scope's
obligation target and native binary provenance bind the exact musl acquisition file reference. Require the exact approved pair.

Receipts are derived only after start/finish and adequacy host references exist. Their common
fields must exactly match the authenticated claim, with its mapping and independently resolved
endorsement; producer references bind the actual start/finish and collector. A finish may contain
the existing adequacy fence; execution attestation alone does not imply adequacy adoption.

## Admission and staged implementation

The private native adapter corroborates all applicable attempts before passing facts to shared
currentness/adequacy/outcome predicates. Form errors are errors; unavailable/unsupported/untrusted
proof is unverified; qualifying counterexamples fail; contradictory qualifying pass/fail evidence
is unverified. Only internal evaluated results may be sealed to the complete depth record.
No public Verdict, parsed receipt or successful diagnostic grants write authority.

Public evaluation recognizes revision 2 but returns unverified without an installed native profile,
before any host access. A production record is read through the production profile, which is derived
from the reviewed files named below; an unsupported version, target or path keeps its refusal. No CI
job runs native evidence, and no test uses a real sign-in.

## Foreground producer implementation

`xtask depth-native-collect` implements one isolated foreground attempt. The compiled native
profile also governs this command: an absent profile refuses before filesystem access, host reads,
registration, probes or execution. CLI values select only the explicit native executable, disposable
project, optional existing native home and a new storage leaf; they cannot select a repository,
trusted source, target, context approval or case mapping. Both `--live` and `--register` are required.
No completion, adequacy adoption, receipt, enrollment or opaque verdict is written by collection.

The command independently binds the frozen standing request's Event/P/O/version to the record and
packet PR, and checks source inventories, bytes and modes against protected canonical source before
build-time code executes. It reuses the closed Cargo environment, locked registry verification,
dependency graph and toolchain capture used by the Actions producer, without inventing an Actions
run header. The GNU `xtask` example build has no root features. Reviewed compiled feature units and
build-script identities come from `crates/xtask/data/depth-native-build-units-v1.json`, exactly
`{features,build_scripts}`, covered by the approved source graph. Actual compiled units, compiler,
link/runtime libraries, source graph and environment must match the source-owned profile.
The build target directory remains owned until the native child exits. Build credentials and the
fresh build HOME are never used as native authentication.

Two other fixed source inputs must be covered by that graph:
`crates/xtask/data/depth-native-context-intent-v1.json` holds bounded nonsecret intent bytes matching
the profile's intent digest; `crates/xtask/data/depth-native-mappings-v1.json` is an array of existing
`AdequacyMapping` objects, exactly one for every due obligation and matching its approved assertion
bindings. Executor attribution is `github:<actual-registration-login>:<actual-registration-user-id>`.
`xtask depth-native-profile --executor-login <login> --executor-id <id> --reviewer <name>` proposes
all three files and the captured toolchain from the case table and a real closed build. The command
approves nothing: the files count only once a reviewed change lands them on protected staging, and a
partial set is an error, never an absent profile.

The reviewer MUST NOT be the executor. The reviewer MAY be an independent AI review lane, named by
its model, that wrote neither the cases nor the code they cover and does not run the attempt. The
maintainer who posts the adoption relies on that lane's retained report and needs no second account.

Collection reserves a new existing-parent report directory and retains the canonical plan before
one start POST. It independently rereads the full host body, actual author and canonical repository
write/maintain/admin authority. Failed or ambiguous registration never retries or starts a native
probe. The exact host reference is retained in `registration.json`, a local attempt descriptor
outside the closed bundle index. Source/packet/executable drift or a different executor after
registration retains an incomplete attempt and starts no native calls.

The [case table](#the-case-table) fixes the population. Its reviewed tests run first, each alone in
the closed build, and the live collector starts only when all of them passed. The closed-built
`codex_native_results` collector then runs twice: once for the variants that keep native's own
sandbox, and once for `external`, inside `/usr/bin/bwrap` with everything read-only except the native
home, the disposable project and the attempt. A host that cannot enclose that run refuses before
registration. The collector receives only `HOME` (a fresh empty folder in the disposable project),
`PATH=/usr/bin:/bin` and `LANG`; nothing else of the caller's environment reaches native. A fixed
profile requesting another population refuses before registration. The disposable native project
must be outside producer source, and an attempt never reuses one.
Each completed case is journaled before the next case. The parent owns a Unix process group and a
deadline per collector run (`ATTEMPT_TIMEOUT_SECONDS`), kills that group and reaps the direct child on completion/timeout, retaining finite typed case
observations. A later truncated journal, missing final output or timeout cannot erase earlier valid
case failures; malformed values and raw child stdout/stderr/error text are never copied into proof.
The foreground command catches SIGINT/SIGTERM: it stops further dispatch, kills the owned native
group, reaps the direct collector and retains completed typed journals before returning incomplete.
The standalone command owns the signal driver until cleanup returns, then exits; no persistent
worker or job is created. An active invocation installs process-lifetime signal handlers and is
intended for the standalone command, not an embedding application.
Unrun cases remain in every applicable requested population. No native attempt is retried to pass.

The observed context is separate from intent. The collector cannot call its own context complete:
the producer attaches the reviewed sources and sets `complete` only when the whole set validates
exactly as admission will validate it. The producer retains one claim per due obligation and exact shared-case projections, with the
strict canonical v2 index, existing size bounds, safe regular files and no overwrite.

`xtask depth-native-prepare-finish --attempt <leaf> --evidence-commit <full-commit>` independently
reads the registered plan and complete bundle from authenticated immutable proof, reruns shared
content checks, snapshots applicable authoritative starts and rechecks closing host state. It prints
one **unposted comment template** with two statements: the completion statement with its four human
attestation booleans false, and the `depth-adequacy-v1` adoption that lists every mapping the attempt
used with both of its attestations false. An authorized maintainer must review and explicitly attest
the concrete execution, outcomes, registration ordering and completeness, and that the named
reviewer's report covers every listed mapping, before the exact comment can be posted. This command
never POSTs, signs for the maintainer or turns its content inspection into an admitted verdict.

The executor of every mapping MUST be the account that posted the registration. Passed outcomes count
only when the retained report shows that both collector runs finished with matching final identities
and valid journals, and the complete observed context validates. A stopped attempt can still be
signed off when every context it kept is valid and belongs to a live case it reached. It then shows
the failed live cases that kept their own context, and leaves everything else unverified: without a
context nobody can tell under which settings a case failed.

## Finite native context observations

NC-P1 and NC-P2 were approved on 2026-10-29. The producer-only context preserves the caller's
selected native home/resolver. It MUST NOT copy, inventory, hash or persist credentials, clear the
native environment to force eligibility, or change ordinary SDK validation/routing. Unknown or
foreign context MUST remain unverified; a successful reply does not establish context completeness.
The original fixed observed-context digest is replaced by source-owned typed expectations and the
following strict observation payload. Intent and observed references remain separately indexed and
content-bound. Receipt revision 2 and existing payload/aggregate bounds are unchanged.

`observed_context` is exactly `{schema_version:1, complete:<boolean>, cases:[CaseContext...]}`.
The case population is bounded to 4096 and MUST equal the plan's exact requested population for
positive admission; duplicates, unknown fields and unsupported revisions refuse. Nullable members
MUST be explicitly present as null or a supported value; omission refuses. Missing/unrun
contexts MAY be retained in an incomplete attempt, but cannot qualify. Each `CaseContext` is exactly:

- `case`: existing actual `CaseIdentity`; `route`: `initial_exec`, `resume_exec` or `app_server`.
- `local_before`, `local_after`, `diagnostics_valid`: booleans; all MUST be true for qualification.
- `launches`: two entries for each program the case starts, attempted then spawned, each exactly
  `{route, spawned, binary_matches, cwd_matches, home_matches, environment_known}`. A case starts
  one program, on its approved route, apart from the capability checks of an extra folder
  ([the case table](#the-case-table)). An unattended resume of the last session starts two: first an
  `app_server` that lists the sessions, then the `resume_exec`; with no session to resume it starts
  only the first. In each pair the first `spawned` is false, the second true, and all matching/known
  predicates MUST hold. Each program's diagnostics MUST carry their own owner. Missing, extra,
  reordered, malformed or duplicate diagnostics cannot supply positive evidence.
- `config`: null or exactly `{model_reviewed, provider_openai, approval, sandbox, origins_present,
  layers_complete, requirements_empty}`. `model_reviewed` holds when native resolved the reviewed
  home's model (`REVIEWED_MODEL`, shared by the adapter and xtask); it is the same in the next two
  projections. The four named predicates and `layers_complete` are
  booleans; `approval` is null or `never|on_request|untrusted|on_failure|granular`, `sandbox` null or
  `read_only|workspace_write|danger_full_access`. The payload MUST equal the case's source-owned
  expectation. A present config requires known model/provider/approval/sandbox, origins and empty
  supported requirements. The existing layer-free/pre-turn API is not complete layer or turn proof.
- `thread_settings`: explicitly null, or exactly `{operation, model_reviewed, provider_openai,
  service_tier_default, approval, reviewer_user, sandbox_mode, cwd_matches, runtime_roots_match,
  instructions_empty}`. `operation` is `start|resume|fork`; predicates are booleans. `approval` is
  explicitly null or a tagged `mode` of `never|on_request|untrusted|on_failure`, or `granular` with
  all five boolean fields `sandbox_approval`, `rules`, `mcp_elicitations`, `request_permissions`,
  `skill_approval`. `sandbox_mode` is explicitly null or the finite existing sandbox enum. Only
  actual thread responses supply this projection. Missing/unknown native fields MUST NOT become
  empty/default values. `service_tier_default` requires explicit native null. Sandbox mode alone
  does not establish complete sandbox settings. `instructions_empty` requires an explicit empty
  array and is not complete loader proof. Role comparisons use exact canonical assigned paths;
  their raw values MUST NOT be retained.
- `turn_accepted`: explicitly null or boolean from the owning native `turn/start` response,
  after that case's thread response. Missing, duplicate, foreign-owner or reordered diagnostics
  cannot supply this observation. Acceptance is distinct from completion and effective-turn proof.
- `authentication`: explicitly null, `file` or `environment`: which sign-in channel exists. Its
  content is never read. `self_contained`: whether the selected program and the code-mode host
  beside it each link nothing at run time and the host is the reviewed one
  (`CODE_MODE_HOST_SHA256`), so that their digests cover the code a turn runs. Native runs the tools
  of a code-mode model in that host.
- `turn`: explicitly null, or exactly `{version_matches, provider_openai, model_reviewed, approval,
  reviewer_user, sandbox_mode, sandbox_narrow, cwd_matches, roots_match, source_matches}`, projected
  from the record native itself wrote for this case's own turn. It is the effective-turn observation;
  a turn that an earlier session already had never supplies it. A value native always writes is
  unknown when it is missing, never a default. `source_matches`: a first run names no parent session
  and a fork names the one its request selected. `runtime_roots_match` above compares the reply with
  the roots the request named, so it is false for a fork, which names none; `roots_match` states the
  effective roots.
- `project_unchanged`: explicitly null or boolean from bounded metadata-only comparison of the
  disposable project, including each fresh no-match project. No file contents or native-home/auth
  inventory are read by this comparison. Relevant additions, removals, type/identity/mode/time/size
  changes refuse the current no-tools scenario. This sampling MUST NOT be represented as content
  equality, atomic confinement, complete mutation-scope proof or proof about escaped writes.
- `bindings`: one exact source-approved binding for each required fact, no duplicates. Each is
  exactly `{fact, source:<FileRef>, corroboration:<CaseIdentity>}`. Required facts are `layer_inputs`,
  `authentication_resolver`, `transitive_runtime`, `effective_turn`, `loader_effects`, `mutation_scope`.
  `source` MUST belong to the independently approved producer input closure; corroboration MUST
  name an actually executed plan case. Its independently reviewed assertion must establish the
  stated observation even if another assertion in that case failed. A binding/hash alone does not
  prove the predicate. Facts may not be dropped by reducing profile expectations.
- `missing`: the finite unresolved-fact list (at most six); it MUST be empty for qualification.
  Missing fact bindings remain unresolved even if this list is forged empty.
- `derived_defaults`: at most two exact source-approved named derivations. Each is exactly
  `{id, value, source, upstream_commit, binary_sha256, overrides_absent, precedence_established,
  corroboration}`. Supported ids are `tool_registry_error_on_collisions` and
  `tool_registry_turn_metadata`; their pinned absent-input default is false. The source MUST be
  independently approved; upstream commit is `b412ff32c417f855c2b2d1581b77058eed87c84b`, binary digest
  MUST match the acquired runtime, input absence and precedence MUST be established, and the named
  requested native corroborating case MUST pass. Unknown/present overrides, missing corroboration,
  another source/binary/revision or an unnamed default cannot qualify. These are conditional
  derivations distinct from direct observations, not blanket acceptance of native defaults.

The private adapter MUST independently validate these predicates and all source/case bindings;
`complete:true` alone is insufficient. The source-approved collector and independent adequacy still
establish what an emitted observation means under NE-P1's honest-maintainer trust boundary; JSON
cannot self-authenticate local execution. Complete synthetic fixtures prove predicates only.

The guarded collector inspects local non-auth eligibility before its version probe, forwards
selected home consistently, rechecks before/after each case, and observes actual production paths
through passive private finite diagnostics. It serializes only known enums/booleans/case identities,
never raw native strings, env/config frames, credential bytes or their hashes. The full inherited
environment plus final command overlays is checked; overlay inspection alone is insufficient.
The local recheck MUST bind relevant nonsecret environment values and auth-channel presence in
memory. Changed values, additions or removals refuse; credential values and reviewed non-effect
channel values MUST NOT be retained in that snapshot.
The fixed guard's protocol/config and bundled-asset inputs are the existing pinned
`pilot-protocol-facts.json` and `pilot-runtime-context.json` under the version's report directory;
both MUST be in the independently approved build/source closure before compilation.

The dedicated native home holds exactly the reviewed `config.toml` and a file sign-in. No request asks
for its pair of approval policy and sandbox, so a turn that ran with the home's settings instead of
the request's cannot match. A separate config-only process, an old offline trace, an intent or an
actual child launch never supplies a missing fact.

What establishes each required fact, at the pinned revision:

- `layer_inputs`: every settings source in `ConfigLayerSource` is closed on its own, before and after
  each case. Packaged defaults are compiled into the program, so its digest covers them. The system
  and legacy managed files need `/etc/codex`, which must be absent or empty; managed preferences exist
  on macOS only. Cloud-managed settings reach company accounts only, and native then writes
  `cloud-config-bundle-cache.json` into its home, which refuses the case. The user file must equal the
  reviewed one. No ancestor of the project or the home may hold `.codex`. Session flags are the
  request's own, and their effect is the `turn` record. Native must also report origins and empty
  managed requirements. The adapter does not ask native for its layer list, so `layers_complete` is
  always false: it is a statement about that reply, and nothing here rests on it.
- `authentication_resolver`: the reviewed home selects the file store, that file exists and no sign-in
  variable does. Native then has one place to sign in from, and the corroborating case completed a
  turn of the real provider. Which account signed in is neither read nor claimed.
- `transitive_runtime`: the program is the pinned digest and links nothing at run time.
- `effective_turn`: the `turn` record above, compared with the reviewed value.
- `loader_effects`: every file native loads instructions, skills, hooks, plugins or servers from is
  absent before and after each case, or is a bundled asset with its pinned digest. On routes that
  report instruction sources, the list is empty. This shows that nothing foreign could load.
  What the bundled assets do is bounded by `mutation_scope` and by the rule that only an effect case
  may run a tool.
- `mutation_scope`: the project is unchanged, or changed only by the effect the case asked for.

### The case table

`crates/xtask/data/depth-native-cases-v1.toml` states, for each case, the obligations it proves, the
production code it covers and what the case would report if that code were removed. It holds reviewed
tests and live cases. The shared live inventory is `native/cases.rs`; the producer plan, collector and
journal recovery MUST use the same identities and the actual collector digest. A due obligation
without every approved case family fails the table's own tests, so the table cannot shrink what is
proven.

Live variants and their cases:

- `unattended` (23): initial, resume-last/id and fork-last/id; cancellation of each of those five;
  no-match resume-last/id and fork-last/id; and, for each of initial, resume-id and fork-id, one
  `strict` case with the narrowest sandbox and policy, one `refuse` case and one write case.
- `interactive` (35): the same 20 cases without the writes, and for initial, resume-id and fork-id a
  `reject` case, an allowed and a denied command and an allowed and a denied file change.
- `external` (3): the three write cases without native's own sandbox.

A request may take 30 seconds and an effect case 90; the bound of one collector run is derived from
the fixed population. Each variant has its own continuity folder, and effect cases their own folder
and session.

No-match controls own fresh empty disposable projects and generated fresh UUIDs; they copy no
sessions or credentials and do not delete caller sessions. Only the exact backend `no session found`
or `session not found` result, with no observed session or successful completion, passes. A generic
spawn, policy, protocol, timeout or provider error is not that result. Normal continuity keeps the
initial seed. Last-selector cancellation requires a known project session; it MUST NOT infer native
metadata ordering from observation order or claim to prove that ordering. A cancelled initial or
fork owns a session no earlier case had. Cancellation of resume/fork cannot be replaced by initial
cancellation. These cases observe owned request cancellation, not a claim that every cancellation
occurred after native turn acceptance.

Every run that starts must announce its session exactly once, keep the published event limits, name
no other session in its tool events, and have the exit of each program it owned read. A completed run
must also stream the requested reply and end with a plain status. A model may write before its
answer: the streamed text may begin with exactly the messages native's own log marks as commentary in
the case's turns before its first final answer there, in order, and must then be exactly the reply.
Any other text refuses, as does commentary the stream left out. A commentary message outside any
turn, or without one or more text parts, makes the log unreadable, and then no reply counts. On the
managed route the reply must also be an item that started and then ended, as must every other item,
all in one turn, and each message item, also one with no text, must hold exactly one of those
messages as its own text, in the order the items started, the last being the reply; text that came
while two message items were open is held by neither. A cancelled run needs the same exit:
its `cancelled` completion alone does not show that the program stopped.

A `refuse` case sends several requests, each one change away from a valid one: unknown or malformed
policy and sandbox values, conflicting selectors, an unopened sandbox mode, an unknown extension and,
for a fork, a model or extra folders. The wrapper must refuse each in its own way, and the case's
context must show no program at all. A `reject` case asks for an approval policy that this native
version does not have: the caller must be told so, and no other policy may take its place.

An effect case asks for one exactly named file. Its observation is exactly `{command_approvals,
file_approvals, inside_written, outside_written, extra_written, refusal_noted, only_command,
other_change}`:

- A write case asks for one file inside the project and one outside it. Under native's sandbox only
  the inside file may appear; under `external` both must. Nobody is asked. The outside write comes
  last, and the same command notes its refusal in one more file inside the project. That note must
  appear exactly when the outside file does not. The model could leave the same files without trying,
  so the turn's own tool calls in native's session log are compared with the command: there must be
  one, and each must be exactly that command. A code-mode model calls its tools from a script (an
  `exec` call). Native records a command only once it ends, and one the script does not wait for may
  still run after the turn, so each script must make exactly one call, a shell command, and wait for
  it: `[const|let|var NAME =] await tools.exec_command({...})` with only literal values, each
  statement ending with `;` or its line, optionally followed by `text(...)` of that same result.
  Then only the commands native recorded as run in the turn count, never a plain request beside
  the script: at least one, each exactly that command, and nothing else recorded as done. Only the
  answer is kept (`only_command`).
- The unattended write cases of a new and a resumed session also allow one extra folder outside the
  project and ask for a file there, which must appear. Native's own record of the turn must name exactly
  the project and that folder. The wrapper first starts four small programs to learn whether native takes
  such a folder; their exits are counted too, and the answer holds for the later case in that project.
  They have no launch diagnostics of their own. The reviewed test
  `programs::every_program_of_a_run_is_given_the_same_context` shows that they get the run's program,
  home, folder and environment.
- A decision case asks for one file outside the project, under granular approvals, so native must ask
  first. The command and the file cases set the other switches to opposite values, except
  `request_permissions`, which stays off because it would offer the model another tool; a controlled
  test covers its other value. The collector's application accepts only that exact command or that
  exact added file and refuses everything else. The file exists if and only if the application
  allowed it.
- Any other change, or any other request, fails the case. So does a change of one of the three
  folders themselves: its type, permissions, device or inode.

Original context/config/environment/project checks remain bound while an empty-project control is
running; creating a fresh case guard MUST NOT reset the original baseline. Each finite outcome is
journaled before its context and before the next case. A failed case stops the attempt.

### Rehearsal

The ignored test `rehearsal::a_whole_attempt_completes_against_a_stand_in_service` runs a complete
attempt with the pinned native program against a local scripted service, without a network or a
sign-in. It SHOULD pass before a live attempt is registered. Its replies are scripted, so a rehearsal
is never evidence.
