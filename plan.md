# Reconnect a moved checkout in one click

Task a21d45, follow-up to #2248. Additive series; this plan details the keystone (one PR, Rust + Desktop).

## Problem

Rename `~/src/payments` to `~/src/payments-api` and the repository reads **Checkout missing**. On this Mac, **Locate…** opens a folder picker. On a peer, Desktop cannot browse that Machine's disk, so the row asks for a typed path. Yet the Machine already holds the answer: the renamed folder sits in its portfolio folder and its Git directory still carries the locator naming the missing repository.

## Observations (code at 54d73b2d3)

- The locator is a file, `<checkout>/.git/loopflow/<machine-id>/loopflow-repository`, holding a repository ID (`repository/location.rs`). Reading it needs no Git subprocess for a main checkout.
- `machine.state` builds `repositories` in `ops/machine_state.rs::repository_registrations`; `checkout_standing` yields `CheckoutMissing`. Every external read goes through `observe`.
- `portfolio.set` `relocate {repository, path}` already routes to a peer (`machine`), re-proves the move in `reconcile_locked`, repairs worktrees and moves every address at the old path together (`relocate_repository` updates by source path, so any ID registered there carries the others).
- Desktop computes `untracked` only for this Mac, from the local portfolio. Nothing reports a peer's untracked checkouts.
- `REVISION`/`MIN_REVISION` are 37 and compared exactly; registrations reject unknown and absent keys.

## What to build

Each Machine reports, on a missing registration, the checkouts in its portfolio folder that prove they are that repository. Desktop offers **Reconnect** on those rows, for this Mac and peers alike.

### Data

```rust
pub struct RepositoryRegistration {
    pub repository_id: WorkId,
    pub path: String,
    pub standing: RegistrationStanding,
    pub sentence: String,
    /// Main checkouts in this Machine's portfolio folder whose Git locator
    /// names an ID registered at `path`. Canonical paths, sorted. Empty unless
    /// `standing` is `checkout_missing`. A hint: `relocate` re-proves the move.
    pub candidates: Vec<String>,
}
```

Required key, no default, mirrored in `swift/Loopflow/Models/Contract/MachineState.swift`. Paths are plain strings like `path`; no candidate type until a second fact about one exists.

The sentence carries the finding so the CLI, Mobile and **Portfolio → All records** get it with no new code:
`Checkout missing at /src/payments. Found at /src/payments-api.` (several: `Found at A and B.`)

Protocol revision 38, `MIN_REVISION` 38: an un-updated peer reads `incompatible` with the existing fix sentence instead of failing to parse.

### Matching rule

A folder is a candidate for a missing registration at path `P` when all hold:

1. It is a non-hidden immediate child of `repo_root` (default `~/src`), in folder or manual mode.
2. `<child>/.git` is a directory (linked worktrees never qualify).
3. Its locator parses to an ID whose `repository_plans.repo` is `P`.
4. Its canonical path has no registration of its own.
5. The registration at `P` is selected, not removed, and `CheckoutMissing` (never `Temporary`, `NotSelected`, `EarlierId`).

An unreadable root, child or locator is no evidence: that folder is skipped and the reading succeeds. Empty `candidates` means "none in the portfolio folder", never "not on this Machine".

### Key functions

```rust
// repository/location.rs — observed reads only, no subprocess, no writes
pub(crate) fn moved_checkouts(
    root: &Path,
    machine: &MachineId,
    registered: &BTreeSet<PathBuf>,
) -> BTreeMap<RepositoryId, Vec<PathBuf>>;

// portfolio.rs — beside manual_paths; a failed config read is None
pub(crate) fn discovery_root(home: &Path) -> Option<PathBuf>;
```

`reading()` in `portfolio.rs` takes its root from the same resolution so the two cannot drift. `repository_registrations` runs the scan only when at least one registration is missing, then joins locator ID → plan path → the missing registration. Healthy Machines pay nothing; a Machine with a missing checkout pays one `read_dir` plus one small file read per child, all held as `observe` dependencies so a rename invalidates the reading.

### Desktop

`RepositoryCheckout` on a missing row:

