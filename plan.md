# LOO-1087 — Remove Done status collision between program exit-0 and completed Tasks

## Outcome & demo

A terminal program's exit-0 report (`ProgramStatusState.done`) can no longer render a status word, tone, or row state anywhere in Loopflow Desktop or Mobile. Every unreachable Swift display mapping for `ProgramStatusState` is deleted so `"Done"` belongs solely to completed Tasks and Run status (`Waiting / Working / Stopped / Idle`) remains the sole row vocabulary. The only program claim Desktop renders is a blocked prompt in `SessionChatView`'s `"Waiting in terminal"` banner.

Indivisible change, one PR, Swift + two one-line doc edits, net deletion (~170 lines). No wire, DTO, Rust, or SQLite migration changes.

**Headless acceptance check:**

```bash
# 1. Dead program-status display vocabulary and row constructors cannot be spelled in Swift
! rg -n '"Finished"|"Busy"|"Available"' swift/Loopflow swift/LoopflowDesign swift/LoopflowMac swift/LoopflowiOS swift/LoopflowMobile
! rg -n 'TaskRowStatus\.(program|lifecycle|unread)|\.(program|lifecycle|unread)\(|StatusMark\(status:|ProgramStatusState\.(label|summaryOrder|workTone)|enum TaskState\b|\bstatusLabel: String' swift/

# 2. Focused Desktop + iOS + design-ratchet + multiplatform boundary tests pass
scripts/test_desktop.sh --filter "ProgramStatusTests|OwnerStreamTests|WorkPaletteTests|DesignDisciplineTests|DesignRatchetTests|DTOFixtureTests|WorkDesktopTests"
uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/TaskFeedTests -only-testing:LoopflowiOSTests/SessionTerminalTests
uv run python scripts/check_swift_multiplatform_boundaries.py

# 3. Render and inspect catalog + Desktop screenshots (Dark, Light, Terracotta)
uv run python scripts/loopflow-dev.py screenshots --catalog
uv run python scripts/loopflow-dev.py screenshots
```

## Observations (HEAD `fb9657a7f`)

- `ProgramStatusState.done.label` was already changed from `"Done"` to `"Finished"` in `#2025` (`3c9f1979f`), and Desktop (`WorkOutlinerView.swift`) and iOS (`MobileTaskList.swift`) Task rows moved to Run status (`WorkExecutionStatus`) in `#2177`–`#2182`.
- `"Finished"` itself collides with Rust's Run action sentence (`rust/loopflow-execution/src/ops/task_actions.rs:211`: `Finished; complete the Task` / `Finished · N children open`). Relabeling or folding inside `ProgramStatusState.label` would keep a dead, colliding display vocabulary alive.
- Rust already ignores `State::Done` in `rust/loopflow-execution/src/store/selections.rs:37` (mapping only `Working`, `Blocked`, `Error`), while `transport.rs:1472` and `hosted.rs:662` emit `State::Done` per OSC 7501 Program Status 0.2.
- The **sole** live UI consumer of `ProgramStatusRecords` in Swift is `WorkSessionDeckStore.waitingInTerminal(for:)` (`swift/LoopflowMac/Work/WorkSessionDeckView.swift:103`), which feeds `SessionChatView`'s `"Waiting in terminal"` banner when `state == .blocked`.
- `ThemeCard` (`swift/LoopflowMac/Views/ThemeChooser.swift:190`) still prints the old program words `"Busy"`, `"Blocked"`, `"Error"` on swatch previews instead of `"Working"`, `"Waiting"`, `"Failed"`.
- `SessionOverviewTile.glyph(_:)` (`swift/LoopflowiOS/SessionOverviewGridView.swift:133`) still switches on `WorkTone.running` and `WorkTone.done`, even though `MobileTaskRow.status` only ever produces `.warning`, `.failure`, or `nil`.
- `TaskState` (`swift/Loopflow/Models/WorkStatus.swift:48`) and `TaskRowStatus.unread(_:)` (`swift/Loopflow/Design/TaskRow.swift:59`) have zero production callers; `TaskRowStatus.lifecycle(_:)` was `TaskState`'s last Swift reference.

## Noun inventory

