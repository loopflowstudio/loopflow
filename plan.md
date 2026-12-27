# Paint sent line notes in Changes

Task `aa151f`. Direct follow-up to `2b4895` (PR `#2296`, ship-review f3) on the already-unified `DiffLineAnchor` + `DiffSurface` model. One PR, Desktop only, `desktop` flow.

## Outcome & demo

Pinning a line note in Changes and sending it from Chat currently clears the tint in Changes on save, because Changes reads only `ReviewComments` (live draft + pinned notes) and sending empties `ReviewComments.items`. Chat turn diff cards already keep sent ranges tinted.

After this change, Changes tints every line note sent for the Work in the same 24% `keyboardFocus` note tint used for draft and pinned notes (tint only — no inline note text, matching how Changes treats pinned notes).

One paint rule for anchored notes (pinned and sent) in Changes: **a note tints the lines it will be, or was, sent about — where `ReviewComment.anchored(in:)` finds them in the viewed diff — and nothing once it is detached.** Live draft selections (no excerpt yet) always tint.

`anchored(in:)` is already the one answer to "where is this note now": it sets `selection` and `detached`, which write the range and the "lines since changed" marker into the sent message, and `WorkChangesView.load` already runs it for pinned notes on every reload. Today's tint ignores it and paints `original`. Changes paints its answer instead of adding a second drift rule:

- Work changes with no turn request `head: nil`; `CompanionPatch.after` is the literal `"working tree"`, a revision string that matches itself forever while the lines under it change. Chat turn cards compare two commit OIDs, so a range there never drifts and `noteRanges` (`original`) stays correct for them.
- Lines shifted (an import added above): the message says `L12-14`, and the tint moves to L12–14 with it.
- Lines rewritten: the note is detached, the message says "lines since changed", and nothing tints.
- Sent notes are frozen in `SessionChatModel.submissions`, so the selector re-anchors at paint; it is pure and does not depend on `load` having reconciled first.

This needs one fix in `anchored(in:)`: **a note whose lines still sit at its original range stays there**, before the unique-match search. Today a one-line note on `}` or a blank line detaches as soon as the diff holds a second identical line, which under this paint rule would drop the tint the moment the note is pinned (and already sends an unmoved note as "lines since changed").

**Headless acceptance check:**
```bash
swift test --package-path swift --filter 'WorkCompanionTests|ChatTurnDiffTests'
```
Proves end-to-end: pin a range via `CompanionPatch.anchor(at:)`, submit through `SessionChatModel` (which empties `comments.items` and populates `sentLineNotes` only once saved), verify `patch.selected(by: comments, sent:)` keeps the exact tinted row set, verify `.unconfirmed` submissions contribute nothing, and verify a reloaded patch at the same path and revision returns `[]` when the lines were rewritten and the shifted rows when a line was inserted above.

**Interactive walkthrough (Desktop dev build, Work with uncommitted changes, Chat beside Changes):**
1. Click an added line in Changes, Shift-click two lines below, type a note, choose **Pin note** → three lines tint.
2. Send from the Chat composer → the three lines stay tinted in Changes after the steer saves.
3. Add a line above them and press **Refresh changes** → the tint moves down with the three lines.
4. Rewrite those lines and press **Refresh changes** → the tint disappears instead of landing on rewritten code.

## Noun inventory

| Noun | Disposition | Reason |
|---|---|---|
| `SessionChatModel.sentLineNotes` | **survives** (visibility widened `internal` → `public`) | Sole owner of saved sent line notes (`submission.savedAt != nil`). Widening to `public` lets `LoopflowMac` read it without copying notes into `ReviewComments`. |
| `SessionTranscriptRegistry.sentLineNotes(for:)` | **survives** (new query on existing registry) | Gathers sent notes across every open transcript of a `WorkId` (`stores.filter { $0.key.task == work.rawValue }`). Both `stores` and `model.submissions` are `@Observable`. |
| `CompanionPatch.selected(by:sent:)` | **survives** (replaces `selected(by:)`) | Single pure row-index selector for Changes: re-anchors pinned and sent notes against the viewed diff, drops detached ones, adds the live draft selection. |
| `CompanionPatch.selected(by:)` (1-arg) | **deleted** | Replaced in place by `selected(by:sent:)`; no compatibility overload. |
| `ReviewComments.noteRanges` | **survives** | Still used by `ChatTurnDiffFile` for commit-to-commit turn cards, where `original` cannot drift. |
| `ReviewComment.anchored(in:)` / `selection` / `detached` | **survives** (original position wins) | The one drift rule. It already decides the range and "lines since changed" in the message; Changes tint now reads it too. |
| `range.excerpt(in: file) == note.anchor` paint guard | **deleted from the plan** | A second drift rule that disagreed with the message on shifted lines; it is the "still at the original range" case of `anchored(in:)`. |
| `DiffLineAnchor` / `DiffSurface` / `LoopflowPalette.diffLine` | **collapsed** (unchanged reuse) | Existing anchor matching, row selection set, and 24% `keyboardFocus` tint already cover draft, pinned, and sent notes. |