- one candidate: **Reconnect**, then **Locate…**, **Remove**. Reconnect submits `.relocate(repository:, path: candidate)` through the existing `store.change(_:on:)`, which already drops a click against a stale or cached report.
- several candidates (copies of one Git directory): one line per path in `Typography.mono`, each with **Reconnect**.
- none: unchanged. **Locate…** keeps the picker here and the path field on a peer, for moves outside the portfolio folder.

`RepositoryStage.untracked` drops any path that is a local candidate, so the footer does not also offer **Add them** for the same folder.

## Demo

On a Dev build with a second Machine connected: on the peer, `mv ~/src/payments ~/src/payments-api`. In **Go → Repositories → Setup → Checkouts** the peer's row reads `Checkout missing at ~/src/payments. Found at ~/src/payments-api.` with **Reconnect**. One click; the row shows the new path, Work attached. No typing.

## Verify (headless)

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib ops::machine_state:: < /dev/null
```

New tests, each failing if the feature breaks:

- rename under the root → one candidate and the sentence; `portfolio::change_at(Relocate)` with that path → `Current`, `candidates` empty.
- original still live beside a copy → no candidates (not missing).
- candidate folder with its own registration, a linked worktree, a hidden folder, a garbage locator → none, reading succeeds.
- locator naming an earlier ID at the same path → candidate on the selected registration, and Relocate succeeds. If `reconcile_locked` refuses (`this Git directory already retains …` compares IDs, not addresses), fix that comparison in the same PR.
- `cache.capture` dependencies change after the rename.
- no missing registration → zero directory reads of the root.
- `tests/fixtures/dto/contract_machine_state.json` gains `candidates` on every row and one missing row with a candidate; Rust and Swift round-trips; an absent key fails in both.

Real check: `lf machine state --json | jq '.machines[].reading.value.repositories[] | select(.standing=="checkout_missing")'` in a temporary `LF_HOME` after a rename.

## Constraints

- A read never reconnects. Candidates are evidence; `relocate` holds authority and its refusals (live original, owned destination) stand.
- Scan only `repo_root`. Scanning the missing path's parent would catch renames elsewhere but stats every sibling's `.git`; under `~` that touches Documents and Desktop and can raise macOS privacy prompts from the server.
- No new table, no store write, no Git subprocess in the reading.

## Delete — do not maintain

Nothing is retired. Must survive: **Locate…** with its picker and the peer path field; `add` reconnecting by locator. Rewrite rather than append in `docs/surfaces.md` ("On a connected peer, enter the new path…"), `docs/server.md` (`machine.state` registration fields), `docs/troubleshooting.md`. Add `release/unreleased/moved-checkout-candidates.md` (update every Machine together; revision 38).

## Slices

1. `moved_checkouts` + `discovery_root` + registration field and sentence, with the Rust tests. Riskiest: the earlier-ID relocate case and observe invalidation.
2. Revision 38, DTO fixture, `server_schema.json`, Swift mirror and round-trip.
3. Desktop **Reconnect**, `untracked` filter, view tests, screenshots.
4. Docs and release note.

## Follow-ups (intent only)

- The Run-start `checkout_missing` error names the found path and the exact `lf repo --relocate` command.
- Mobile shows Reconnect on the same field.

## Visual Intent

- **Chrome budget.** No new chrome. One more quiet button in an existing row's trailing controls (three at most: Reconnect, Locate…, Remove). Folds the peer path field out of the common case.
- **Hierarchy.** The row is unchanged at a squint: Machine name, then the sentence. Reconnect leads the controls because it is the likely action; it stays `.quiet`, not prominent, since a missing checkout is not an alarm. Candidate lines appear only when there are several.
- **Surfaces and themes.** Reuses `MetaText`, `LoopflowButtonStyle(.quiet)`, `Typography.mono`, `InlineCallout` for failures. No new primitive, no color; the row stays neutral in all themes.
- **Visual verification.** Add catalog states for a missing row with one and with two candidates (local and peer). Inspect the PNGs in Loopflow Dark, Loopflow Light and Terracotta before publishing.
