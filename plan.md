# a2db7a — Refuse a parent on its unmerged PR before asking about children

## Problem

Complete a parent that has open children and an unmerged pull request. Desktop
opens `CompleteChildrenSheet`, the person picks Move or Abandon, and only then
does the Machine refuse: the PR has not merged. The question was moot. The CLI
does the same in words: bare `lf work complete P` says "pass --children …",
and the PR refusal arrives on the second try.

## What a person sees after

- Desktop, one parent: press Complete → no sheet → Notice
  `<title> couldn't be completed: Task <label> cannot complete: its pull request has not merged; merge it or abandon the Task`.
- Desktop, PR merged in the browser a minute ago (recorded phase still open):
  press Complete → the sheet opens, as for any merged parent. Never a false refusal.
- Desktop, batch of a blocked parent and an askable parent: the sheet lists only
  the askable parent; after the answer, the blocked parent gets the Notice and
  the rest completes.
- CLI: bare `lf work complete P` reports the PR refusal first.

## Observations (from the code at 2eb1129464)

- `task_complete` (`rust/loopflow-execution/src/ops/task.rs:2410`) checks the
  children choice first, then reconciles the PR **fresh** from GitHub
  ("A manual merge may have landed since the last status read"), then refuses.
- Nothing reconciles PR phase in the background. Recorded phase moves only
  when a command reconciles (complete, land, pr, a Run's land step). GitHub
  auto-merge and browser merges leave it recorded open.
- `completion_preview` (`rust/loopflow-storage/src/sqlite/children.rs:571`)
  reads one snapshot and already loads `active_task_pr_on` for `all_merged`.
- Desktop (`WorkWindow.canCompleteWithoutAsking`) proceeds to bare writes when
  `preview.parents` is empty, posts any write failure through
  `store.triageFailure`, and re-previews parents refused with `open_children`.

## Design

Two Machine changes. No wire shape change, no protocol bump, no Swift
production change.

**1. The write refuses on the PR before it reads the choice.** In
`task_complete`:

```
status → open = any open children (check_completion_children(id, None))
       → reconcile PR fresh → PR refusal: open ? conflict : queue wait-for-merge
       → check_completion_children(id, choice)   // open_children conflicts
       → live-abandon check → complete_task_now
```

A leaf still queues its completion while it waits for a merge. A parent's PR
refusal stays a plain `conflict` with no `data.reason`. `complete_task_now`
already checks PR before children inside the transaction.

**2. The preview stops asking about a parent whose recorded PR has not
merged.** In `completion_preview`, a selected Work with unselected open
children and an active PR whose recorded phase is not `Merged` is left out of
`parents`; its subtree stays out of `descendants`, `all_merged` and
`open_grandchildren`. Collect each parent's subtree into a local vec and append
only when the parent is kept. Predicate: one private `unmerged(pr)` beside
`merged(pr)`, also used by the two inline copies in `complete_task` /
`complete_task_now`.

The recorded phase only decides whether to ask. The sentence comes from the
write, which read GitHub. If the PR merged since the record, the bare write
passes the PR check and answers `open_children`; Desktop's existing re-preview
(now recorded merged) opens the sheet.

Nested case, both a blocked parent P and its parent Q selected: P is refused,
Q's write finds P open and outside `seen` → `open_children` → re-preview shows
P under Q. Existing recovery; no fixpoint in the preview.

## Constraints

- Preview stays one SQLite snapshot with no GitHub contact.
- Decision carried from 84e1cb ship-review: "keep leaf wait-for-merge
  consistency across CLI and Desktop batches."
- iOS still asks from its local tree; Mobile preview adoption is 2349e4 and
  inherits this.

## Delete — do not maintain

- The "check the choice before PR reconciliation" ordering: its doc comment on
  `SqliteStore::check_completion_children` and the sentence in
  `docs/server.md` ("The Machine checks the choice before PR reconciliation…").
  The second check under the write lock survives.
- Do not add: a `refusal`/`refused` wire field, a Swift contract field,
  revision 68, or a Desktop branch that reads preview refusals.

## Slices (one PR, riskiest first)

1. `task_complete` reorder + ops tests: parent with open child and unmerged PR
   refuses with the PR sentence for `children: None`, for a stale `seen`, and
   for `seen: null`; error data carries no `open_children`; nothing pending;
   child still open. Existing leaf test keeps passing.
2. `completion_preview` omission + storage tests: blocked parent absent, its
   subtree absent from `descendants`, `all_merged` judged on the rest; marking
   the PR merged brings it back.
3. `WorkFixtureTransport`: `setUnmerged(_:)`; preview omits those parents and
   `completeWork` throws `ServerError(code: "conflict", …)` with the sentence.
   `WorkDesktopNavigationTests`: no sheet + Notice; merged-since-record opens
   the sheet after the write; mixed batch.
4. Snapshot scene `LoopflowMac.WorkWindowView · Parent PR not merged`
   (`work-notice-parent-pr`, 840×560) beside `work-notice-refusal`.
5. Docs: `docs/server.md` (preview omission, write order), `docs/surfaces.md`
   "Changes show at once", `docs/work.md` bare-complete note, one sentence in
   `release/unreleased/protocol-67-completion-preview.md`.

## Verify

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib sqlite::children:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::task::tests:: < /dev/null
uv run python scripts/loopflow-dev.py screenshots
```

Expected: both Rust modules pass; `work-notice-parent-pr` renders the window
with the Notice and no sheet in Loopflow Dark, Loopflow Light and Terracotta.

Demo: in a scratch store, a parent with one open child and an unpublished PR
row. `lf work complete <parent>` prints the PR sentence, not "pass --children".

## Visual Intent

- **Chrome budget.** No chrome added. One sheet presentation is removed from
  this path; the existing window Notice carries the result.
- **Hierarchy.** The Work window is unchanged; the Notice is the only new ink
  and expires after six seconds. Nothing else moves.
- **Surfaces and themes.** Reuses `Notice` / `NoticeCenter` and
  `CompleteChildrenSheet` as they are. No new color; the refusal uses the
  Notice's existing failure treatment.
- **Visual verification.** Inspect `work-notice-parent-pr`, plus the unchanged
  `complete-children*` and `work-notice-refusal` PNGs, in Loopflow Dark,
  Loopflow Light and Terracotta.
