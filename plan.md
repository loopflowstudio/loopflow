# Open in Changes reads the turn from its Session

Indivisible change, one PR: the wire addition, protocol revision 69, and the
Desktop switch land together because the revision is an exact match. Roughly
150 Rust lines, 150 Swift lines, plus fixtures, tests and docs.

## The problem

A Chat turn card and **Open in Changes** show the same turn through two
owners. The card asks the Session (`session.turn_patch`), which reads retained
snapshot refs and works after the checkout is gone. Open in Changes asks a
live Workspace (`workspace.changes` / `workspace.diff` with `head` set), so:

- With the checkout removed, the card still expands but has no **Open in
  Changes** button (`openChanges: files.map { … }` in
  `WorkSessionDeckView.swift:745` is nil), and a saved pin lands on
  "No Workspace yet".
- The server guesses "this is a turn" from `head.is_some()` and hides `.lf/`
  for every commit comparison, including `lf work diff --head` on ordinary
  commits (#2502).
- Two Git argument builders produce the same turn's patch
  (`turn_snapshots::diff_args` with `--no-textconv`,
  `CheckoutComparison::diff_args` without).

## What to build

A turn's file list and per-file patch are Session reads. Desktop's pinned
Changes pane uses only those, so it opens for any turn the card can expand.
`workspace.*` goes back to comparing commits literally.

### Demo

1. In a Session, run a turn that edits two source files. End it.
2. Remove the checkout (`lf ws` delivery, or `git worktree remove`).
3. In Desktop Chat, expand the turn card. **Open in Changes** is there.
4. Click it. The Companion shows `before → after`, a file menu with exactly
   the card's file count and per-file `+a −r`, and each file's diff. `j`/`k`
   and `n`/`p` work. No Workspace picker, no "No Workspace yet".

Before this change step 3 has no button.

## Data structures

### Wire (protocol revision 69)

New read, routed like `session.turn_patch` (`OnMachineOrWork`):

```json
{"kind":"session.turn_changes","session_id":"…","work_id":null,"machine":null,
 "before_oid":"…","after_oid":"…"}
```

```rust
/// The files one turn changed, from the same numstat the card counts.
pub struct SessionTurnChanges {
    pub before_oid: String,
    pub after_oid: String,
    pub files: Vec<SessionTurnFile>,
}

pub struct SessionTurnFile {
    pub path: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub old_path: Option<String>,   // set for a rename or copy
    /// None for a binary file: unknown, not zero.
    #[serde(deserialize_with = "Option::deserialize")]
    pub lines: Option<ChangedLines>,
}
```

Not `WorkspaceChangesSnapshot`: a snapshot pair has no `commits`, `scratch`,
or committed/staged/unstaged/untracked layers, and filling them would be
invented facts. `ChangedLines` is reused; it moves to
`loopflow_model::contract` beside `SessionTurnDiff` so `git::turn_snapshots`
does not import from `ops`.

`session.turn_patch` gains one required-nullable key:

```rust
SessionTurnPatch { session_id, work_id, machine, before_oid, after_oid,
    #[serde(deserialize_with = "Option::deserialize")] path: Option<String> }
```

`path: null` is today's whole-turn patch. With a path, the result is that
file's patch and `WorkspaceDiffSnapshot.path` echoes it (Desktop matches the
loaded patch to the selected file by that field). The result type stays
`WorkspaceDiffSnapshot`.

### Desktop address

```swift
public struct Turn: Codable, Hashable, Sendable {   // ViewAddress.Turn
    public let session: String
    public let work: WorkId?      // the Session read's routing hint
    public let machine: String?
    public let before: String
    public let after: String
}
```

The pin now names who owns the turn. `.changes(checkout:turn:)` keeps its
shape; with a turn, `checkout` is only the optional live checkout for
**Whole file**.

```swift
enum ChangesSource: Hashable {            // WorkChangesView's one input
    case workspace(WorkspaceAddress)
    case turn(ViewAddress.Turn, live: WorkspaceAddress?)
}
```

The view's list state becomes rows of `path` + `lines` (all the picker and
`DiffPosition.moveFile` read), built from either `WorkspaceChangedFile` or
`SessionTurnFile`.