| Noun | Disposition | Reason / Target |
|---|---|---|
| `ProgramStatusState` (`idle`, `working`, `done`, `blocked`, `error`, `clear`) | **survives** | OSC 7501 wire enum; decoded by `OwnerProtocol`, `SessionRecord`, `ProgramStatusCallback` and reduced by `ProgramStatusReducer`. |
| `ProgramStatusState.label` | **deleted** | Unreachable on Task rows; caused the `"Done"` / `"Finished"` collision. |
| `ProgramStatusState.summaryOrder` | **deleted** | Only fed `ProgramStatusRecords.summary`. |
| `ProgramStatusState.workTone` | **deleted** | Only fed dead `StatusMark(status:)` and `TaskRowStatus.program`; painted `.done` green against `DESIGN.md`. |
| `ProgramStatusReport.displayText` | **collapsed** → `ProgramStatusReport.ask` | Returns `String?` (nil unless `.blocked`); omits redundant `"Blocked · "` prefix since the banner title already says `"Waiting in terminal"`. Bare `.blocked` (no `kind`/`progress`/visible `msg`) returns `"Open the terminal to respond."` so the banner still triggers. |
| `ProgramStatusReport.displaySafe(_:)` | **survives** | Strips invisible Unicode format/control characters from untrusted OSC 7501 `msg` payloads at presentation time. |
| `ProgramStatusRecords.summary` | **collapsed** → `ProgramStatusRecords.blocked` | `records.last(where: { $0.state == .blocked })` — exact match for the sole live caller (`waitingInTerminal`). |
| `ProgramStatusRecords.app(for:)` | **deleted** | Only caller was `StatusMark+ProgramStatus.swift` tooltip (and one unit test). |
| `StatusMark(status:)` (`StatusMark+ProgramStatus.swift`) | **deleted** | Test-only extension; `StatusMark` primitive in `LoopflowDesign` survives untouched. |
| `SessionRecord.statusLabel`, `SessionAvailability.label` | **deleted** | `statusLabel` has no caller outside `DTOFixtureTests.swift:521`, and it was `label`'s only reader. Same dead display word (`"Available"`) as `ProgramStatusState.label`. The `SessionAvailability` wire enum survives. |
| `SessionRecord.programStatus` | **survives** | Wire mirror of `program_status`; no Swift view reads it (the banner reads the local Ghostty surface). |
| `TaskRowStatus.Source`, `.ask`, `.program(...)`, `.lifecycle(...)`, `.unread(...)` | **deleted** | Zero production callers (`.program` had 1 test caller; `.lifecycle` and `.unread` had 0). `TaskRowStatus.word` narrows from `String?` to `String`; `line` simplifies to `reason`. |
| `TaskRowStatus.execution`, `.pending`, `.unavailable` | **survives** | Live iOS `MobileTaskRow.status` and `PendingCreation` row constructors. |
| `TaskState` (`swift/Loopflow/Models/WorkStatus.swift`) | **deleted** | Orphaned Swift enum whose only caller was `TaskRowStatus.lifecycle(_:)`. (`WorkStatus` wire enum survives.) |
| `WorkTone.running`, `WorkTone.done` | **deleted** | Zero production producers; only dead switch arms in `SessionOverviewGridView.glyph(_:)` and tests. Palette tokens (`workingTone`, `successTone`, `palette.working`, `palette.success`) survive for `ThemeCard`, `ProofOfWorkStrip`, and diffs. |
| `WorkTone.{available, warning, failure, stopped, neutral}` | **survives** | Active tones on `InlineCallout`, `MetaLine`, `Chip`, `StatusDot`, `TaskRowStatus`, `WorkHealthSummary`. |
| `ProgramStatusReducer`, `ProgramStatusSurface`, `ProgramStatusWriter` | **survives** | Owns OSC 7501 ingestion, prompt/exit retention of `.done`/`.error` until interaction, and `session.status` writes to Rust. |

Migration-only pieces: none.

## Source of truth & affected surfaces

