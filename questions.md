# Open questions & resolved probes

## Assumed: `lf work diff --head` shows `.lf/` again

Removing `if self.head_commit.is_some()` from `CheckoutComparison::diff_args`
restores literal commit comparisons in `workspace.changes` and `workspace.diff`,
reversing the CLI half of #2502 and fixing the inconsistency where a clean tree
with `head: null` listed a tracked `.lf/` edit while `head: "head"` hid it.

## Assumed: `head` stays on `workspace.changes` / `workspace.diff`

No Desktop or Mobile caller sets `head` after this change, but
`lf work diff --head` is a documented CLI command (since #1814). Kept on the
wire and in `ServedRead`; dropped only from Swift's `RegistryQuery` convenience
methods (`workspaceChanges` / `workspaceDiff`), which always encode `head: nil`.

## Assumed: Whole file requires a live checkout (follow-up `session.turn_file`)

`WorkSourceView` reads `workspace.file.read` at a revision, which requires a
live `WorkspaceId`. Rather than adding a third Session read in this PR, pinned
turns without a live checkout omit **Whole file** (and **Workspace changes**
when no live checkouts exist for the place).

## Assumed: `session.turn_changes` answers `Vec<SessionTurnFile>`, not `WorkspaceChangesSnapshot`

A snapshot pair has no `commits`, `scratch`, or working-tree layers. Reusing
`WorkspaceChangesSnapshot` would invent empty/true placeholder fields.
`ChangedLines` is shared by moving it to `loopflow_model::contract` (and
hoisting it out of `WorkspaceChangedFile` in Swift). `SessionTurnFile` omits
diff stop counts (`changes`) because Desktop Changes does not read them.

## Assumed: a pinned turn stores only its Session and capture pair

`ViewAddress.Turn { machine, session, before, after }` under a new
`Target.turn`. The route (`deck.transcriptKey`) and the live checkout
(`projection.checkouts(for: .session(...))`) are derived at render, as the
card derives them. Old `changes { checkout, turn }` pins decode as plain
Workspace changes because `.changes` no longer reads `turn`; no `try?` is
needed and `DesktopPreferencesStore` is not reset. Supersedes the earlier
plan to persist `work` and a nullable route `machine`.

## Assumed: `session.turn_patch` has no invalid-path error

A path is only passed to Git when it equals one Git reported for the pair, so
`../x`, `/abs` and `""` return the same empty patch as an untouched file.

## Resolved by probe: `checkouts(for:including:)` must survive

`WorkCompanionTests.turnInAnUnboundWorkspaceOpensItsOwnChanges(sessionBound: true)`
opens a turn from a bound Session's unbound checkout on a Work page and then
clicks **Workspace changes** (`.changes(checkout: files)`).
`checkoutMode(including: checkout)` still needs `checkouts(for:including:)` to
keep that unbound checkout open on the Work page.

## Resolved by probe: **Workspace changes** button on multi-checkout Work

When a Work has 2+ live checkouts, `WorkSessionDeckView` passes `checkout: nil`
on **Open in Changes**. Showing **Workspace changes** whenever
`!projection.checkouts(for: window.canvas, including: live).isEmpty` lets the
person return to the Workspace picker instead of being trapped on the pinned
turn, while still hiding the button when no live checkouts exist.

## Resolved by probe: `git diff --numstat -z` and `--literal-pathspecs`

- `git diff --numstat -z --find-renames` emits `<added>\t<removed>\t<path>\0`
  for normal/binary entries (`-` for binary) and
  `<added>\t<removed>\t\0<old_path>\0<new_path>\0` for renames/copies (verified
  with tabs, newlines, pure renames, and binary renames).
- `turn_snapshots::diff_args` includes `"."` for whole-turn reads; appending a
  path after `"."` matches every file in the repo. For per-path `turn_patch`,
  look up `path` in `files()` first (which already excluded `:(exclude).lf` and
  stripped `.lf/` rename sources), return empty bytes if absent, and otherwise
  run `git --literal-pathspecs diff --no-textconv <PINNED_PATCH_FLAGS> --find-renames <before> <after> -- [old_path] <path>`.

## Implementation choices

Use catalog `answer` for `session.turn_changes` like `session.turn_patch`. The
draft calls both one-shot reads. Catalog `read` would enable subscriptions.
Share the existing prompt's NUL-delimited numstat parser with turn reads.

## Served-read fixture

The removed-checkout test saw a missing rename after_oid under concurrent
build load. Both served tests now publish retained refs with git commit-tree
and update-ref, preserving HEAD for the fork check. The recorder's deadline
and its own capture tests remain unchanged.

## Compress

Kept the Session wire types and prompt file type separate. The shared Git
parser now builds either directly. Desktop resolves the checkout for toolbar
and preview together during rendering, and looks up the current note owner
again when an asynchronous patch finishes.