## Key functions

`rust/loopflow-execution/src/git/turn_snapshots.rs`

```rust
/// One numstat read: `--numstat -z --find-renames` through diff_args.
fn files(repo: &Path, before: &str, after: &str) -> Result<Vec<SessionTurnFile>>;

/// The retained pair for two OIDs, or None. Shared by both reads below.
fn retained_pair(store, record, before_oid, after_oid)
    -> Result<Option<(PathBuf, String, String)>>;

pub fn turn_changes(store, record, before_oid, after_oid)
    -> Result<Option<SessionTurnChanges>>;

pub fn turn_patch(store, record, before_oid, after_oid, path: Option<&str>)
    -> Result<Option<Vec<u8>>>;
```

- `stats()` becomes a fold over `files()`, so `SessionTurnDiff.files` equals
  `turn_changes.files.len()` by construction, not by a parity test.
- `turn_patch` with a path looks the path up in `files()` and appends
  `old_path` then `path` after `NON_SOURCE_PATHSPECS`, the same rename rule
  `CheckoutComparison::tracked_patch` uses. A path the turn did not change, or
  one under `.lf/`, returns an empty patch.
- `read.rs` validates `path` with `validate_workspace_relative_path` before
  the call, and answers both reads from the existing
  `SessionTurnDiffs | SessionTurnPatch` arm.

`swift/`

- `RegistryQuery.sessionTurnChanges(session:task:machine:before:after:)`;
  `sessionTurnPatch` gains `path:`. Mobile and the Chat card pass `nil`.
- `WorkSessionDeckView`: `openChanges` is always set; it builds the `Turn`
  from `key.sessionId`, `key.task`, `key.machineId` and passes `files` as the
  optional checkout.
- `WorkDetailView`: a `.changes` target with a turn renders `WorkChangesView`
  directly, outside `checkoutMode`. Notes still resolve their owner through
  `pageOwner(live, asking: binding)`, which already accepts nil.
- `WorkChangesView`: both `.task` reads switch on `ChangesSource`.
  Machine-unavailable state reads `turn.machine`.

## Failure and absence

- Unknown Session: `not_found` with `data.id` (unchanged).
- Pair outside the retained window (64 captures, 14 days) or repository
  missing on the Machine: `not_found` with `session_id`, `before_oid`,
  `after_oid`, the same answer for both reads. Desktop shows
  "Changes unavailable" with the reason and Retry through `ReadingView`.
- A turn that changed only `.lf/`: empty `files`; the pane shows
  "No changes".
- Per-file patch over 1 MB: first 1 MB, `truncated: true`, existing callout.
- A pinned turn saved before this build has no `session`. It must not break
  restoring a window: `Target.init(from:)` decodes `turn` with `try?`, so an
  old pin opens plain Workspace changes.

## Constraints

- Zero defaults on the new DTOs; required-nullable keys fail when absent, in
  Rust and Swift. Fixtures: `session_turn_changes.json` (request),
  `session_turn_changes_answer.json`, updated `session_turn_patch.json`,
  round-tripped in `schema.rs`, `ServerProtocolTests` and `DTOFixtureTests`.
- Protocol 69, exact match: `machine/wire.rs`, the hello / welcome / status /
  readiness fixtures, `ServerProtocol.swift`, `server_schema.json`,
  `docs/server.md:20`, and `release/unreleased/protocol-69-turn-changes.md`.
- No SQLite migration. No new Git refs. Reads stay bounded by
  `GIT_OUTPUT_BYTES` and the 1 MB patch cap.
- Composes only from existing `LoopflowDesign` controls.

## Delete — do not maintain

