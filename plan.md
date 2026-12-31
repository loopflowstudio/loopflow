# Whole file for a pinned turn, without a checkout

Task a7521b. Follow-up to 9fdcad (PR #2506), ship-review f1 choice 1a.
Indivisible change: one protocol revision, one PR, Desktop flow.

## Observations (at 4dbf19b724)

- A pinned turn in Companion **Changes** lists files and patches through
  `session.turn_changes` / `session.turn_patch`, which read the Session's
  retained capture commits (`refs/lf/turns/<session_id>/*`) and need no
  Workspace.
- **Whole file** is the one read left on the checkout.
  `WorkChangesView.toolbar(_:canReadFile:)` shows the button only when
  `projection.checkout(for: turn.address)` is non-nil, and
  `WorkSourceView` calls `workspace.file.read` with `at:` set to the capture
  OID. So with a live checkout it already reads the capture commit, just
  through the wrong door.
- Consequences today: no checkout, no button. Two live Workspaces for the
  Work, no unique checkout, so an open Whole file snaps back to the diff
  (`pinnedTurnSurvivesZeroOneAndMultipleCheckouts` pins this).
- `committed_file_snapshot(worktree, commit, path, max_bytes)` in
  `ops/workspace/files/read.rs` already does the whole job against any repo
  path and commit: `ls-tree -l`, size and binary sniff, 1 MB text cap,
  `WorkspaceFileSnapshot`. It is private.
- `turn_snapshots::retained_pair` already resolves the Session's repository
  (cwd, else `record.repo`) and proves the `(before, after)` pair is retained.

## What to build

A pinned turn offers **Whole file** always. It reads the selected side of the
turn from the Session's captures, so it behaves the same with zero, one, or
several checkouts. Workspace changes are untouched.

### Wire: `session.turn_file` (protocol 71, exact match)

```
{"kind":"session.turn_file","session_id":…,"work_id":…|null,"machine":…|null,
 "before_oid":…,"after_oid":…,"side":"before"|"after","path":"src/retry.rs",
 "max_bytes":1048576|null}
→ WorkspaceFileSnapshot
```

- Same address and retention proof as its two siblings; catalog row
  `answer("session.turn_file").runs(OnMachineOrWork)`.
- `side` picks which capture; `path` is read literally at that commit. For
  the before side of a rename the client sends `old_path` (Desktop's
  `CompanionPatch.source(at:)` already picks it).
- Result reuses `WorkspaceFileSnapshot` unchanged: `revision` set for text,
  `read_only_reason` "A committed version is read-only.", `state: missing`
  when the path is absent on that side.
- Errors match the siblings: unknown Session → `not_found {id}`; pair not
  retained → `not_found {session_id, before_oid, after_oid}`.
- No restriction to the turn's changed-file list. The capture is the
  boundary, as the working tree is for `workspace.file.read`.

### Rust

- `contract`: `enum TurnSide { Before, After }` (snake_case, `#[non_exhaustive]`
  not needed: a turn has two sides).
- `turn_snapshots::RetainedPair`: add `repo(&self) -> &Path` and
  `commit(&self, side: TurnSide) -> &str`.
- `files::read_committed(repo, commit, path, max_bytes)`: export the existing
  `committed_file_snapshot` under this name; `files::read` calls it.
- `Read::SessionTurnFile { session_id, work_id, machine, before_oid,
  after_oid, side, path, max_bytes }` joins the existing three-variant arm in
  `read.rs`, after `retained_pair`.
- `REVISION`/`MIN_REVISION` 70 → 71; request fixture
  `session_turn_file.json`; regenerate `tests/fixtures/dto/server_schema.json`
  and the handshake fixtures; `release/unreleased/protocol-71-turn-file.md`.

### Swift

- `ServedRead.sessionTurnFile(session:task:machine:before:after:side:path:maxBytes:)`,
  `RegistryQuery.sessionTurnFile(...)`, `TurnSide` mirror, revision 71.
- `WorkSourceView` takes what to read instead of a `WorkspaceAddress`:

  ```swift
  enum SourceOrigin: Hashable {
      case workspace(WorkspaceAddress, at: String?)
      case turn(SessionTranscriptKey, before: String, after: String, side: TurnSide)
  }
  ```

  One `RegistryQuery.file(_ origin:, path:, maxBytes:)` switches on it. The
  Files reader passes `.workspace`.
- `WorkChangesView`: `CompanionPatch.source(at:)` returns the side
  (`old: Bool`) alongside path and line; the view builds the origin from
  `source`. Drop `canReadFile` and `preview(checkout:)`'s parameter: a turn
  never consults `location.checkout` for reading. Whole file for a
  `.workspace` source is unchanged (it always has its address).
- `location.checkout` survives for review-note ownership and the
  **Workspace changes** button only.

## Demo

Open a Chat turn in Changes, remove the Workspace (`lf ws rm`), reopen the
pinned turn: the diff still shows, **Whole file** is there, pressing it shows
the after-side source at the cursor line; on a removed line it shows the
before side. Report two Workspaces for the Work: Whole file stays open.

## Verify

- `cargo test -p loopflow --test served_reads turn_patch_and_fork_survive_removing_the_last_workspace`
  extended after the worktree is removed: after side of `source.txt` is
  `after\n`, before side is `before\n`; before side of `new.txt` in the
  first turn is `missing`; the rename turn reads `new.txt` on before and
  `[id].txt` on after; `binary.dat` is `binary`; swapped OIDs are
  `not_found`; `max_bytes: 0` returns `truncated` with `size_bytes`.
- `cargo test -p loopflow schema` (fixture and schema round-trip), Swift
  `ServerProtocolTests` request parity against `session_turn_file.json`.
- `WorkCompanionTests.pinnedTurnSurvivesZeroOneAndMultipleCheckouts`
  inverted: Whole file present with zero checkouts, and **Back to diff**
  still present after the second Workspace appears. Fixture query answers
  `.sessionTurnFile`.
- Snapshot scene `Turn changes without a checkout`: replace the
  `Whole file == nil` expectation with an enabled button, and add a capture
  with Whole file open. `uv run python scripts/loopflow-dev.py screenshots
  --themes "Loopflow Dark,Loopflow Light,Terracotta"`, then inspect
  `work-turn-changes*` PNGs.

## Delete — do not maintain

- `canReadFile` and the `checkout` parameter of `preview`; the
  `if companion.diff.whole, let files = checkout` fallback to the diff.
- The test expectation "The diff replaces Whole file when no checkout is
  unique" and the two `Whole file == nil` assertions for turns.
- `docs/surfaces.md` sentences "**Whole file** needs the Session's checkout…
  If that checkout disappears, the diff returns." Replace with one clause in
  the Open in Changes sentence. `docs/server.md` gains `turn_file` in the
  `session.*` row and the turn-reads section; `docs/view-ontology.md` row too.
- Must survive: `workspace.file.read` with `at`, used by Files and by Whole
  file in Workspace changes.

## Slices

1. Rust read + extended served test (the risk: capture commits readable from
   `record.repo` after `worktree remove`; the patch read already proves it).
2. Protocol 71, fixtures, schema, release note, docs.
3. Swift wire + `SourceOrigin` + `WorkChangesView`, tests.
4. Screenshots in the three themes.

## Visual Intent

- **Chrome budget.** No new chrome. The existing quiet **Whole file / Back to
  diff** toolbar button stops being conditional for turns; nothing is added
  to the pane header.
- **Hierarchy.** Unchanged: the diff or source surface dominates; the
  `before → after` meta line and toolbar recede. The toolbar no longer shifts
  when a checkout appears or disappears.
- **Surfaces and themes.** Reuses `CodeSurface`, `ReadingView`, `StateView`,
  `LoopflowButtonStyle(.quiet)`. No new tokens or colors.
- **Visual verification.** `work-turn-changes` PNGs (diff, and Whole file
  open) inspected in Loopflow Dark, Loopflow Light, and Terracotta.

## Not in this change

Loopflow Mobile's **Whole file** (`MobileSheetContainerView`) still reads the
Workspace. Whether Mobile opens turn patches without a checkout was not
traced here.
