# LOO-1087 — A program's exit word never stands in for a Task's state

## Observations (HEAD fb9657a7f)

The brief describes a screen that no longer exists.

- `ProgramStatusState.done.label` is already `"Finished"`, not `"Done"` (#2025, 2026-11-25).
- No production screen prints a program's state word on a Task row any more. iOS rows
  (`MobileTaskRow.status`) and the Mac outliner print the Machine's Run status
  (`Waiting / Working / Stopped / Idle`), per `DESIGN.md:41`.
- What is left is unreachable vocabulary that only tests construct:
  - `TaskRowStatus.program(...)` — one caller, `WorkPaletteTests.swift:129`.
  - `TaskRowStatus.lifecycle(...)` — no caller. It is the only path that would print
    `"Done"` on a `TaskRow`.
  - `StatusMark(status: ProgramStatusRecords)` — test callers only.
  - `ProgramStatusState.workTone` — feeds only the two above. It paints program `.done`
    in `successTone`, against `DESIGN.md:193` ("reserve green for ready-to-merge and
    completed states").
  - `ProgramStatusState.label` reaches a screen for exactly one state: `.blocked`, through
    `ProgramStatusReport.displayText` → `WorkSessionDeck.waitingInTerminal` → the
    "Waiting in terminal" banner in `SessionChatView`.
- `"Finished"` is not a free word either: Rust's Run sentence for a Flow at `end` is
  `Finished · 1 child open` / `Finished; complete the Task`
  (`ops/task_actions.rs:211`, `docs/work.md:443`). The brief's relabel option would
  trade one collision for another the day someone rewires the dead path.
- Rust already ignores program `Done` when deriving Task activity
  (`store/selections.rs:37` maps only Working/Blocked/Error).

## What to build

Neither brief option (fold into "Available", relabel to "Finished"). Both keep a
display vocabulary for program states alive. Delete the vocabulary instead, so a
program's exit status has no word, tone, or row constructor to collide with.

After the change, the only program claim Desktop prints is a blocked one, in the
terminal banner. `done`, `idle`, `working`, `error`, `clear` stay wire values the
terminal reducer keeps and Rust reads; nothing renders them.

**Indivisible change, one PR, Swift only, net deletion (~150 lines).** No wire, DTO,
Rust, or migration change. No visible change on any current screen.

## Data structures

```swift
// Models/ProgramStatus.swift
public enum ProgramStatusState: String, Codable, Sendable, Hashable {
    case idle, working, done, blocked, error, clear      // wire values only; no label
}

public struct ProgramStatusReport {
    /// What a blocked program asks: "Question · 40% · <msg>". Nil unless blocked.
    public var ask: String?                               // replaces displayText
}

public struct ProgramStatusRecords {
    /// The newest blocked claim.
    public var blocked: ProgramStatusReport?              // replaces summary + summaryOrder
}

// Design/TaskRow.swift
public struct TaskRowStatus {                             // Source, ask, program(), lifecycle() gone
    public let word: String?
    public let tone: WorkTone?
    public let detail: String?
    public var line: String?                              // = reason
    static func execution(...), pending(...), unavailable(...), unread(...)
}
```

`waitingInTerminal` becomes `statusSurfaces[address]?.snapshot.blocked?.ask`.

Banner sentence: today it reads `Blocked · Question · <msg>` under the title "Waiting
in terminal". Dropping the leading `Blocked ·` is the one visible wording change on
offer; it removes the last use of a state label. See questions.md — default is to drop
it, because the title already says it.

## Delete — do not maintain

- `ProgramStatusState.label`, `ProgramStatusState.summaryOrder`, `ProgramStatusRecords.summary`,
  `ProgramStatusReport.displayText`.
- `swift/Loopflow/Design/StatusMark+ProgramStatus.swift` (whole file) and
  `ProgramStatusRecords.app(for:)` if the tooltip was its only reader.
- `TaskRowStatus.program`, `.lifecycle`, `Source`, `ask`; the `work-task-lifecycle-*` and
  `work-program-status-*` accessibility identifiers (rows keep `work-task-condition-*`
  and one `work-task-status-unavailable-*`).
- `ProgramStatusState.workTone`; then `WorkTone.running` and `WorkTone.done` if nothing
  else reads them (grep says nothing does). Palette tokens `workingTone` / `successTone`
  stay: theme files and diff/proof surfaces read them.
- Tests that pin the dead words: the label table and `StatusMark(status:)` loop in
  `WorkPaletteTests.statusWithSelectionAndFocus`, the `.program(.idle)` row in
  `quietAvailability`, `ProgramStatusTests.labelRendersProgramTextLiterally`, `.done`
  and `.running` in `chipPalette`.

**Must survive:** the wire enum with `done` (OSC 7501 Program Status 0.2, and
`transport.rs` / `hosted.rs` exit reports); `ProgramStatusReducer` keeping `done` and
`error` records across a prompt and clearing them on interaction; `displaySafe`;
`SessionRecord.programStatus` decoding; the "Waiting in terminal" banner; focus-ring
and selection assertions in `statusWithSelectionAndFocus`, rebuilt on `StatusMark("Waiting", tone: .warning)`.

## Constraints

- Program reports are display evidence, never completion authority (`program_status.rs:1`).
- Row status words come from Rust's Run status over the wire (AGENTS.md: shared state
  sentences live once in Rust). Swift adds no second vocabulary.
- `DESIGN.md` needs no edit: lines 41 and 193 already state the rule this enforces.

## Demo

There is no new pixel. The demo is that the collision cannot be spelled:

```bash
grep -rn '"Finished"\|"Busy"' swift/Loopflow swift/LoopflowMac swift/LoopflowiOS swift/LoopflowMobile   # no hits
grep -rn 'TaskRowStatus.program\|\.lifecycle(\|StatusMark(status:' swift                                 # no hits
```

Then, in the Dev build: start a Task, run `true` in its shell (program reports `done`),
and read the sidebar row — it still says `Idle` or `Working`. Trigger a permission
prompt in the TUI, switch to Chat: the banner reads "Waiting in terminal — Permission · …".

## Verify

```bash
cd swift && xcodebuild test -scheme Loopflow -only-testing:LoopflowTests/WorkPaletteTests \
  -only-testing:LoopflowTests/ProgramStatusTests -only-testing:LoopflowTests/DesignDisciplineTests
uv run python scripts/loopflow-dev.py screenshots
```

Expected: tests pass; screenshot diff against `main` is empty except, if the default in
questions.md holds, the banner sentence.

(Use whichever test invocation `uv run python scripts/test.py --list` names for the Swift
suite on this branch.)

## Slices

1. Models: `blocked` + `ask`, delete `label` / `summary` / `displayText`; repoint
   `waitingInTerminal`. Riskiest, because it is the only live reader.
2. Delete `StatusMark+ProgramStatus.swift`, `TaskRowStatus.program/lifecycle/Source/ask`,
   `workTone`; collapse `TaskRow.word(_:)` to one branch.
3. Drop `WorkTone.running` / `.done` if still unread; fix the `WorkTone` doc comment.
4. Rewrite the three tests; render screenshots and inspect.

## Visual Intent

- **Chrome budget.** No chrome added or moved. Removes one unused status-mark initializer
  and two unused row status sources.
- **Hierarchy.** Unchanged. A Task row still leads with its title, then ID and the Run
  status word.
- **Surfaces and themes.** Reuses `StatusMark`, `TaskRow`, `InlineCallout` as they are.
  Removes the one mapping that put green on a non-completed state.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots --catalog`
  and `… screenshots`; inspect Task rows and the Chat banner in Loopflow Dark, Loopflow
  Light, and Terracotta. iPhone Task list in Simulator, since `TaskRow` is its row.

## Not in this change

- Rust `SelectionState::{Available, Busy}` ("Session axis") still exists for filters.
  Whether any surface still selects by it is a separate question under LOO-1149.
- The exit-0 → `State::Done` report itself. It is the Rex Program Status spec's word and
  other hosts read it.