- **Canonical source of truth for Task status:** Rust `WorkExecution` (`WorkExecutionStatus`: `waiting`, `working`, `stopped`, `idle`, plus `failed` and `sentence`) and `Work.ended` on the wire. Swift adds no parallel display vocabulary.
- **Canonical source of truth for blocked terminal prompts:** OSC 7501 `ProgramStatusReport` with `state == .blocked`, reduced in `ProgramStatusSurface` (`swift/LoopflowMac/Services/Ghostty/ProgramStatusObservation.swift`) and read via `WorkSessionDeckStore.waitingInTerminal(for:)` (`swift/LoopflowMac/Work/WorkSessionDeckView.swift`).
- **Consumers touched:**
  - `swift/Loopflow/Models/ProgramStatus.swift` — replace `label`/`summaryOrder`/`displayText`/`summary`/`app(for:)` with `ask` and `blocked`.
  - `swift/LoopflowMac/Work/WorkSessionDeckView.swift` — `waitingInTerminal(for:)` returns `statusSurfaces[address]?.snapshot.blocked?.ask`.
  - `swift/Loopflow/Design/TaskRow.swift` — delete `Source`, `ask`, `program`, `lifecycle`, `unread`, `ProgramStatusState.workTone`; collapse `TaskRow.word(_:)` to one `Text(verbatim: status.word)` branch with `work-task-condition-\(id)`.
  - `swift/Loopflow/Models/WorkStatus.swift` — delete unused `TaskState`.
  - `swift/Loopflow/Models/SessionRecord.swift` and `swift/Loopflow/Models/Contract/SessionContract.swift` — delete `statusLabel` and `SessionAvailability.label`.
  - `swift/LoopflowDesign/Tokens/WorkTone.swift` — delete `.running` and `.done`; update doc comment.
  - `swift/LoopflowiOS/SessionOverviewGridView.swift` — remove `.running` and `.done` arms from `glyph(_:)`.
  - `swift/LoopflowMac/Views/ThemeChooser.swift` — update `ThemeCard` swatch words `"Busy" / "Blocked" / "Error"` → `"Working" / "Waiting" / "Failed"`.
  - `DESIGN.md:5` and `swift/README.md:3` — remove `StatusMark(status:)` from the `swift/Loopflow/Design/` domain-adapter list.
- **Absent / error states:**
  - Absent or non-blocked `ProgramStatusRecords` → `blocked` is `nil` → `waitingInTerminal` is `nil` → no banner in `SessionChatView`.
  - Bare `.blocked` report (no `kind`, `progress`, or visible `msg` after `displaySafe`) → `ask` returns `"Open the terminal to respond."` so the banner and `"Open TUI"` action still show rather than silently hiding a blocked prompt.
  - Unreadable Task status on iOS → `TaskRowStatus.unavailable([unread])` (unchanged).

## Boundaries & security

- **Untrusted input (OSC 7501):** Terminal escape sequences come from arbitrary subprocesses. `ProgramStatusReport.ask` MUST continue filtering `msg` through `ProgramStatusReport.displaySafe(_:)` (stripping Unicode format and control scalars) before checking emptiness and joining, while rendering via `Text(verbatim:)` so Markdown/links in `msg` stay literal.
- **Scale & latency:** `ProgramStatusRecords.blocked` scans at most 64 bounded records (`O(64)` reverse scan, identical cost to prior `summary`). Zero additional allocations or renders on non-blocked updates.
- **Design ratchet:** `DesignRatchetTests` tracks `middleDotJoin` (`joined(separator: " · ")`) in `Loopflow` outside `Design/` (baseline `8`). Replacing `displayText`'s one `joined(separator: " · ")` with `ask`'s one `joined(separator: " · ")` keeps the count at `8` (verify via `DesignRatchetTests`).
- **Security review:** Not required — no auth, secrets, outbound data, or new untrusted-input parsers change; existing `displaySafe` and literal-text guarantees remain covered by `ProgramStatusTests`.

## What goes

- **Deleted file:** `swift/Loopflow/Design/StatusMark+ProgramStatus.swift`.
- **Deleted symbols:**
  - `ProgramStatusState.label`, `ProgramStatusState.summaryOrder`, `ProgramStatusState.workTone`
  - `ProgramStatusReport.displayText`
  - `ProgramStatusRecords.summary`, `ProgramStatusRecords.app(for:)`
  - `TaskRowStatus.Source`, `TaskRowStatus.ask`, `TaskRowStatus.program(...)`, `TaskRowStatus.lifecycle(...)`, `TaskRowStatus.unread(...)`, and accessibility IDs `work-task-lifecycle-*`, `work-program-status-*`, `work-program-status-unavailable-*`
  - `TaskState` (`swift/Loopflow/Models/WorkStatus.swift`)
  - `SessionRecord.statusLabel`, `SessionAvailability.label`
  - `WorkTone.running`, `WorkTone.done`
  - Doc comments that name deleted symbols: the `TaskRowStatus` and `TaskRow` headers in `TaskRow.swift` (`ProgramStatusState.label`, `TaskState.label`, "what its conversation reports, else its condition or lifecycle") and the `WorkTone` header.
