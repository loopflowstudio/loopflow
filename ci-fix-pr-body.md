Terminal exit-0 (`ProgramStatusState.done`) can no longer produce a status word, tone, or row state anywhere in Loopflow Desktop or Mobile. Every unreachable Swift display mapping for `ProgramStatusState` is deleted so `"Done"` belongs solely to completed Tasks, Run status (`Waiting / Working / Stopped / Idle`) remains the sole row vocabulary, and the only terminal program claim rendered in UI is a blocked prompt in `SessionChatView`'s **Waiting in terminal** banner.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** [Remove Done status collision between program exit-0 and completed Tasks · LOO-1087](https://linear.app/loopflow/issue/LOO-1087/remove-done-status-collision-between-program-exit-0-and-completed)
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

- **Wire-only `ProgramStatusState` and single blocked-prompt formatter:** Deletes `ProgramStatusState.{label, summaryOrder, workTone}`, `ProgramStatusReport.displayText`, `ProgramStatusRecords.{summary, app(for:)}`, and replaces them with `ProgramStatusRecords.blockedPrompt`. The banner reads `Kind · progress · message` without the redundant `Blocked · ` prefix (filtering Unicode format/control scalars) and falls back to `"Open the terminal to respond."` for bare blocked reports. `WorkSessionDeckStore.waitingInTerminal(for:)` reads `snapshot.blockedPrompt` in one expression.
- **Three-case `TaskRowStatus` for Mobile:** Collapses `TaskRowStatus` to `.execution`, `.pending`, and `.unavailable`, removing dead `.program`, `.lifecycle`, and `.unread` constructors and unused `TaskRow` options (`link`, `selected`, `muted`, trailing slot) that had zero production callers.
- **Dead display types removed:** Deletes `StatusMark` and `StatusMark(status:)` (keeping `StatusDot` in `StatusDot.swift`), `WorkTone.{running, done, isQuiet}`, `TaskState`, `SessionRecord.statusLabel`, and `SessionAvailability.label`.
- **UI & doc alignment:** Updates `ThemeCard` swatches in Settings → Appearance from `Busy / Blocked / Error` to `Working / Waiting / Failed`, removes unreachable glyph cases in `SessionOverviewGridView`, and updates `DESIGN.md`, `docs/view-ontology.md`, and `swift/README.md`.

## Model & wire changes

No product model, SQLite, migration, or wire DTO changes. OSC 7501 wire decoding and `ProgramStatusReducer` retention (`.prompt` / `.exit` clear `.blocked`; `.interaction` clears `.done` / `.error`) remain unchanged for external hosts.

## Verification

- Acceptance greps (`"Finished"|"Busy"|"Available"`, deleted `TaskRowStatus` / `ProgramStatusState` / `StatusMark` / `TaskState` / `statusLabel` symbols) return nothing.
- `scripts/check_repo_rules.py` and `scripts/check_swift_multiplatform_boundaries.py` pass.
- Focused Desktop tests (`ProgramStatusTests`, `OwnerStreamTests`, `WorkPaletteTests`, `DesignDisciplineTests`, `DesignRatchetTests`, `DTOFixtureTests`, `WorkDesktopTests`) and iOS Simulator tests (`TaskFeedTests`, `SessionTerminalTests`) passed on the Swift code before the one-line `DESIGN.md` bold lead-in fix.
- Rendered and inspected `desktop-chat-terminal-prompt`, `mobile-task-rows-compact`, `desktop-settings-window`, and `desktop-work-wide` PNGs across **Loopflow Dark**, **Loopflow Light**, and **Terracotta** (plus accessibility text sizes for Mobile pending rows).

## CI repair

The Antigravity reader-floor fixture now stops the old server before raising the floor and waits for a replacement server before resuming the chat. This prevents an old server read from racing the handoff. Both reader-floor cases still run and retain their assertions.