No storage or SQLite migration pieces.

## Source of truth & affected surfaces

- **Canonical state:** `SessionChatModel.submissions` (in `swift/Loopflow/Views/Chat/SessionChatModel.swift`), projected by `public var sentLineNotes: [(ReviewComment, Date)]`. A submission contributes only after `savedAt != nil` (i.e. `.saved` receipt received or reconciled via `apply(_:forRequest:)`). Dismissing a receipt (`dismiss(_:)`) or resetting the composer drops it.
- **Work-level aggregation:** `SessionTranscriptRegistry.sentLineNotes(for work: WorkId) -> [ReviewComment]` in `swift/LoopflowMac/SessionTranscriptStore.swift`:
  ```swift
  func sentLineNotes(for work: WorkId) -> [ReviewComment] {
      stores.filter { $0.key.task == work.rawValue }
            .flatMap { $0.value.model.sentLineNotes.map(\.0) }
  }
  ```
  `WorkSessionDeckStore.presentation(for:reading:in:)` is the sole production constructor of `SessionTranscriptKey` and always sets `task: work?.rawValue` for both local and remote Sessions bound to a Work.
- **Changes consumer:** `WorkChangesView.preview(_:)` in `swift/LoopflowMac/Work/WorkChangesView.swift` already holds `window` and `work`; it calls `value.selected(by: comments, sent: window.deck.transcripts.sentLineNotes(for: work))`. `WorkDetailView` needs no new init parameters.
- **Key selection helper:** in `CompanionPatch` (`swift/LoopflowMac/Work/WorkChangesView.swift`):
  ```swift
  private func matches(_ range: ReviewSelection) -> Bool {
      switch range.source {
      case .diff(.new, after): range.path == path
      case .diff(.old, snapshot.baseCommit): range.path == (file?.oldPath ?? path)
      default: false
      }
  }

  @MainActor func selected(by comments: ReviewComments, sent: [ReviewComment]) -> Set<Int> {
      var ranges = (comments.items + sent).compactMap { note -> ReviewSelection? in
          guard let range = note.original, let file, matches(range) else { return nil }
          let placed = note.anchored(in: range.numbered(in: file))
          return placed.detached ? nil : placed.selection
      }
      if let selection = comments.selection { ranges.append(selection) }
      guard !ranges.isEmpty else { return [] }
      return Set(rows.indices.lazy.filter { anchor(at: $0)?.isCovered(by: ranges) == true })
  }
  ```
  `matches` only skips notes for other files and snapshots before the line dictionary is built; correctness comes from `isCovered`.
- **Drift rule:** `ReviewComment.anchored(in:)` in `swift/Loopflow/Models/ReviewComments.swift` (its only production caller is `WorkChangesView.load`) gains the original-position check ahead of the search:
  ```swift
  if anchor.enumerated().allSatisfy({ lines[original.first + $0.offset] == $0.element }) {
      next.start = original.first
      return next
  }
  ```
- **Sibling surfaces & launch modes:**
  - `ChatTurnDiffFile` (`Loopflow`, shared by Mac and Mobile): already tints draft, pinned, and sent notes from `model.sentLineNotes` over immutable commit OIDs. Unchanged.
  - Mobile (`LoopflowiOS`): no Changes diff view (`TaskFileView` / `MobileReviewPage` are file/page viewers). Out of scope.
  - Chat vs Work sessions: `WorkChangesView` only mounts when `projection.workID(for: selection)` is non-nil. Unbound chat sessions have no Changes pane.
- **Absent / error states:**
  - No open transcripts for the Work → `sentLineNotes(for:)` returns `[]` (pinned + draft notes still paint).
  - Unconfirmed / submitting / held / failed submissions → `savedAt == nil`, so they contribute nothing (matches Chat).
  - Relaunch or receipt dismissal → `sentLineNotes` is in-memory (`restoreSubmission` does not restore `lineNotes`), so sent tint clears on relaunch or Dismiss (matches Chat).
  - Edited/rewritten lines on working-tree reload → `anchored(in:)` detaches the note, so it untints rather than highlighting unrelated lines; shifted lines keep their tint at the new range.

## Boundaries & security

- **Performance:** `preview(_:)` re-evaluates on every cursor move or click. Filtering by `matches(range)` before calling `range.numbered(in: file)` avoids O(diff lines) dictionary builds for notes targeting other files or commit-to-commit snapshots.
- **Reactivity:** `SessionTranscriptRegistry.stores` and `SessionChatModel.submissions` are both `@Observable`, so Changes repaints automatically on send confirmation, unconfirmed reconciliation, receipt dismissal, or opening another Session for the Work.
- **Security and privacy:** No `lf security-review` needed. Pure in-memory Desktop UI read over existing local `SessionChatModel` state; touches no auth, secrets, persistence, wire DTOs, or outbound data.

