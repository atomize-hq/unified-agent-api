---
name: update-agent
description: Repair this repo's wrapper for an agent CLI after `agent update` found that a check fails. That command starts Codex with these instructions.
---

# Repair an agent's wrapper

`cargo run -p xtask -- agent update <agent> --version <version>` got a version of an agent's CLI, ran the checks,
and some failed. It started you in a copy of the repo. Your work is to change our code until the checks pass.
Below, it adds what failed.

The command decides what passed. When you end, it runs the quick checks again, with the real CLI among them, and all
tests only when those pass. What still fails comes back to you in a new session, with what was tried and what that
changed. It gives up when its time is over, or when three rounds in a row repair nothing that was broken before
you came. Never start `agent update` yourself.

## What to rely on

- What the real CLI printed is the truth: the recordings in `crates/xtask/tests/recordings/<agent>/<version>/`,
  and its own `--help`. Never guess an event, a flag or a setting, and never invent CLI output for a test.
- `docs/specs/agent-support-checklist.md` says what each of the 13 rows needs.
- `docs/specs/**` holds the contracts. When behaviour changes, change its contract too.

## Steps

1. Read what failed. The full logs are outside the repo, at the paths given. A failure of "real CLI" starts with
   the number of its row. Begin with compile errors and with "recording the version", as they make other checks
   fail too.
2. Find what the CLI does now. Compare the recordings of this version with those of the one before. Look at the
   new and gone commands, flags and settings below. If something was tried already, read what it changed. When the
   same thing still fails after a repair, look for another cause and do not refine that repair. If the repair broke
   something else, consider taking it back.
3. Find where our code reads or sends it:
   - `crates/<agent>/src`: builds the command line and reads the output.
   - `crates/agent_api/src/backends/<agent>`: turns that into the shared API's requests, events and errors.
   - `crates/xtask/src/agent_check/<agent>.rs` and its folder: what the check knows about this CLI.
   Those are where it starts, not all of it. Take the name of a similar event, item, setting or flag that works,
   and search the whole repo for it with `rg`: other crates, examples and docs too. A `match` that ends in
   `_ =>` compiles without the new one and calls it unknown.
4. Repair the cause in every place you found, but not in the shared check. Keep the change small, and let every
   version in use work the same.
5. Add a test for each repair, and see it fail without the repair. For output, read a recording.
6. Run `cargo fmt --all`, `cargo clippy --offline --workspace --all-targets --all-features -- -D warnings`, and the
   tests of the crates you changed.

## A new event

Read it into a type of its own, and map it to the shared event it is. If no shared event fits, keep it as unknown
and say so at the end. Unknown events must never break a run.

## New settings

Each setting of the CLI is in `crates/xtask/src/agent_check/<agent>/setting_names.txt` as `allowed` or `refused`.

- Refuse what could decide something that a shared option decides (model, effort, safety level, extra folders,
  approvals, the project switch, where sessions are), or answer for the caller. **In doubt, refuse.**
- A refused setting has to be refused by the agent's backend too, and be in its contract
  (`docs/specs/<agent>-custom-settings-contract.md`).
- Take out names that are gone.

## A new or gone command or flag

"Recording the version" fails while a command or flag is neither supported nor left out on purpose. If callers need
it, support it in the wrapper and in its coverage list (`crates/<agent>/src/wrapper_coverage_manifest*`). If not,
leave it out on purpose there or in the agent's `RULES.json`, with a reason, as others are. Never send a flag that the version does not have.

## What you may not do

The command puts these back: recordings, checksums, version and support files, the shared check, this workflow,
CI, and the checklist.

- Do not weaken, skip or remove a test to make it pass. If a test is wrong because the CLI changed, change it and
  say why. A person sees every change to an existing test first.
- Do not repair a check by taking something away from the user or the caller. What worked with the version before has
  to do its work with this one too. A feature that is still listed, but is refused or does nothing when it is used, does
  not work. If the CLI itself no longer has it, say so at the end.
- Do not remove or narrow code that protects something because no check covers it, or because you cannot see when it
  counts. If it does not fit this version, put in its place what protects in the same cases, with a test for each of them.
- Do not add to the checks that are "not claimed". Only a maintainer can agree to that.
- Do not commit, push or change branches.

## The sandbox

You can write only in the repo and in `$TMPDIR`, not in `/tmp`. Nothing can connect, not even to this computer. Use
`cargo --offline`, and put logs in `$TMPDIR`. The user's own skills are closed on purpose: do without them.

The real CLI check cannot run here. The command runs it after you, with all tests, outside the sandbox.

Some tests fail only because of the sandbox. The command runs the same tests outside it, but only once the quick
checks pass. If "What failed" below has "tests", its log names all that failed there; after a compile error or a time
limit, some did not run at all. Another test that fails here is one of these when its message shows the cause:

- **No sockets.** "Operation not permitted" or `PermissionDenied` where a program binds, connects or
  writes, also with a socket file or a pair of sockets in one program. What waits for that socket then reports a
  refusal, a closed channel or a time limit.
- **Folders that the sandbox adds.** It puts an empty, read-only `.git`, `.codex` and `.agents` in `$TMPDIR` and in the
  repo. A test that makes its own folder in `$TMPDIR` and looks at the folders above finds them: `$TMPDIR` itself
  is then in a list where it should not be, or counts as a repo.
- **No other place to write.** "Read-only file system" or `PermissionDenied` for a path outside the repo and
  `$TMPDIR`, such as `/tmp`, `/var/tmp` and the home folder, or in the repo's own `.git`, `.codex` and `.agents`.
- **No sandbox in a sandbox.** A test that starts Codex or its sandbox cannot do so.

Leave such a test and the code it covers as they are, and name it at the end. If the message shows none of these, do
not put it down to the sandbox: find the cause.

## At the end

Say in at most 10 plain lines: what was wrong, what you changed, which existing tests you changed and why, what no
longer works or protects as before, how you sorted each new setting, and what you could not repair or test.
