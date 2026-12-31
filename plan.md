# Open in Changes reads the turn from its Session

Indivisible change, one PR: the wire addition, protocol revision 69 (exact
match), the Desktop switch, the Mobile `path: null` update, and the unwind of
`workspace.*`'s `head.is_some()` inference land together.

## Outcome & demo

A Chat turn's file list and per-file patches are Session reads backed by
retained turn-boundary Git refs (`refs/lf/turns/<session_id>/*`), so **Open in
Changes** works whenever the turn card can expand — even after the checkout is
removed or when a Work has several live checkouts. `workspace.changes` and
`workspace.diff` go back to comparing commits literally, without guessing
"turn" from `head.is_some()` or maintaining a second diff argument builder for
turn pairs.

### Headless acceptance check

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test served_reads turn_ < /dev/null
```

In `turn_patch_and_fork_survive_removing_the_last_workspace` (after the
worktree is removed and `store.live_workspaces()` is empty):

1. `session.turn_changes` for `(before_oid, after_oid)` returns
   `["new.txt", "source.txt"]`, `files.len() == diff.files`, summed lines equal
   `(diff.added, diff.removed)`, and excludes the committed `.lf/note`.
2. `session.turn_patch` with `path: Some("source.txt")` returns only
   `source.txt`'s patch with `path == Some("source.txt")`; `path: Some(".lf/note")`
   and an untouched path return an empty patch (`patch: ""`, `binary: false`,
   `truncated: false`), and so do `../x`, `/abs` and `""`: a path reaches Git
   only when it equals one `files()` reported.
3. A rename turn reports `old_path: Some(...)` in `session.turn_changes` and
   `rename from` / `rename to` in per-path `session.turn_patch`.
4. A served `workspace.changes` with `head` set lists the committed `.lf/note`
   again.

### Interactive Desktop check

1. Run a turn that edits two source files, then remove the checkout.
2. In Desktop Chat, expand the turn card: **Open in Changes** is present.
3. Click it: Companion opens `before → after`, lists the exact card file count
   and per-file `+a −r`, renders each file's diff, and supports `j`/`k` and
   `n`/`p`. Neither **Workspace changes**, **Whole file**, a Workspace picker,
   nor "No Workspace yet" appears.

## Noun inventory

| Noun | Disposition | Rationale / distinct behavior |
| --- | --- | --- |
| `session.turn_changes` (`Read::SessionTurnChanges`, `SessionTurnFile`) | **survives** (new) | Answers `Vec<SessionTurnFile>` (like `session.turn_diffs` answers a bare list): the source files with `old_path` + nullable `ChangedLines` for one retained pair, without a live Workspace. Needed beside the whole-turn patch because that patch is cut at 1 MB, so a client-side parse lists fewer files than the card counts on a large turn. Separate from `WorkspaceChangedFile` because a capture pair has no working-tree layers (`committed`/`staged`/`unstaged`/`untracked`). |
| `SessionTurnChanges` wrapper (`before_oid`, `after_oid`, `files`) | **deleted** (never built) | Only echoed two request fields around the list. |
| `session.turn_patch` (`path: Option<String>`) | **survives** (reshaped) | Adds required-nullable `path` to the existing Session read instead of adding a third RPC (`session.turn_file_patch`). `path: null` returns the whole-turn patch for Chat cards; `path: "<rel>"` returns one file's patch with `WorkspaceDiffSnapshot.path` echoed. |
| `ChangedLines` (`loopflow_model::contract`) | **collapsed** | Moved from `loopflow_execution::ops::workspace::files::diff` into `loopflow_model::contract` (and hoisted out of `WorkspaceChangedFile` in Swift) so `WorkspaceChangedFile` and `SessionTurnFile` share one wire type and `git::turn_snapshots` does not depend on `ops`. |
| `ViewAddress.Turn` | **survives** (reshaped) | `{ machine: String, session: String, before, after }`: the Session's Machine (where the refs live), the Session, and the capture pair. No `work`, no nullable route `machine`, no `checkout`: the route comes from `deck.transcriptKey(for:in:)` and the live checkout from `projection.checkouts(for: .session(...))` at render, the same owners the card uses, so the card and Changes cannot route differently and a moved Work owner or removed checkout needs no stored value to go stale. |
| `ViewAddress.Target.turn(Turn)` | **survives** (new case, mode `.changes`) | Replaces the `turn:` half of `.changes(checkout:turn:)`, which becomes `.changes(checkout:)`. A turn is not a Workspace comparison with an optional extra; the product type allowed `(checkout, turn)` pairs where the checkout was only a hint. |
| `ChangesSource` (Desktop `WorkChangesView`) | **survives** (new) | View input mirroring the two targets: `.workspace(WorkspaceAddress)` or `.turn(ViewAddress.Turn)`. The live checkout is computed in the view, not carried. |
| `ChangesFileRow` (Desktop `WorkChangesView`) | **collapsed** | Private 3-field projection (`path`, `lines`, `id`) built from either `WorkspaceChangedFile` or `SessionTurnFile` so `DiffPosition.moveFile` and the file picker share one code path. |
| `CheckoutComparison::diff_args` `.lf/` exclusion (`if self.head_commit.is_some()`) | **deleted** | Removed with its `NON_SOURCE_PATHSPECS` import; `workspace.*` commit comparisons no longer guess whether a request is a turn. |
| `workspace.changes` / `workspace.diff` `head` parameter | **survives** | Still owned by `lf work diff --head` (CLI literal commit comparison). Removed from Swift's `RegistryQuery.workspaceChanges`/`workspaceDiff` convenience methods (which encode `head: nil`), while keeping `ServedRead` 1-to-1 with Rust `Read`. |
| `WorkTreeProjection.checkouts(for:including:)` | **survives** | Still reached when clicking **Workspace changes** from a bound Session's unbound checkout on a Work page (`case .changes(let checkout, nil)` -> `checkoutMode(including: checkout)`). |

**Migration-only pieces:**
- None in Swift: a pre-rev-69 pin (`changes { checkout, turn }`) decodes as
  `.changes(checkout:)` because that case no longer reads a `turn` key. Assert
  it in `WorkReviewTests.reviewRestoresLegacyPreferencesAndPreciseSelections`.
- Protocol revision bump `68 → 69` (exact match in Rust, Swift, fixtures,
  `server_schema.json`, `docs/server.md`, and `release/unreleased/`). No SQLite
  migration.

## Source of truth & affected surfaces

**Canonical source of truth:** retained turn-boundary Git refs
(`refs/lf/turns/<session_id>/*`) read by
`rust/loopflow-execution/src/git/turn_snapshots.rs` via one shared
`retained_pair(store, record, before_oid, after_oid)` and one numstat reader
`files(repo, before, after)`.

- `stats()` folds `files()`, so `SessionTurnDiff.files`, `.added`, and
  `.removed` equal `session.turn_changes` by construction.
- `turn_patch(..., Some(path))` looks up `path` in `files()` (which already
  applied `NON_SOURCE_PATHSPECS`). Absent paths (unchanged, `.lf/`, missing,
  or malformed) return an empty patch without spawning another `git` process. Present paths
  run `git --literal-pathspecs diff --no-textconv <PINNED_PATCH_FLAGS> --find-renames <before> <after> -- [old_path] <path>`.
  Omitting `"."` avoids matching the whole tree; `--literal-pathspecs` prevents
  glob/magic interpretation on names like `app/[id].tsx`; and because `files()`
  already excluded `.lf/`, a file moved out of `.lf/` has `old_path: None` and
  diffs as a plain addition.

### Consumers

| Surface | Reads used | Behavior |
| --- | --- | --- |
| **Desktop Chat turn card** (`WorkSessionDeckView`) | `session.turn_diffs`, `session.turn_patch(path: nil)` | Unchanged patch rendering; `openChanges` is always populated and navigates to `.turn(.init(machine: address.machine, session: address.id, before:, after:))`. |
| **Desktop Companion Changes** (`WorkDetailView`, `WorkChangesView`) | `.workspace`: `workspace.changes` + `workspace.diff(head: nil)`. `.turn`: `session.turn_changes` + `session.turn_patch(path:)` | Pinned turns render outside `checkoutMode`. The route is `deck.transcriptKey(for: .init(machine: turn.machine, id: turn.session), in: projection)`. `live` is the single entry of `projection.checkouts(for: .session(machineId: turn.machine, id: turn.session)).filter { $0.machine == turn.machine }`, else `nil`. **Whole file** draws only when `live != nil`; **Workspace changes** draws when `!projection.checkouts(for: window.canvas, including: live).isEmpty` and navigates to `.changes(checkout: live)` (so a 2-checkout Work can always return to the Workspace picker, while a removed-checkout Session shows neither button). Machine unavailability is `machineUnavailability(turn.machine)`. Line notes resolve owner via `projection.pageOwner(live, asking: binding)`. |
| **Mobile Chat** (`SessionTranscriptStream`, `WorkFeedTests`) | `session.turn_diffs`, `session.turn_patch(path: nil)` | Adds explicit `path: nil` on `sessionTurnPatch`; Mobile has no Open in Changes pane. |
| **CLI** (`lf work diff [--head] [--files]`) | `workspace.changes`, `workspace.diff` | Literal commit comparison again (`.lf/` included when tracked). |
| **Docs & Schema** | `docs/server.md`, `docs/surfaces.md`, `docs/view-ontology.md`, `rust/loopflow/src/server/README.md`, `tests/fixtures/dto/server_schema.json`, `rust/loopflow/src/lf/mod.rs` | Document `session.turn_changes`, `session.turn_patch.path`, rev 69, and literal `workspace.*` commit comparisons. |

### Absence & error states

- **Unknown Session:** `not_found` with `data: {"id": session}` (unchanged).
- **Pair outside retention window (64 captures / 14 days) or repo missing on Machine:**
  `not_found` with `data: {"session_id", "before_oid", "after_oid"}` for both
  `session.turn_changes` and `session.turn_patch`. Desktop shows existing
  `ReadingView` `"Changes unavailable"` / `"Diff unavailable"` with Retry.
- **Malformed `path` on `session.turn_patch`** (empty, absolute, `..`): not
  in `files()`, so the same empty patch as any untouched path. No separate
  error and no path validator.
- **Turn changed only `.lf/`:** `session.turn_changes` returns `files: []`;
  Desktop shows `StateView("No changes")`.
- **Binary file in `session.turn_changes`:** `lines: null` (unknown, not zero);
  `session.turn_patch` sets `binary: true`.
- **Per-file patch > 1 MB:** truncated to first 1 MB with `truncated: true`
  and existing `InlineCallout.diffTruncation`.
- **Checkout removed while viewing **Whole file**:** `live` becomes `nil`;
  `preview()` guards `companion.diff.whole` on `let live` so it falls back to
  the diff instead of failing on a dead checkout.

## Design details

### Wire (protocol revision 69)

`rust/loopflow-model/src/contract/session_turn_diffs.rs`:

```rust
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangedLines {
    pub added: u64,
    pub removed: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionTurnFile {
    pub path: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub old_path: Option<String>,
    /// None for a binary file: unknown, not zero.
    #[serde(deserialize_with = "Option::deserialize")]
    pub lines: Option<ChangedLines>,
}
```

`rust/loopflow/src/lf/commands/read.rs` + `rust/loopflow/src/server/catalog.rs`:
- New `Read::SessionTurnChanges { session_id, work_id, machine, before_oid, after_oid }`
  (`"session.turn_changes"`, `x-result` `Vec<SessionTurnFile>`,
  `read("session.turn_changes").runs(OnMachineOrWork)` like `session.turn_diffs`).
- `Read::SessionTurnPatch` gains required-nullable
  `#[serde(deserialize_with = "Option::deserialize")] path: Option<String>`.
- `WorkspaceDiffSnapshot::from_patch_bytes(before, after, path, bytes)` echoes
  the requested `path`.
- Both variants share the `SessionTurnDiffs | SessionTurnChanges | SessionTurnPatch`
  arm in `read_here_until`, plus `address_of!`, `argv`, `directory_mut`, and the
  exhaustive match in `served_reads.rs`.

### Numstat `-z` parser (`turn_snapshots::files`)

Probed output of `git diff --no-textconv <PINNED_PATCH_FLAGS> --numstat -z --find-renames before after -- . :(exclude).lf`:
- Normal text: `2\t1\tplain.txt\0` -> `lines: Some(ChangedLines { added: 2, removed: 1 })`, `old_path: None`, `path: "plain.txt"`.
- Binary: `-\t-\tbin.dat\0` -> `lines: None`, `old_path: None`, `path: "bin.dat"`.
- Rename/copy (text, pure, or binary, including `\t`/`\n` in paths):
  `1\t0\t\0old\tname.txt\0new\nname.txt\0` — empty path after the second `\t`
  means consume the next two NUL-terminated records as `old_path` and `path`.
- `stats()` folds `files()` (treating `lines: None` as `(0, 0)`), guaranteeing
  exact parity with `SessionTurnDiff`.

### Swift DTOs & Desktop wiring

- `swift/Loopflow/Models/WorkspaceChanges.swift`: hoist top-level
  `public struct ChangedLines: Codable, Hashable, Sendable`.
- `swift/Loopflow/Models/Contract/SessionTurnDiff.swift`: add
  `SessionTurnFile` using `decoder.contractFields`
  and `decode(Type?.self, forKey:)` so absent nullable keys fail decoding.
- `swift/Loopflow/Services/RegistryQuery.swift`:
  - Add `ServedRead.sessionTurnChanges(session:task:machine:before:after:)` and
    `RegistryQuery.sessionTurnChanges(...) -> [SessionTurnFile]`.
  - Add `path: String?` to `ServedRead.sessionTurnPatch` and
    `RegistryQuery.sessionTurnPatch(..., path: String? = nil)`.
  - Remove unused `head:` parameter from `RegistryQuery.workspaceChanges` and
    `RegistryQuery.workspaceDiff` (they encode `head: nil`; `ServedRead` keeps
    `head:` to match the wire enum).
- `swift/Loopflow/Models/ViewAddress.swift`:
  - `ViewAddress.Turn { machine: String, session: String, before: String, after: String }`.
  - `Target` gains `case turn(Turn)`; `.changes` loses its `turn:` payload and
    stops decoding the `turn` field. `Target.mode` maps `.turn` to `.changes`,
    and `WorkCompanionStore.select` resets `diff` for a new `.turn` as it does
    for `.changes`.
- `swift/LoopflowMac/Work/WorkChangesView.swift`:
  - Input becomes `source: ChangesSource` (`.workspace(WorkspaceAddress)` |
    `.turn(ViewAddress.Turn)`); for a turn the view derives the route and
    `live` from the projection as in Consumers.
  - `changes` state stores `[ChangesFileRow]` (plus `hasFiles`), built from
    either `WorkspaceChangesSnapshot.files` or `[SessionTurnFile]`.
  - `.task(id: attempt)` and `load(_ path:)` branch on `source`.
  - Show **Workspace changes** when `!window.store.projection.checkouts(for: window.canvas, including: live).isEmpty`;
    show **Whole file** (and allow `companion.diff.whole`) only when `live != nil`
    (or `.workspace`).

## Boundaries & security

- **Bounds:** Turn retention stays at 64 captures / 14 days (`RETAIN`, `DAYS`).
  `git_stdout_bytes` caps output at `GIT_OUTPUT_BYTES` (4 MiB), and
  `CheckoutDiff::from_bytes` caps returned patches at `MAX_FILE_BYTES` (1 MB,
  setting `truncated: true`).
- **Untrusted input (`path`):** compared by string equality against `files()`
  (Git's own list for this pair, with `NON_SOURCE_PATHSPECS` applied). Only a
  matching path is passed to Git, with `--literal-pathspecs` after `--`, so
  traversal, absolute, flag-shaped and glob strings never reach it.
- **Security review:** Not required (`lf security-review` skipped). No auth,
  credential forwarding, outbound network, or Tailscale/install changes; only
  local read-only Git inspection over existing `OnMachineOrWork` session routes.

## What goes

**Deleted / unwound in this PR:**
- `if self.head_commit.is_some() { args.extend(NON_SOURCE_PATHSPECS); }` and
  the `NON_SOURCE_PATHSPECS` import in
  `rust/loopflow-execution/src/ops/workspace/files/diff.rs`.
- Unit test `commit_comparisons_exclude_only_the_root_lf_directory` in
  `rust/loopflow-execution/src/ops/workspace/files/diff.rs`.
- The `workspace.*` half of served test
  `turn_pair_matches_chat_for_a_bound_session_in_an_unbound_checkout` in
  `rust/loopflow/tests/served_reads.rs` (rewritten against `session.turn_changes`
  and `session.turn_patch`, plus explicit assertion that `workspace.changes`
  with `head` set includes committed `.lf/note`).
- `head:` parameters on `RegistryQuery.workspaceChanges` and
  `RegistryQuery.workspaceDiff` (3 test calls in `WorkCompanionTests.swift`
  switch to `sessionTurnPatch` or direct snapshot construction).
- `#expect(host.axElement("Open in Changes") == nil)` in `unboundPatch` in
  `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift` (button now belongs
  there; replace with pressing it in the new `work-turn-changes` scene).
- `onlyOpenInChangesRequiresOneLiveCheckoutOnTheSessionMachine` premise in
  `swift/LoopflowTests/WorkCompanionTests.swift` (replaced with coverage that
  `openChanges` is always present across 0, 1, and 2 live checkouts).
- Prose saying `workspace.*` `head` excludes `.lf/` in `docs/server.md`,
  `docs/surfaces.md`, and `--head` help text in `rust/loopflow/src/lf/mod.rs`.

**Explicit exclusions (not in this PR):**
- `session.turn_file` (reading **Whole file** after checkout removal) —
  follow-up Task.
- `lf work diff --head` and `workspace.*` `head` stay intact for literal commit
  comparisons.
- `WorkTreeProjection.checkouts(for:including:)` stays intact for switching
  from an unbound checkout's turn to its **Workspace changes** on a Work page.
- `SessionTurnFile.changes` (diff stop counts) omitted because Desktop Changes
  does not read it.

## Visual Intent

- **Chrome budget.** Zero chrome added. Keep the single measured `WindowHeader`
  and `PaneHeader` unchanged. With a turn pinned and no live checkouts for the
  place, the pane removes two controls (**Workspace changes** and **Whole
  file**) because neither has a target; with a live checkout both stay as
  today. No Workspace picker appears above a pinned turn.
- **Hierarchy.** Unchanged: the `DiffSurface` dominates in a one-second squint,
  the `before → after` `MetaLine` sits above the file `DropdownMenu`, and
  `sidebarFirstControl.minY == topRowStage.minY` holds.
- **Surfaces and themes.** Reuses only existing `LoopflowDesign` controls
  (`MetaLine`, `DropdownMenu`, `DiffSurface`, `ReadingView`, `StateView`,
  `InlineCallout`, `LoopflowButtonStyle`, `RexIconButton`). No new badge,
  notice, or "checkout removed" label — the pane simply works on the same
  stage level across all 24 themes. Absence uses existing `ReadingView`
  unavailable state with the server's reason.
- **Visual verification.** Run
  `uv run python scripts/loopflow-dev.py screenshots` and inspect PNGs for
  `work-unbound-changes` (live checkout), `work-unbound-patch` (card now shows
  **Open in Changes** with no checkout), and a new `work-turn-changes` scene
  (no live checkout, entered by pressing **Open in Changes** in the
  `unboundPatch` fixture) across `Loopflow Dark`, `Loopflow Light`, and
  `Terracotta`. Also run
  `scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'`.

## Passes

1. **Server reads & removed-checkout proof.** Move `ChangedLines` to
   `loopflow_model::contract` alongside `SessionTurnFile`. Implement `retained_pair`, `files()` (`--numstat -z` with
   rename/binary/tab/newline unit tests), `stats()` fold, `turn_changes`, and
   per-path `turn_patch` (`--literal-pathspecs`). Wire `Read::SessionTurnChanges`,
   `Read::SessionTurnPatch.path`, `catalog.rs`, and expand `turn_patch_and_fork_survive_removing_the_last_workspace`.
   Verify: `cargo test -p loopflow-execution --lib git::turn_snapshots::` and
   `cargo test -p loopflow --test served_reads turn_`.
2. **Wire pinning & protocol 69.** Bump `REVISION` / `MIN_REVISION` to 69 in
   `wire.rs` and `ServerProtocol.swift`, update hello/welcome/status/readiness
   and `session_turn_patch.json`, add `session_turn_changes.json` and
   `session_turn_changes_answer.json` (a bare array), regenerate
   `server_schema.json`, add Swift `SessionTurnFile` / hoisted `ChangedLines` and
   `RegistryQuery` encoders, and update Mobile's `sessionTurnPatch` call site.
   Verify: `cargo test -p loopflow --lib server::schema::` and Swift
   `ServerProtocolTests` + `DTOFixtureTests`.
3. **Desktop wiring & screenshots.** Reshape `ViewAddress.Turn`, add
   `Target.turn`, add `ChangesSource` and
   `ChangesFileRow`, update `WorkSessionDeckView`, `WorkDetailView`,
   `WorkChangesView`, `WorkCompanionTests`, `WorkReviewTests`,
   `ChatTurnDiffTests`, `WorkFeedTests` (iOS), and
   `OffscreenSnapshotHarnessTests` (new `work-turn-changes` scene). Inspect
   rendered PNGs across Loopflow Dark, Loopflow Light, and Terracotta.
4. **Unwind, docs & release note.** Remove `head.is_some()` `.lf/` exclusion
   from `CheckoutComparison::diff_args` and its unit test; update `served_reads`
   assertions for literal `workspace.changes` with `head`; update `--head` help
   text in `rust/loopflow/src/lf/mod.rs`. Run affected checks.

## Edited docs

Drafted ahead of implementation (no open design questions):
- `docs/server.md`
- `docs/surfaces.md`
- `docs/view-ontology.md`
- `rust/loopflow/src/server/README.md`
- `release/unreleased/protocol-69-turn-changes.md`

## Deferred findings

For `ship-review`; none block this outcome.

- **`Capture::tree()` returns a commit OID.** `before_oid` / `after_oid` are
  capture commits, and `session.turn_patch` answers in a
  `WorkspaceDiffSnapshot` whose `base_commit` / `head_commit` carry them. A
  rename-only follow-up (`Capture::commit()`), separate outcome.
- **Line notes on a pinned turn need a live checkout.** The note's Work is
  resolved through `live`; the Session's Work from the projection could own it
  instead. No real request yet; pairs with `session.turn_file`.
- **Considered and rejected: no new reads, parse the whole-turn patch in
  Desktop.** Zero wire change, but the 1 MB cut on the whole patch makes the
  file list shorter than the card's count on a large turn.
- **Pinned turn after Work ownership moves.** `transcriptKey` names the
  Session's Machine whenever it is not the Work's owner, so the read still
  lands where the captures are. Worth one assertion in `WorkCompanionTests`
  if cheap; not a target.