- The `if self.head_commit.is_some() { NON_SOURCE_PATHSPECS }` branch in
  `CheckoutComparison::diff_args` and its import. `head` on `workspace.*`
  then means a literal commit comparison again, `.lf/` included. Must
  survive: `head` itself (the CLI's `lf work diff --head`), the `fixed`
  branches in `inventory` / `untracked` / `scratch`.
- Unit test `commit_comparisons_exclude_only_the_root_lf_directory`, and the
  `workspace.*` half of served test
  `turn_pair_matches_chat_for_a_bound_session_in_an_unbound_checkout`
  (rewritten against the Session reads).
- `docs/server.md` and `docs/surfaces.md` sentences saying `head` excludes
  `.lf/`, the "empty patch for a `.lf/` path" bullet, and the same wording in
  the `--head` help in `rust/loopflow/src/lf/mod.rs`.
- Desktop: `head: turn?.after` and `base: turn?.before` arguments in
  `WorkChangesView`; `head:` stays on `RegistryQuery.workspaceChanges/Diff`
  only if another Swift caller sets it (none does today, so the Swift
  parameters go and the request encodes `head: null`).
- `checkouts(for:including:)`'s "turn opened from a separate, unbound
  checkout" branch, if nothing but the turn pin reached it.
- The `#expect(host.axElement("Open in Changes") == nil)` assertion in the
  `unboundPatch` snapshot scene: that scene is the no-checkout case and the
  button now belongs there.

## How to verify

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test served_reads turn_ < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib git::turn_snapshots:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --lib server::schema:: < /dev/null
uv run python scripts/loopflow-dev.py screenshots
```

Expected:

- `turn_patch_and_fork_survive_removing_the_last_workspace` also reads
  `session.turn_changes` after the worktree is removed: paths
  `["new.txt", "source.txt"]`, `files.len() == diff.files`, summed lines equal
  `(diff.added, diff.removed)`; `turn_patch` with `path: "source.txt"`
  returns only that file with `path` echoed; `path: ".lf/note"` returns an
  empty patch. This test fails on `f1fd48ec4c` (unknown operation).
- A rename turn: `old_path` set in the list, `rename from` / `rename to` in
  the per-path patch.
- A served `workspace.changes` with `head` set lists the committed `.lf/note`
  again.
- Screenshots: `work-unbound-changes` and the new no-checkout scene, read as
  PNGs in Loopflow Dark, Loopflow Light and Terracotta.

## Slices, riskiest first

1. **Server reads.** `files()`, `retained_pair`, `turn_changes`, `path` on
   `turn_patch`, the `read.rs` arm, catalog entry, and the removed-checkout
   served test. Proves the outcome headless.
2. **Wire pinning.** Fixtures, schema, protocol 69, Swift DTOs and request
   encoders, round-trip tests in both languages.
3. **Desktop.** `ViewAddress.Turn`, `ChangesSource`, the deck and detail
   wiring, `WorkFixtureTransport` answers, snapshot scenes, screenshots.
4. **Unwind.** Remove the `head` inference, its tests and doc sentences;
   release note.

## Visual Intent

- **Chrome budget.** Nothing added. With a turn pinned and no live checkout,
  the pane loses two controls: **Workspace changes** and **Whole file** are
  not drawn, because neither has anything to open. With a live checkout both
  stay as today. No Workspace picker appears above a pinned turn.
- **Hierarchy.** Unchanged: the diff surface dominates, the
  `before → after` `MetaLine` sits above the file menu, and
  `sidebarFirstControl.minY == topRowStage.minY` holds.
- **Surfaces and themes.** No new primitive, notice, badge or "checkout
  removed" label; the pane just works. Absence shows only as the existing
  `ReadingView` unavailable state with the server's reason.
- **Visual verification.** Run
  `uv run python scripts/loopflow-dev.py screenshots` and open the PNGs for
  `work-unbound-changes` (live checkout) and a new `work-turn-changes` scene
  (no live checkout, entered by pressing **Open in Changes** in the
  `unboundPatch` fixture) in Loopflow Dark, Loopflow Light and Terracotta.
  The scenes are fixture-fed, so the removed-checkout behavior itself is
  proved by the served Rust test.

## Follow-ups (not in this PR)

- **Whole file after removal.** Needs a Session read for one file at a
  snapshot (`session.turn_file`), then `WorkSourceView` takes a source like
  `ChangesSource`. Until then Whole file needs a live checkout.
- **Is tracked `.lf/` source work?** Still open from 9cae70; this change only
  stops `workspace.*` from taking a side.

## Placement

Task 9fdcad, already under LOO-1270 in the `flow` Wave.