## Visual Intent

- **Chrome budget.** Zero chrome added, folded, or removed. No `WindowHeader`, `PaneHeader`, toolbar, or composer changes.
- **Hierarchy.** Unchanged. The diff dominates in a one-second squint; sent-note lines read identically to pinned-note lines, and the grey cursor (`selectionFill`) stays distinguishable on top (`#2296` behavior).
- **Surfaces and themes.** Reuses `DiffSurface` and `LoopflowPalette.diffLine` (24% `keyboardFocus` fill, gutter ink raised from `textSecondary` to `text`, changed-word opaque fills preserved). The 4.5:1 contrast rule added in `#2296` already covers all 24 built-in themes and imported themes.
- **Visual verification.** Seed one sent line note on lines 4–5 of `Sources/Transport.swift` (`source: .diff(side: .new, revision: "working tree")`) in the `.changes` scene of `OffscreenSnapshotHarnessTests` (once per surface, before the theme loop), render via `uv run python scripts/loopflow-dev.py screenshots`, and inspect the rendered `.changes` PNGs in `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## What goes

- **Deleted:** `CompanionPatch.selected(by:)` single-argument method (replaced by `selected(by:sent:)`).
- **Exclusions:** No inline note text in Changes; no persistence of sent line notes across app relaunch; no Mobile changes; no change to how Chat turn cards paint.

## Passes

Compression supersedes the implementation sketches above. `ReviewComments.pin(in:)` captures the excerpt for both editors. `ReviewComment.anchored(in:)` returns a range or nil. Only message formatting falls back to the original reference and adds “lines since changed”. Eight focused Swift tests passed. The Changes and pinned Chat scenes in `.lf/scratch/compress-scenes/` matched all nine prior PNGs byte for byte.

Built in `43531cb599`. All 23 WorkCompanion and ChatTurnDiff tests passed, plus the focused old-side revision check. Review the sent tint on Transport.swift L4–5 in `.lf/scratch/screenshots/desktop-stage-4-mid-task-checkpoint-diff-wide-*.png`.

## Review targets

Concept review of the built branch at `154130e51b`: all met, nothing open.

- Changes tint reads `anchored(in:)` for pinned and sent notes — met (`sentNotesFollowTheirLinesInChangesUntilDismissed`).
- Original position wins in `anchored(in:)` — met (`repeatedLineStaysPinnedOnlyWhileItsPositionIsUnambiguous`).
- Sent notes gathered per Work across open Sessions — met (`changesGathersSentNotesFromEverySessionOfThisWork`).
- Sent tint visible on Transport.swift L4–5 beside the Saved receipt — met (`.lf/scratch/screenshots/desktop-stage-4-mid-task-checkpoint-diff-wide-loopflow-dark.png`).

## Docs

- `docs/surfaces.md` (**Loopflow Desktop → Companion pane → Changes (⌥⌘2)**): documents sent line note tinting in Changes, working-tree shift/rewrite behavior on **Refresh changes**, and unconfirmed/dismiss/relaunch lifetimes.

## Deferred findings

For `ship-review`; none blocks this change.

- **The working tree has no identity.** The drift rule exists because the after side of Work changes is the string `"working tree"`. A content id from the server (`diff_snapshot`) would let revision matching do this job for unchanged files. Separate outcome: Rust DTO + fixtures + Swift mirror.
- **Sent tint lives as long as the receipt.** `sentLineNotes` is in-memory on `SessionChatModel.submissions`; Dismiss or relaunch clears the tint in Changes and Chat alike. Persisting it means storing line notes with the steer. Separate outcome, unasked.
- **Pinned notes are per window, sent notes are per Machine.** `WorkSessionDeckStore.comments` is per window deck; `SessionTranscriptRegistry.shared` spans windows, so a note sent from one window tints Changes in another while a pinned one does not. Note only.
- **Chat cards still paint `original`.** Correct while every turn card compares two OIDs. If a card ever shows the working tree it needs the Changes selector. Note only.
- **File-source notes are dead.** Nothing constructs `ReviewSelection.Source.file`, and `ReviewComments.reconcile(path:text:)` has no caller. Deleting the case, `isFile`, the `label` arm and that overload leaves one note source (a diff side at a revision). Separate cleanup, about 25 lines removed.
- **Working tree is also shared across Machines.** With Work on two Machines, a working-tree note sent about one checkout tints the other's Changes when the same lines sit there. Same root as the missing identity above. Note only.
- **A pinned note's range is computed twice by one rule.** `load` stores it for the message; paint recomputes it from the viewed patch. They agree while the file is on screen; removing the stored copy would hand the diff to `insert(into:)`. Note only.
