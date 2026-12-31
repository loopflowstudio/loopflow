# Name the Work in iPhone write failure Notices

Task 24bdcf. Follow-up from c3c5ce (PR #2472), ship-review finding f1, choice 1a.
Indivisible change, one PR, well under 100 lines. Flow: `mobile`.

## Problem

When a write from the iPhone fails, the Notice names the Work by tracker
identifier, and falls back to the literal word "Work":

- ticketed: `LOO-2 couldn't be completed: There are open children.`
- unticketed: `Work couldn't be completed: There are open children.`

Unticketed Work is ordinary here (this Task has no tracker issue). The second
sentence does not say which Work, and the Notice can arrive after the person
has moved to another screen.

The success Notice on the same action already does better:
`Completed \(row.noticeName)`, where `noticeName` is
`shortName ?? identifier ?? title`. Desktop also names the Work in its write
failures (`projection.title(for:)`, e.g. `Pair a second Mac couldn't be
completed: …`). The iPhone failure path is the only one left that says "Work".

## What to build

Every Work write on iPhone names its subject with `row.noticeName`.

After the change:

| Work | Notice |
|---|---|
| has short name `sync` | `sync couldn't be paused: …` |
| ticketed, no short name | `LOO-2 couldn't be completed: …` (unchanged) |
| unticketed, no short name | `Update the guide couldn't be completed: …` |

The same subject feeds the unconfirmed form (`… may not have been completed. …`),
since both come from `Notice.write(subject, verb, …)` in
`swift/Loopflow/Services/Notice.swift:43`. No copy in `Notice.write` changes.

### Sites

All go through `WorkFeed.change(_:issue:verb:show:)`
(`swift/LoopflowiOS/WorkListView.swift:161`), which forwards the string as
`subject:` to `PendingChanges.make`.

`WorkListView.swift`
- `:152` `let issue = row.issue` in `WorkFeed.complete` — feeds complete and its Undo/Reopen.

`WorkPanelsView.swift`
- `:165` abandon
- `:318` run / continue / start from step
- `:324` pause / interrupt
- `:350` `let issue` in `workMetadata` — reopen, unassign, claim
- `:398` `let issue` in `runItems` — auto, attend (and anything else in that body using `issue`)

### Data structures

One name for one concept. After the swap `MobileWorkRow.issue` has no
production caller, so it goes, and the parameter stops being called an issue:

```swift
extension MobileWorkRow {
    var noticeName: String { shortName ?? identifier ?? title }   // survives, unchanged
}

func change(_ write: ServedWrite, name: String, verb: String, show: Notice.Action? = nil)
```

`change` keeps taking a `String`, not a row: `complete` captures the name
before the row can change, and tests drive it with literals.

`TaskChildPolicy.question(issue:openChildren:)` is shared with Desktop and
already receives `noticeName` on iPhone (`MobileDeckView.swift:116`). Leave its
label alone.

## Delete — do not maintain

- `MobileWorkRow.issue` (`WorkListView.swift:282`) and the `"Work"` fallback with it.
- The `issue:` label on `WorkFeed.change`; update the call sites in
  `swift/LoopflowiOSTests/WorkFeedTests.swift` (`:997`, `:1004` use `row.issue`;
  `:1020`, `:1188` pass literals).

Must survive: `noticeName`, `Notice.write` copy, every Desktop assertion in
`swift/LoopflowTests/`.

## Constraint: one line on a 390 pt screen

`NoticePill` shows the text on one line (`lineLimit(1)`; two when a Machine
diagnostic is attached) with tail truncation. The subject leads the sentence,
so a long title pushes the verb and the reason off the end. With an identifier
the subject was at most ~8 characters; with a title it is unbounded.

This is the one real risk, and the screenshot decides it. Capture the worst
case on purpose (below). Do not pre-emptively shorten the name or reword
`Notice.write` in this Task; if the capture shows the verb lost, that is a
finding to raise at the checkpoint with the PNG, not something to patch
quietly. See `questions.md`.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed. The existing Notice pill, same size and position.
- **Hierarchy.** Unchanged. The Notice stays a transient one-line pill over the Work list; the list still dominates the squint. Only the first words of the sentence change.
- **Surfaces and themes.** Reuses `NoticePill` / `NoticeCenter` as they are. No new colour; a failure Notice stays neutral, no green.
- **Visual verification.** Simulator captures of the Work list with a failure Notice for unticketed Work, in Loopflow Dark, Loopflow Light, and Terracotta, inspected directly before publishing.

## How to verify

Add one test beside `testUnconfirmedCompletionShowsDiagnosticOnWorkList` in
`swift/LoopflowiOSTests/WorkActionsTests.swift`, using the unticketed fixture
Work (`HeldServer.showLocalAndRemoteAgents()` adds task 7, "Update the guide",
no identifier):

1. Refuse the next write with a plain sentence (no Machine diagnostic, so the pill is one line — the tight case).
2. `feed.change(.runContinue(work:), name: row.noticeName, verb: "started")` or `feed.complete(row)`.
3. Assert `feed.notices.event?.text == "Update the guide couldn't be <verb>: <sentence>"`.
4. `capture(root.scene(theme), name: "notice-unticketed-\(theme.name)")` for dark, light, Terracotta.

This test fails on `main` with `Work couldn't be …`, which is the point.

For the truncation question, also capture one Notice whose Work has a long
title (~60 characters, set on the fixture) as `notice-long-title-<theme>`.
It asserts only the text, and exists for the eyes.

```bash
uv run python scripts/test_ios.py --screenshots \
  -only-testing:LoopflowiOSTests/WorkActionsTests \
  -only-testing:LoopflowiOSTests/WorkFeedTests
```

Expected: both classes pass; PNGs land in `.lf/scratch/screenshots/`. Open
`notice-unticketed-*.png` and `notice-long-title-*.png` and read the pill.

## Slices

1. Swap the sites to `noticeName`, rename the label to `name:`, delete `issue`. Compile.
2. Unticketed test + three-theme capture.
3. Long-title capture; inspect; record what the pill shows in `.lf/scratch/` for the checkpoint.

## Not in this Task

- Rewording `Notice.write` (verb-first, like `Completed <name>`), which would touch Desktop and ~30 assertions.
- Any change to pill line limits.
- Desktop, which already names the Work.
