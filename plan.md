# Paint sent line notes in Changes

Task aa151f. Follow-up to 2b4895 (PR #2296), ship-review f3. Indivisible change, one PR, Desktop only, `desktop` flow.

## Problem

Note a line in Changes, pin it, send the message. In Chat the turn's diff card keeps those lines tinted and shows "Sent 10:42". In Changes the tint vanishes the moment the message saves, because Changes reads only `ReviewComments` (draft range + pinned notes) and sending empties it. The lines you just asked about look untouched in the one view where you are watching for the answer.

## What to build

Changes tints the lines of every note sent for this Work, in the same 24% `keyboardFocus` note tint as draft and pinned notes. Tint only — Changes shows no note text for pinned notes today and gains none for sent ones.

One paint rule for anchored notes (pinned and sent) in Changes: **a note tints its range only while the lines it was written about still sit there.** The live draft range (no excerpt yet) always tints.

### Why the rule is not just "union the ranges"

Observed in code, not yet seen on screen:

- Work changes with no turn request `head: nil`; the server returns `head_commit: None` (`TaskComparison::new`, `diff_snapshot`), and `CompanionPatch.after` becomes the literal `"working tree"`. That revision string matches itself forever.
- Chat turn cards compare two commit OIDs, so a sent range there can never drift. That is why `ChatTurnDiffFile` can union `original` ranges blindly.
- The usual life of a sent note in Changes: note `L7-8` on the working tree → send → the agent edits that file → Changes reloads. A blind union now tints whatever is at lines 7–8. Sent notes are the case where the file is most likely to change underneath, since the note asked for it.
- Pinned notes already have this drift: `ReviewComments.noteRanges` uses `original` even after `reconcile` moved or detached the note. It is rarer there (nothing was asked yet).

So the check is: `note.original.excerpt(in: file) == note.anchor`. Pure, no mutation, never tints lines the note was not about. For commit-to-commit views it is always true.

## Demo

Dev build, a Work with uncommitted changes, Chat beside Changes.

1. In Changes click an added line, shift-click two below, type a note, **Pin note**. Three lines tint.
2. Send from the composer. Before: tint disappears on save. After: the three lines stay tinted.
3. Agent rewrites those lines; press Refresh in Changes. The tint is gone from the rewritten lines and has not landed on neighbours.

## Data flow

- `SessionChatModel.sentLineNotes: [(ReviewComment, Date)]` stays the only owner of what was sent (a submission counts once `savedAt` is set). No copy into `ReviewComments`.
- Pinned notes are keyed by Work (`WorkSessionDeckStore.reviewComments(for:)`); any Session of that Work may send them. Sent notes are therefore gathered across every open transcript of the Work:

```swift
// SessionTranscriptRegistry (LoopflowMac/SessionTranscriptStore.swift)
func sentLineNotes(for work: WorkId) -> [ReviewComment] {
    stores.filter { $0.key.task == work.rawValue }
          .flatMap { $0.value.model.sentLineNotes.map(\.0) }
}
```

  `stores` and `submissions` are both observed, so Changes repaints when a send saves or a receipt is dismissed.

- `WorkChangesView` already holds `window` and `work`; it reads `window.deck.transcripts.sentLineNotes(for: work)` in `preview`. No new init parameter, `WorkDetailView` untouched.

## Key function

```swift
// CompanionPatch (LoopflowMac/Work/WorkChangesView.swift) — replaces selected(by:)
@MainActor func selected(by comments: ReviewComments, sent: [ReviewComment]) -> Set<Int> {
    var ranges = (comments.items + sent).compactMap { note -> ReviewSelection? in
        guard let range = note.original, let file, range.excerpt(in: file) == note.anchor else { return nil }
        return range
    }
    if let selection = comments.selection { ranges.append(selection) }
    guard !ranges.isEmpty else { return [] }
    return Set(rows.indices.lazy.filter { anchor(at: $0)?.isCovered(by: ranges) == true })
}
```

`DiffLineAnchor.isCovered` still gates on path and side+revision, so an excerpt that coincidentally matches in another file or snapshot paints nothing.

## Constraints

- No new palette token, no new control. `DiffSurface(selected:)` and `LoopflowPalette.diffLine` are unchanged; sent, pinned and draft share one tint (Chat already does this).
- `sentLineNotes` lives in memory: `restoreSubmission` rebuilds a submission without its notes, and **Dismiss** on the receipt drops it. Tint lasts until relaunch or dismissal, same as Chat's. Not changed here.
- Mobile has no Changes diff; `TaskFileView` is out of scope.

## Visual Intent

- **Chrome budget.** None added, folded or removed. No header, toolbar or row changes.
- **Hierarchy.** Unchanged. In a squint the diff still dominates; sent-note lines read exactly like pinned-note lines, and the grey cursor stays distinguishable on top (#2296 behaviour).
- **Surfaces and themes.** Reuses `DiffSurface` and the existing note tint (24% `keyboardFocus`, gutter ink raised to `text`). The contrast rule added in #2296 already covers it across the 24 themes.
- **Visual verification.** The existing `changes` scene in `OffscreenSnapshotHarnessTests` has no sent note. Seed one sent note in that scene (or a sibling) and inspect the PNG in Loopflow Dark, Loopflow Light and Terracotta via `uv run python scripts/loopflow-dev.py screenshots`.

## Verify

```bash
swift test --package-path swift --filter 'WorkCompanionTests|ChatTurnDiffTests'
```

New assertions in `WorkCompanionTests` (extend `notedRangeSkipsRemovalsAndKeepsChangedWordsWhenPinned` or a sibling):

1. Pin a range through `patch.anchor(at:)`, submit through a `SessionChatModel` whose steer returns a receipt. `comments.items` is empty and `patch.selected(by: comments, sent: chat.sentLineNotes.map(\.0))` equals the rows that were tinted before sending. Fails today (returns `[]`).
2. Same sent note against a `CompanionPatch` of the same path and revision whose lines at that range differ → `[]`.
3. A submission still `.unconfirmed` contributes nothing (already true of `sentLineNotes`; assert at the Changes seam).

## Delete — do not maintain

- `CompanionPatch.selected(by:)` single-argument form: replaced, not overloaded.
- Nothing else. `ReviewComments.noteRanges` survives for `ChatTurnDiffFile`.

## Slices

1. `selected(by:sent:)` with the excerpt check, plus tests 1–3.
2. `SessionTranscriptRegistry.sentLineNotes(for:)` and the read in `WorkChangesView.preview`.
3. Snapshot scene with a sent note; inspect three themes.

About 30 lines of product code.

## Follow-ups (not filed)

- **Follow moved lines.** A note whose lines shift (insert above) loses its tint under this rule instead of following. `ReviewComment.anchored(in:)` could place it, but it declares a note detached whenever its excerpt appears twice in the diff — a note on a lone `}` detaches on the first reload even though nothing changed, and its message then says "lines since changed". Read from the code, not reproduced. Fixing that (prefer the original position when it still matches) is its own change to what gets sent to the agent.
- **Sent notes after relaunch.** Would need line notes stored with the submission recovery record.