- **Deleted / rewritten tests:**
  - Delete `ProgramStatusTests.inheritedAppIsResolvedWithoutChangingRecords` and `ProgramStatusTests.labelRendersProgramTextLiterally`.
  - Update `ProgramStatusTests` assertions from `.summary`/`.displayText` to `.blocked`/`.records`/`.ask`, adding coverage for bare `.blocked`, invisible-only `msg`, and `nil` `ask` for `.done`/`.working`/`.idle`/`.error`/`.clear`.
  - `ProgramStatusTests` lines 129, 177 and 199 assert a `.working` state, a non-blocked `msg` and an `.idle` state through `summary`; `blocked` cannot stand in, so they read `records.last`.
  - Update `OwnerStreamTests.ownerReportsAndClearUseTheSharedStatusShapeWithoutChangingTheSize` (`.summary` → `.blocked`; the final `summary == nil` becomes `records.isEmpty`).
  - Delete the `statusLabel` assertion at `DTOFixtureTests.swift:521`.
  - Update `DTOFixtureTests.sessionPageFixture` (`.summary` → `.blocked`) and `WorkDesktopTests` (`prompt.displayText` → `prompt.ask`).
  - Update `WorkPaletteTests`: remove `.running`/`.done` from `contrast`, `independentRoles`, `chipPalette`; replace `.program(.idle)` and `StatusMark("Busy", tone: .running)` in `quietAvailability` with `.execution(.idle, sentence: nil)` and `StatusMark("Waiting", tone: .warning)`; rebuild `statusWithSelectionAndFocus` on `StatusMark("Waiting", tone: .warning)` (and `.failure`/`.stopped`) instead of `StatusMark(status:)`.
- **Exclusions (not in this change):**
  - Rust `SelectionState::{Available, Busy}` in `rust/loopflow-execution/src/store/selections.rs` (tracked under parent `LOO-1149`).
  - Emitting OSC 7501 `State::Done` on exit 0 in `transport.rs` / `hosted.rs` (part of the Rex Program Status 0.2 spec consumed by external hosts).
  - `docs/surfaces.md:1447-1450` (OSC 7501 paragraph, "Typing dismisses finished and error reports"); see Deferred findings.

## Passes

1. **Delete program display vocabulary & reshape callers (Mac + iOS).**
   - Replace `label`/`summaryOrder`/`displayText`/`summary`/`app(for:)` in `swift/Loopflow/Models/ProgramStatus.swift` with `blocked` and `ask` (handling bare `.blocked` and invisible-only `msg`).
   - Repoint `WorkSessionDeckStore.waitingInTerminal(for:)` (`swift/LoopflowMac/Work/WorkSessionDeckView.swift`).
   - Delete `swift/Loopflow/Design/StatusMark+ProgramStatus.swift`; simplify `swift/Loopflow/Design/TaskRow.swift`; delete `TaskState` in `swift/Loopflow/Models/WorkStatus.swift`; delete `statusLabel` and `SessionAvailability.label`.
   - Delete `WorkTone.running` and `WorkTone.done` in `swift/LoopflowDesign/Tokens/WorkTone.swift`, drop their dead arms in `swift/LoopflowiOS/SessionOverviewGridView.swift`, and update `ThemeCard` words in `swift/LoopflowMac/Views/ThemeChooser.swift`. (The `DESIGN.md` and `swift/README.md` edits are already applied.)
2. **Update tests, verify Mac + iOS + boundaries, and inspect screenshots.**
   - Update `ProgramStatusTests`, `OwnerStreamTests`, `WorkPaletteTests`, `DTOFixtureTests`, and `WorkDesktopTests`.
   - Run the Desktop test suite (`ProgramStatusTests`, `OwnerStreamTests`, `WorkPaletteTests`, `DesignDisciplineTests`, `DesignRatchetTests`, `DTOFixtureTests`, `WorkDesktopTests`), iOS Simulator tests (`TaskFeedTests`, `SessionTerminalTests`), and `scripts/check_swift_multiplatform_boundaries.py`.
   - Render and inspect `screenshots --catalog` and `screenshots` across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (Task rows, Chat banner, and Settings → Appearance theme cards).

