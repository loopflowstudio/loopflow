# Turn patches read from the Session, not a Workspace

Task 84454f. Follow-up to 24ab2c (PR #2485). Indivisible change, one PR (the
wire addition couples Rust, Desktop and Mobile). Wave: flow.

## Problem

A turn card in Chat shows "Checkout changes observed between snapshots · N
files · +a −r" and expands to the patch. The summary comes from
`session.turn_diffs`, keyed by Session. The patch comes from `workspace.diff`,
keyed by a live Workspace. Once the worktree is removed the summary still
arrives and the card can no longer expand.

The two reads already disagree about where captures live, and the list is the
one that is right.

## Observations (this Machine, 2026-12-31)

- `refs/lf/turns/<session>/<seq>` sit in the repository's common Git directory.
  Removing a worktree removes none of them.
- `turn_snapshots::checkout_captures` already resolves the capture repository
  as `worktree_root(record.cwd)`, else `record.repo`. So `session.turn_diffs`
  keeps answering after cleanup.
- Of the 400 newest Sessions, 351 have a missing `cwd`; all 351 have a `repo`
  that still exists (the main checkout).
- The main repository holds 7,821 turn refs for 3,256 Sessions. 3,160 of those
  Sessions (97%) have no checkout left. Two of one such Session's captures diff
  cleanly with `git -C <main repo> diff <before> <after>`.
- `stats` (the card's counts) excludes `.lf` via `NON_SOURCE_PATHSPECS`.
  `workspace.diff` does not. A turn that commits a tracked `.lf` file gets a
  patch with more files than its own summary names.
- `ops::turn_fork` reads `record.cwd` for `snapshot_head`, `task_create`,
  `task_checkout` and `main_repo_root`. It fails once the worktree is gone.
- Desktop resolves the card's checkout as the Session's Workspace, else the
  sole live Workspace of its Work on that Machine (`choices.count == 1`). PR
  #2485 lists the wrong-checkout case as a known risk.
- Captures expire: 64 per Session, 14 days. The list read already drops
  expired ones, so a card exists only while its refs do.

## What to build

One Session-keyed read, `session.turn_patch`, returns the patch between the two
captures of one turn interval. Every turn card uses it, whether the checkout
stands or not. `workspace.diff` stops being the card's source.

Session-keyed rather than repository-keyed: the Session is what the card
already has, what the refs are named by, what `session.turn_diffs` and
`session.turn_fork` route on, and what lets the server refuse an oid that is
not that Session's capture.

Fork follows the same repository, so the button inside an expanded card works
after cleanup too.

## Demo

Desktop: open a Session of a landed Task whose worktree was pruned in the last
14 days. Expand a turn card. The patch renders. Before this change the card is
a plain summary line with no disclosure.

Mobile: same Session, same card, same patch.

## Data structures

No new result type. The answer is the existing `WorkspaceDiffSnapshot`
(`base_commit` = before, `head_commit` = after, `path: null`), which
`SessionChatModel.TurnPatch` already consumes.

Request, in `Read` (`rust/loopflow/src/lf/commands/read.rs`):

```rust
/// The patch between one turn's two checkout captures.
#[serde(rename = "session.turn_patch")]
#[schemars(extend("x-result" = generator.subschema_for::<files::WorkspaceDiffSnapshot>()))]
SessionTurnPatch {
    session_id: LfSessionId,
    #[serde(deserialize_with = "Option::deserialize")]
    work_id: Option<WorkId>,
    #[serde(deserialize_with = "Option::deserialize")]
    machine: Option<MachineId>,
    before_oid: String,
    after_oid: String,
}
```

Catalog: `read("session.turn_patch").runs(OnMachineOrWork)`, beside
`session.turn_diffs`. Same `address_of!` arm as `SessionTurnDiffs`.

## Key functions

`rust/loopflow-execution/src/git/turn_snapshots.rs`:

```rust
/// The checkout while it stands, else the repository recorded at admission.
/// Captures live in the object store both share.
fn capture_repo(record: &LfSession) -> Option<PathBuf>

/// The patch for one interval of this Session. `Unretained` when the pair is
/// not a Start/End pair among its retained captures; `NoRepository` when
/// neither the checkout nor the recorded repository is on disk.
pub fn turn_patch(store, record, before_oid, after_oid) -> Result<TurnPatch>

#[non_exhaustive]
pub enum TurnPatch { Patch(Vec<u8>), Unretained, NoRepository }
```

- `capture_repo` is lifted out of `checkout_captures`; `latest_edit`,
  `session_turn_diffs`, `turn_patch` and `turn_fork` all use it.
- `turn_patch` validates with `pairs(&snapshots)`: one pair whose `first.oid`
  and `last.oid` equal the request and both have trees. No transcript join, no
  numstat.
- `stats` and `turn_patch` build their pathspec tail from one place
  (`-- . NON_SOURCE_PATHSPECS`), so the counts and the patch cover the same
  files.
- Patch flags: move `PINNED_PATCH_FLAGS` from `ops/workspace/files/diff.rs` to
  `git` (`pub(crate)`), used by both. Add `--find-renames --no-textconv`.

`rust/loopflow-execution/src/ops/workspace/files/diff.rs`: expose a
constructor that turns patch bytes into a `WorkspaceDiffSnapshot` through the
existing `CheckoutDiff::from_bytes` (1 MB truncation, binary detection).

`read.rs` handler: load the Session as `SessionTurnDiffs` does, call
`turn_patch`, map `Unretained` and `NoRepository` to `not_found`.

`ops/turn_fork.rs`: replace `record.cwd` with `capture_repo(&record)` for
`snapshot_head`, `task_create`, `task_checkout`, `main_repo_root`.

Swift:

- `RegistryQuery.sessionTurnPatch(session:task:machine:before:after:)`.
- Desktop `WorkSessionDeckView`: `readPatch` calls it with `key`; no `files`.
- Mobile `SessionTranscriptStream.loadTurnPatch(before:after:)`;
  `SessionChatContainerView` passes it; no `checkout`.
- `ChatTurnDiffCard` is unchanged. `openChanges` stays tied to a live
  checkout, so "Open in Changes" is absent after cleanup. `canNote` is
  unchanged.

## Failure and absence

Three distinct answers, never merged into an empty patch:

| State | Answer |
| --- | --- |
| Session unknown | `not_found`, `data.id` (as `session.turn_diffs`) |
| Pair is not a retained interval of this Session (expired, pruned, or foreign oid) | `not_found`, "This turn's checkout snapshots are no longer kept", `data.{session_id,before_oid,after_oid}` |
| No checkout and no recorded repository on disk | `not_found`, "The Session's repository is not on this Machine", `data.session_id` |

The card already renders a failure with "Retry patch". A patch over 1 MB
returns its first 1 MB with `truncated: true`.

A Session on a rental loses its captures at give-back (`refs/lf/turns/*` do not
block it). Its cards then fail the list read as they do today. Not changed here.

## Constraints

- Protocol 67 → 68, exact match, `REVISION` and `MIN_REVISION` together
  (`machine/wire.rs`). Add `release/unreleased/protocol-68-turn-patch.md`.
- Wire DTO rules: required-nullable `work_id` and `machine`, no defaults; pin
  the request in `rust/loopflow-execution/tests/fixtures/dto/server/session_turn_patch.json`,
  register it in `server/schema.rs`, regenerate `tests/fixtures/dto/server_schema.json`,
  decode in Swift `ServerProtocolTests`.
- The read is a served read: Git goes through `observe` / bounded output, no
  process cwd change. No migration, no store write.
- Retention (64 captures, 14 days) is unchanged.

## Visual Intent

- **Chrome budget.** None added, none removed. The card keeps its one
  disclosure row; no header, pane or composer change.
- **Hierarchy.** Unchanged: transcript content dominates, the card's summary
  stays `Typography.meta` secondary ink and collapsed by default. The only
  visible difference is that the chevron row appears where a bare summary line
  was.
- **Surfaces and themes.** Existing `ChatTurnDiffCard`, `codeWell`,
  `LoopflowButtonStyle`, `InlineCallout.diffTruncation`. No new primitive or
  color.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots`;
  inspect the Chat turn-card captures in `Loopflow Dark`, `Loopflow Light` and
  `Terracotta`, expanded, for a Session with no checkout.

## Verify

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test served_reads turn_patch < /dev/null
```

Expected: a test that records Start and End captures in a linked worktree,
runs `git worktree remove --force`, then asks `session.turn_patch` and gets the
edit's patch; a foreign oid gets `not_found`; a tracked `.lf` change is in
neither the counts nor the patch.

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib ops::turn_fork < /dev/null
```

Expected: fork succeeds from a Session whose worktree was removed.

Swift: `ChatTurnDiffTests` shows a card expandable with no checkout;
`ServerProtocolTests` decodes the request fixture.

## Measurement

Before: 3,160 of 3,256 Sessions with retained captures on this Machine (97%)
have cards that cannot expand. After: all 3,256 can, for as long as the 14-day
window holds their refs. Recount with the `for-each-ref refs/lf/turns` join
against `agent_sessions.cwd`.

## Delete — do not maintain

- The card's `workspace.diff` path: `readPatch: files.map { … workspaceDiff }`
  in `WorkSessionDeckView`, `readPatch: checkout.map { … }` in
  `SessionChatContainerView`. `workspace.diff` itself survives for Changes,
  drafts and `lf work diff`.
- The card's dependence on Desktop's sole-live-Workspace guess. The guess
  survives for pages, completions and "Open in Changes".
- `docs/server.md`, "To compare one turn's snapshots, pass `before_oid` as
  `base`…": replace with the new read.
- Tests asserting a summary-only card when no checkout resolves, and any
  served-read test that feeds turn oids to `workspace.diff`.
- The inline repository resolution inside `checkout_captures`, and
  `turn_fork`'s `record.cwd` reads.

## Slices (riskiest first)

1. `capture_repo` + `turn_patch` + the removed-worktree test in
   `turn_snapshots.rs`. Proves the store read and the shared pathspec.
2. Wire: `Read::SessionTurnPatch`, catalog row, handler, fixtures, schema,
   protocol 68, release note, `docs/server.md`.
3. Swift: query, Desktop and Mobile `readPatch`, tests, screenshots.
4. `turn_fork` on `capture_repo`, with its removed-worktree test.

## Open

See `.lf/scratch/questions.md`.