## Visual Intent

- **Chrome budget.** Zero chrome added or moved. Removes one unused status-mark initializer (`StatusMark(status:)`) and three unused row status constructors (`.program`, `.lifecycle`, `.unread`). Preserves `WindowHeader`, `PaneHeader` (≤ 38 pt, max 3 trailing controls), and resting `72–76 pt` composer budgets unchanged.
- **Hierarchy.** Unchanged. Task rows lead with full title, then ID and Run status word (`Waiting / Working / Stopped / Idle`), preserving monotonic `Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY`. In `SessionChatView`, the `"Waiting in terminal"` banner drops the redundant `"Blocked · "` prefix so the program's kind and message read directly beneath the title. `ThemeCard` swatch labels align with Run status (`Working`, `Waiting`, `Failed`).
- **Surfaces and themes.** Reuses `StatusMark`, `StatusDot`, `TaskRow`, and `InlineCallout` from `LoopflowDesign` unchanged. Removes `ProgramStatusState.workTone` (the last mapping that painted a non-completed state green) and the unused `WorkTone.running` / `.done` cases while keeping all 24 bundled themes' palette tokens intact.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots`, then inspect rendered PNGs directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` — specifically verifying the `TaskRow` catalog view, Desktop sidebar/outliner rows, Chat `"Waiting in terminal"` banner, and Settings → Appearance `ThemeCard` previews.

## Review targets

Set by the plan-stage concept review (`.lf/scratch/concept-review.html`); no code existed yet. The built review checks each:

- The headless acceptance greps in `## Outcome & demo` return nothing, including `"Available"` and `statusLabel: String`.
- `waitingInTerminal(for:)` is one expression over `snapshot.blocked?.ask`, and `ProgramStatusState` has no members beyond its cases.
- A blocked report shows the banner sentence without a `Blocked · ` prefix; a bare blocked report still shows the banner; `.done`, `.working`, `.idle` and `.error` reports show none.
- `rg -n '\.summary\b' swift/LoopflowTests/{ProgramStatusTests,OwnerStreamTests,DTOFixtureTests}.swift` returns nothing.
- No doc comment in `TaskRow.swift` or `WorkTone.swift` names a deleted symbol or a "lifecycle"/"conversation reports" row status.

## Docs

No end-user guide changes are needed for this cleanup (`docs/surfaces.md:1447-1450` remains deferred to `LOO-1149`, and `docs/surfaces.md:343,800` already match the **Waiting in terminal** banner). Updated contributor/architecture docs in place:

- `DESIGN.md` — removed deleted `StatusMark(status:)` from the `swift/Loopflow/Design/` domain-adapter list.
- `swift/README.md` — removed deleted `StatusMark(status:)` from the `swift/Loopflow/Design/` domain-adapter list.

## Deferred findings

For `ship-review`. None blocks this change.

- **`docs/surfaces.md:1447-1450`** still tells readers that typing "dismisses finished and error reports". The reducer does, but no Desktop surface shows those reports (true before this change too). Rewriting it means deciding what OSC 7501 promises a person; belongs with `LOO-1149`. Cost: one paragraph once that is decided.
- **Rust `SelectionState::{Available, Busy, Blocked, Error}`** (`rust/loopflow-execution/src/store/selections.rs`, read by `rust/loopflow/src/lf/commands/waves.rs`) is the CLI twin of the vocabulary deleted here. Retiring it changes `lf` filter behaviour; tracked under `LOO-1149`.
- **Bare blocked sentence.** `"Open the terminal to respond."` sits above an `Open TUI` button. Alternative: banner with title and button, no sentence, at the cost of `ask` no longer being a plain `String?`. Kept the plan's choice.
- **Notes.** `SessionRecord.programStatus` has no Swift reader, so a remote Machine's blocked prompt shows no banner (no real case found). Swift `ProgramStatusReducer` and Rust `loopflow-terminal` reduce the same protocol for different transports. `TaskRowStatus.detail` and private `reason` may fold once `ask` is gone.
