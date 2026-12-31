# Move turn-diff disclosure into SessionChatModel and capture open patch well on iPhone

Task `8a225d` — follow-up from `87013d` (PR #2465) ship-review f1. One coherent PR; touches shared Chat (`swift/Loopflow/Views/Chat/`), macOS tests (`swift/LoopflowTests/`), iPhone tests (`swift/LoopflowiOSTests/`), and `.lf/qa/iphone-simulator.md`.

## Outcome & demo

Opening a checkout-changes card in Chat stores its disclosure state in `SessionChatModel` (matching every other expandable chat row), so scrolling past a `LazyVStack` recycle, switching panels/views on the same model, or receiving a delayed transcript join (`turn: nil → key`) keeps the patch well open. One identity, `SessionTurnDiff.ID`, names an interval both as a scroll target and as a disclosure key, so a join neither rebuilds the card nor reloads its patch. Opening or closing a card also routes through `SessionChatModel.disclose`, bumping `disclosureRevision` and leaving latest-follow off. On iPhone, `testChatShowsCheckoutSnapshots` expands the card via `SessionChatModel`, receives a real patch from `HeldServer`, and captures deterministic screenshots of both the collapsed card and the open patch well in Loopflow Light, Loopflow Dark, and Terracotta.

**Headless acceptance check (demo):**

```sh
# 1. macOS model + view + remount + Desktop design/snapshot checks
swift test --package-path swift --filter 'SessionChatModelTests|SessionChatViewTests|ChatTurnDiffTests'
scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'
uv run python scripts/loopflow-dev.py screenshots

# 2. iPhone Simulator captures (6 PNGs: 3 collapsed + 3 expanded) + byte-exact determinism
( set -e; runs=$(mktemp -d .lf/scratch/screens.XXXXXX)
  uv run python scripts/test_ios.py --action build-for-testing
  for d in a b; do
    uv run python scripts/test_ios.py --action test-without-building --screenshots \
      --output "$runs/$d" -only-testing:LoopflowiOSTests/SessionChatTests/testChatShowsCheckoutSnapshots
  done
  uv run python scripts/diff_screenshots.py "$runs/a" "$runs/b" )

# 3. Repo rules (including .lf/qa/iphone-simulator.md <= 150 lines)
uv run python scripts/check_repo_rules.py
```

Expect `0 of 6 differ` on the iPhone determinism run, `chat-checkout-snapshots-<theme>.png` unchanged against `main`, and `chat-checkout-patch-<theme>.png` showing the open code well with added and removed diff fills in all three themes.

## Noun inventory

| Noun | Status | Rationale |
|---|---|---|
| `ChatTurnDiffCard.expanded` (`@State`) | **deleted** | Duplicated disclosure ownership inside a recyclable view; caused scroll/remount collapse and blocked hosted tests. |
| `SessionTurnDiff.ID` (`Identifiable`) | **new, the only identity** | `(beforeOID, afterOID, recordedAt)`, declared as an `Identifiable` extension in `ChatTimelineProjection.swift`. The server re-derives `turn` on every read (`turn_snapshots.rs:729`); every other field is fixed by the two snapshot trees. Named `ID`, not `Capture`: in Rust a `Capture` is one snapshot and this value names the `Interval` between two. |
| `ChatTimelineTarget.diff(SessionTurnDiff)` | **collapsed into `.diff(SessionTurnDiff.ID)`** | The whole value as `ForEach` identity made a join (`turn: nil → key`) a new row: the card was torn down, losing `patch`, `fileLimit`, `rowLimit`, fork outcome and an open note editor. Mirrors `.row(Row.ID)` + `indexByID`: the view looks the interval up by ID. `placing`'s `seen` set dedups on the same ID. |
| `SessionChatModel.expandedDiffs: Set<SessionTurnDiff.ID>` + `isExpanded(_: SessionTurnDiff.ID)` + `toggleExpanded(_: SessionTurnDiff.ID)` | **survives** | Mirrors `expandedKeys` / `isExpanded(_: ChatItemKey)` for intervals that may have no `ChatItemKey` (unjoined rows). Toggles via `disclose { }`. |
| `ChatTurnDiffCard.model` (`SessionChatModel`) | **survives** | Passes the host-owned `@Observable` model into the card (matching `ChatTimelineRowView`), keeping observation scoped to the card body rather than re-evaluating `SessionChatView.timeline`. |
| `ChatTurnDiffCard.willToggleDisclosure` | **survives** | View-only callback setting `SessionChatView.collapseRevision` so collapsing a card at the bottom can resume following latest. |
| `SessionChatView.turnDiffReading` | **survives** | View-owned async snapshot list; `expandedDiffs` needs no pruning or presence guard, so disclosure does not require moving it. A remount still re-reads the list (see `## Deferred findings` d1). |
| `ChatTurnDiffCard.patch`, `fileLimit`, `forking`, `forked`, `forkFailure` | **survives** | Transient card-local fetch/UI state; `.task(id: expanded)` reloads the patch cleanly when an open card remounts. |
| `HeldServer.showTurnDiffs(joining:)` return value | **collapsed** | Returns the already-constructed `[SessionTurnDiff]` (`@discardableResult`), eliminating the duplicate `stream.loadTurnDiffs()` round trip in `testChatShowsCheckoutSnapshots`. |
| `HeldServer.patchReads` + null-path `work.diff` branch | **survives** | Records and serves `work.diff(path: nil, base:, head:)` requests in iOS fixture tests; existing `path == Self.changedPath` branch stays separate for single-file Changes sheet tests. |
| `XCTestCase.checkColor(_:fill:theme:)` (in `SimulatorCapture.swift`) | **collapsed** | Moved out of `MachineThemeTests` so both `MachineThemeTests` and `SessionChatTests` share one pixel assertion helper; `capturePixels` adds a `width: CGFloat = 390` parameter. |

Migration-only pieces: none (pure client UI state + test harness; zero wire/SQLite changes).

## Source of truth & affected surfaces

- **Canonical disclosure state:** `SessionChatModel.expandedDiffs: Set<SessionTurnDiff.ID>` (`swift/Loopflow/Views/Chat/SessionChatModel.swift`), keyed by `SessionTurnDiff.id` (`beforeOID`, `afterOID`, `recordedAt`) defined in `swift/Loopflow/Views/Chat/ChatTimelineProjection.swift` (keeping `swift/Loopflow/Models/Contract/SessionTurnDiff.swift` a pure wire mirror).
- **Server join behavior (verified):** `rust/loopflow-execution/src/git/turn_snapshots.rs:612,729` recomputes `SessionTurnDiff.turn` on every `session.turn_diffs` read; it flips `nil → key` once transcript capture catches up and `key → nil` if two turns overlap. `before_oid`, `after_oid`, and `recorded_at` come from immutable snapshot refs. `recordedAt` stays in the key because tree OIDs can repeat across edit → revert → re-edit.
- **Row identity:** `ChatTimelineTarget.diff(SessionTurnDiff.ID)` — the same ID. `SessionChatView.timeline` resolves each rendered target with `diffs.first(where: { $0.id == id })` (at most 64 intervals; questions.md 7).
- **Consumers:**
  - `ChatTurnDiffCard` (`swift/Loopflow/Views/Chat/ChatTurnDiffCard.swift`): computes `expanded` from `model.isExpanded(interval.id)`; button runs `willToggleDisclosure(expanded)` then `model.toggleExpanded(interval.id)`. `.task(id: expanded)` triggers `load()` both on user toggle and on remount when already open (and on programmatic `model.toggleExpanded(_:)` in tests).
  - `SessionChatView.timeline` (`swift/Loopflow/Views/Chat/SessionChatView.swift:443`): resolves `.diff(id)` to its interval and passes `model: model` to `ChatTurnDiffCard`. Shared by Desktop (`WorkSessionDeckView`) and Mobile (`SessionChatContainerView`).
  - `ChatTurnDiffTests` (`swift/LoopflowTests/ChatTurnDiffTests.swift:56`): passes `model: SessionChatModel()`.
  - `OffscreenSnapshotHarnessTests` (`swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift:1236`): continues pressing `ChatTurnDiffCard.summary(interval)` to open `.pinnedDiff`; no change needed.
  - `SessionChatTests.testChatShowsCheckoutSnapshots` (`swift/LoopflowiOSTests/SessionChatTests.swift:747`): consumes returned diffs from `HeldServer.showTurnDiffs(joining:)`, captures collapsed state, toggles `diffs[0].id` open, resolves `.diff(id)` targets back to intervals for the summary assertion, waits for `patchReads`, calls `jumpToLatest()`, captures expanded state with `capturePixels`, and asserts both rendered diff line fills.
- **Absent / error states:**
  - Unjoined interval (`turn == nil`): the ID is valid; disclosure, loaded patch and card-local state all survive a subsequent join because the row keeps its identity.
  - Skipped interval (`missedReason != nil`) or missing `read`/`beforeOID`/`afterOID`: card renders non-interactive heading only, same as today.
  - Stale ID (interval disappears from `turnDiffs`): harmlessly matches nothing; no pruning required because the set only grows on explicit taps.
  - Failed `work.diff` read on an open card: `patch.failure` renders error + `Retry patch` inside the open well, unchanged.

## Boundaries & security

- **Latency & scale:** `expandedDiffs` grows by one entry per user toggle per Session (`O(1)` lookup); `SessionTurnDiff.ID` is three small fields. Remounting an open card triggers one `work.diff` RPC and one off-main `ReviewDiff.parse`.
- **Scroll & viewport restoration (key risk):**
  1. `toggleExpanded(_:SessionTurnDiff)` now runs inside `disclose { }`, updating `disclosureRevision`. `SessionChatView`'s `.transaction` disables SwiftUI's automatic scroll offset adjustment when `!model.isFollowingLatest && disclosureBeforePaging != model.disclosureRevision`.
  2. In `SessionChatViewTests.findAndFocusReturnFromInsideAnExpandedDiff` (`swift/LoopflowTests/SessionChatViewTests.swift:173-242`), switching to Terminal and back remounts `SessionChatView` on the same `model`. Previously the patch collapsed on remount so `takeChatOffset()` saw a smaller `contentSize` and fell back to `passage`. Now the card stays expanded and reloads asynchronously (`readTurnDiffs` + `readPatch` + `Task.detached { ReviewDiff.parse }`); the saved offset is taken once, when `visible.targets` first reports, and the patch needs two further render passes to load, so the expected result is still the `passage` fallback, followed by the well reopening on its own. The same test asserts both; if the offset ever restores into the patch instead, that is d1, not a test to loosen.
- **Color math on iPhone (verified):** Inside `ChatTurnDiffCard`, diff rows render inside `.codeWell()` over `.stage` (`WorkPanelsView` sets `.ground(.stage)`). `LoopflowPalette.diffLine` paints line backgrounds at `DiffHighlight.lineOpacity` (`0.45`) over the well (`palette.codeWell.over(palette.stage)`), while opaque `palette.diffAdded`/`diffRemoved` only appears on word-level diffs inside paired lines. `testChatShowsCheckoutSnapshots` must assert the composited line fills `ThemePaint(rgb: palette.diffAdded, opacity: DiffHighlight.lineOpacity).over(well)` and `ThemePaint(rgb: palette.diffRemoved, opacity: DiffHighlight.lineOpacity).over(well)` so the check is exact across all three themes and proves the well compositing.
- **iPhone capture framing:** `session_turn_diffs_answer.json` reports `3 files · +18 −2`. The null-path `work.diff` fixture in `HeldServer` should match `3 files · +18 −2` with zero context lines and short lines (≤ 32 chars so nothing wraps at 375 pt), placing the `-2` removed lines in the third file (paired with `+` lines) so both added and removed fills remain in the bottom viewport after `jumpToLatest()`.
- **Playbook budget:** `scripts/check_repo_rules.py` enforces `QA_MD_MAX_LINES = 150`. `.lf/qa/iphone-simulator.md` is at 147 lines; trim tightly when updating `0 of 3` → `0 of 6` and noting the null-path `work.diff` answer.
- **Security review:** Not required — no auth, secrets, outbound data, permissions, or untrusted wire parsing changes.

## What goes

**Deleted in this change:**
- `@State private var expanded = false` in `swift/Loopflow/Views/Chat/ChatTurnDiffCard.swift`.
- Duplicate `let diffs = try await stream.loadTurnDiffs()` in `swift/LoopflowiOSTests/SessionChatTests.swift:763`.
- Private `checkColor(_:fill:theme:)` in `swift/LoopflowiOSTests/MachineThemeTests.swift:390` (moved to `SimulatorCapture.swift`, not copied).

**Not in this change:**
- Caching the loaded `TaskDiffSnapshot`/`ReviewDiff` inside `SessionChatModel` across remounts (a recycled open card re-reads `work.diff`).
- Scrolling a newly expanded well into view when opened below the fold (matches all other chat disclosures).
- Including joined diffs in `toggleFocusedTurnDisclosures` ("Expand all in turn").
- Moving the interval list (`turnDiffReading`) into `SessionChatModel` (d1).

## Passes

### Pass 1 — 90f6ee3f44 keeps disclosure and row identity on the same interval. Six focused Mac tests passed, including one patch read across a late join and automatic reopening at the saved passage after Terminal.

### Pass 2 — 6c59ee7f01 serves the three-file patch from HeldServer and captures both states in one window. The Simulator test passed all three theme and request checks.

### Pass 3 — Verified 6c59ee7f01 against 25430941b5. Inspected six iPhone images (.lf/scratch/screens/a) and three desktop-pinned-diff scenes. Repeat iPhone 0 of 6 differ, collapsed iPhone and Desktop each 0 of 3 differ from main. Design checks (15) and repo rules passed. Three unrelated Desktop scenes timed out during concurrent builds. The full capture passed in isolation with unchanged deadlines (.lf/scratch/desktop-isolated.log).

## Edited docs

- `.lf/qa/iphone-simulator.md` — updated `testChatShowsCheckoutSnapshots` determinism expectation (`0 of 3` → `0 of 6`, collapsed + open patch across Light, Dark, and Terracotta) and documented `HeldServer`'s `showTurnDiffs(joining:)` return value and null-path `work.diff` / `patchReads` fixture behavior. (No end-user product docs needed changes; `docs/surfaces.md` already covers per-turn checkout diff cards.)

## Visual Intent

- **Chrome budget.** Zero chrome added, folded, or removed. `WindowHeader`, `PaneHeader`, `Composer`, and `ChatTurnDiffCard` controls are unchanged.
- **Hierarchy.** Unchanged: meta-weight `Checkout changes observed between snapshots · …` heading with leading chevron; patch well collapses/recedes by default; inside the open well, file paths (`Typography.textStrong`) lead monospace diff rows (`Typography.mono`).
- **Surfaces and themes.** Reuses existing `LoopflowDesign` primitives (`codeWell()`, `LoopflowButtonStyle`, `InlineCallout`, `palette.diffLine`). Single stage level; no new colors; diff fills remain scoped to added/removed lines across all 24 bundled themes.
- **Visual verification.** Inspect all six iPhone Simulator PNGs (`chat-checkout-snapshots-*` and `chat-checkout-patch-*`) in Loopflow Light, Loopflow Dark, and Terracotta (verifying `0 of 6 differ` determinism and unchanged collapsed baselines), plus Desktop screenshots (`uv run python scripts/loopflow-dev.py screenshots`) confirming the turn-diff scene is unchanged.

## Review targets

None open. Built concept review at `b5e3d44b6f` found all three plan-review targets met: `.diff(SessionTurnDiff.ID)` is the row identity, `joiningAnOpenDiffKeepsItsLoadedPatch` passes with one patch read across a join (`.lf/scratch/compress-mac.log`), and `SessionChatModel.expandedDiffs` is the only disclosure store.

## Deferred findings` d1). |
| `ChatTurnDiffCard.patch`, `fileLimit`, `forking`, `forked`, `forkFailure` | **survives** | Transient card-local fetch/UI state; `.task(id: expanded)` reloads the patch cleanly when an open card remounts. |
| `HeldServer.showTurnDiffs(joining:)` return value | **collapsed** | Returns the already-constructed `[SessionTurnDiff]` (`@discardableResult`), eliminating the duplicate `stream.loadTurnDiffs()` round trip in `testChatShowsCheckoutSnapshots`. |
| `HeldServer.patchReads` + null-path `work.diff` branch | **survives** | Records and serves `work.diff(path: nil, base:, head:)` requests in iOS fixture tests; existing `path == Self.changedPath` branch stays separate for single-file Changes sheet tests. |
| `XCTestCase.checkColor(_:fill:theme:)` (in `SimulatorCapture.swift`) | **collapsed** | Moved out of `MachineThemeTests` so both `MachineThemeTests` and `SessionChatTests` share one pixel assertion helper; `capturePixels` adds a `width: CGFloat = 390` parameter. |

Migration-only pieces: none (pure client UI state + test harness; zero wire/SQLite changes).

## Source of truth & affected surfaces

- **Canonical disclosure state:** `SessionChatModel.expandedDiffs: Set<SessionTurnDiff.ID>` (`swift/Loopflow/Views/Chat/SessionChatModel.swift`), keyed by `SessionTurnDiff.id` (`beforeOID`, `afterOID`, `recordedAt`) defined in `swift/Loopflow/Views/Chat/ChatTimelineProjection.swift` (keeping `swift/Loopflow/Models/Contract/SessionTurnDiff.swift` a pure wire mirror).
- **Server join behavior (verified):** `rust/loopflow-execution/src/git/turn_snapshots.rs:612,729` recomputes `SessionTurnDiff.turn` on every `session.turn_diffs` read; it flips `nil → key` once transcript capture catches up and `key → nil` if two turns overlap. `before_oid`, `after_oid`, and `recorded_at` come from immutable snapshot refs. `recordedAt` stays in the key because tree OIDs can repeat across edit → revert → re-edit.
- **Row identity:** `ChatTimelineTarget.diff(SessionTurnDiff.ID)` — the same ID. `SessionChatView.timeline` resolves each rendered target with `diffs.first(where: { $0.id == id })` (at most 64 intervals; questions.md 7).
- **Consumers:**
  - `ChatTurnDiffCard` (`swift/Loopflow/Views/Chat/ChatTurnDiffCard.swift`): computes `expanded` from `model.isExpanded(interval.id)`; button runs `willToggleDisclosure(expanded)` then `model.toggleExpanded(interval.id)`. `.task(id: expanded)` triggers `load()` both on user toggle and on remount when already open (and on programmatic `model.toggleExpanded(_:)` in tests).
  - `SessionChatView.timeline` (`swift/Loopflow/Views/Chat/SessionChatView.swift:443`): resolves `.diff(id)` to its interval and passes `model: model` to `ChatTurnDiffCard`. Shared by Desktop (`WorkSessionDeckView`) and Mobile (`SessionChatContainerView`).
  - `ChatTurnDiffTests` (`swift/LoopflowTests/ChatTurnDiffTests.swift:56`): passes `model: SessionChatModel()`.
  - `OffscreenSnapshotHarnessTests` (`swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift:1236`): continues pressing `ChatTurnDiffCard.summary(interval)` to open `.pinnedDiff`; no change needed.
  - `SessionChatTests.testChatShowsCheckoutSnapshots` (`swift/LoopflowiOSTests/SessionChatTests.swift:747`): consumes returned diffs from `HeldServer.showTurnDiffs(joining:)`, captures collapsed state, toggles `diffs[0].id` open, resolves `.diff(id)` targets back to intervals for the summary assertion, waits for `patchReads`, calls `jumpToLatest()`, captures expanded state with `capturePixels`, and asserts both rendered diff line fills.
- **Absent / error states:**
  - Unjoined interval (`turn == nil`): the ID is valid; disclosure, loaded patch and card-local state all survive a subsequent join because the row keeps its identity.
  - Skipped interval (`missedReason != nil`) or missing `read`/`beforeOID`/`afterOID`: card renders non-interactive heading only, same as today.
  - Stale ID (interval disappears from `turnDiffs`): harmlessly matches nothing; no pruning required because the set only grows on explicit taps.
  - Failed `work.diff` read on an open card: `patch.failure` renders error + `Retry patch` inside the open well, unchanged.

## Boundaries & security

- **Latency & scale:** `expandedDiffs` grows by one entry per user toggle per Session (`O(1)` lookup); `SessionTurnDiff.ID` is three small fields. Remounting an open card triggers one `work.diff` RPC and one off-main `ReviewDiff.parse`.
- **Scroll & viewport restoration (key risk):**
  1. `toggleExpanded(_:SessionTurnDiff)` now runs inside `disclose { }`, updating `disclosureRevision`. `SessionChatView`'s `.transaction` disables SwiftUI's automatic scroll offset adjustment when `!model.isFollowingLatest && disclosureBeforePaging != model.disclosureRevision`.
  2. In `SessionChatViewTests.findAndFocusReturnFromInsideAnExpandedDiff` (`swift/LoopflowTests/SessionChatViewTests.swift:173-242`), switching to Terminal and back remounts `SessionChatView` on the same `model`. Previously the patch collapsed on remount so `takeChatOffset()` saw a smaller `contentSize` and fell back to `passage`. Now the card stays expanded and reloads asynchronously (`readTurnDiffs` + `readPatch` + `Task.detached { ReviewDiff.parse }`); the saved offset is taken once, when `visible.targets` first reports, and the patch needs two further render passes to load, so the expected result is still the `passage` fallback, followed by the well reopening on its own. The same test asserts both; if the offset ever restores into the patch instead, that is d1, not a test to loosen.
- **Color math on iPhone (verified):** Inside `ChatTurnDiffCard`, diff rows render inside `.codeWell()` over `.stage` (`WorkPanelsView` sets `.ground(.stage)`). `LoopflowPalette.diffLine` paints line backgrounds at `DiffHighlight.lineOpacity` (`0.45`) over the well (`palette.codeWell.over(palette.stage)`), while opaque `palette.diffAdded`/`diffRemoved` only appears on word-level diffs inside paired lines. `testChatShowsCheckoutSnapshots` must assert the composited line fills `ThemePaint(rgb: palette.diffAdded, opacity: DiffHighlight.lineOpacity).over(well)` and `ThemePaint(rgb: palette.diffRemoved, opacity: DiffHighlight.lineOpacity).over(well)` so the check is exact across all three themes and proves the well compositing.
- **iPhone capture framing:** `session_turn_diffs_answer.json` reports `3 files · +18 −2`. The null-path `work.diff` fixture in `HeldServer` should match `3 files · +18 −2` with zero context lines and short lines (≤ 32 chars so nothing wraps at 375 pt), placing the `-2` removed lines in the third file (paired with `+` lines) so both added and removed fills remain in the bottom viewport after `jumpToLatest()`.
- **Playbook budget:** `scripts/check_repo_rules.py` enforces `QA_MD_MAX_LINES = 150`. `.lf/qa/iphone-simulator.md` is at 147 lines; trim tightly when updating `0 of 3` → `0 of 6` and noting the null-path `work.diff` answer.
- **Security review:** Not required — no auth, secrets, outbound data, permissions, or untrusted wire parsing changes.

## What goes

**Deleted in this change:**
- `@State private var expanded = false` in `swift/Loopflow/Views/Chat/ChatTurnDiffCard.swift`.
- Duplicate `let diffs = try await stream.loadTurnDiffs()` in `swift/LoopflowiOSTests/SessionChatTests.swift:763`.
- Private `checkColor(_:fill:theme:)` in `swift/LoopflowiOSTests/MachineThemeTests.swift:390` (moved to `SimulatorCapture.swift`, not copied).

**Not in this change:**
- Caching the loaded `TaskDiffSnapshot`/`ReviewDiff` inside `SessionChatModel` across remounts (a recycled open card re-reads `work.diff`).
- Scrolling a newly expanded well into view when opened below the fold (matches all other chat disclosures).
- Including joined diffs in `toggleFocusedTurnDisclosures` ("Expand all in turn").
- Moving the interval list (`turnDiffReading`) into `SessionChatModel` (d1).

## Passes

### Pass 1 — 90f6ee3f44 keeps disclosure and row identity on the same interval. Six focused Mac tests passed, including one patch read across a late join and automatic reopening at the saved passage after Terminal.

### Pass 2 — 6c59ee7f01 serves the three-file patch from HeldServer and captures both states in one window. The Simulator test passed all three theme and request checks.

### Pass 3 — Verified 6c59ee7f01 against 25430941b5. Inspected six iPhone images (.lf/scratch/screens/a) and three desktop-pinned-diff scenes. Repeat iPhone 0 of 6 differ, collapsed iPhone and Desktop each 0 of 3 differ from main. Design checks (15) and repo rules passed. Three unrelated Desktop scenes timed out during concurrent builds. The full capture passed in isolation with unchanged deadlines (.lf/scratch/desktop-isolated.log).

## Edited docs

- `.lf/qa/iphone-simulator.md` — updated `testChatShowsCheckoutSnapshots` determinism expectation (`0 of 3` → `0 of 6`, collapsed + open patch across Light, Dark, and Terracotta) and documented `HeldServer`'s `showTurnDiffs(joining:)` return value and null-path `work.diff` / `patchReads` fixture behavior. (No end-user product docs needed changes; `docs/surfaces.md` already covers per-turn checkout diff cards.)

## Visual Intent

- **Chrome budget.** Zero chrome added, folded, or removed. `WindowHeader`, `PaneHeader`, `Composer`, and `ChatTurnDiffCard` controls are unchanged.
- **Hierarchy.** Unchanged: meta-weight `Checkout changes observed between snapshots · …` heading with leading chevron; patch well collapses/recedes by default; inside the open well, file paths (`Typography.textStrong`) lead monospace diff rows (`Typography.mono`).
- **Surfaces and themes.** Reuses existing `LoopflowDesign` primitives (`codeWell()`, `LoopflowButtonStyle`, `InlineCallout`, `palette.diffLine`). Single stage level; no new colors; diff fills remain scoped to added/removed lines across all 24 bundled themes.
- **Visual verification.** Inspect all six iPhone Simulator PNGs (`chat-checkout-snapshots-*` and `chat-checkout-patch-*`) in Loopflow Light, Loopflow Dark, and Terracotta (verifying `0 of 6 differ` determinism and unchanged collapsed baselines), plus Desktop screenshots (`uv run python scripts/loopflow-dev.py screenshots`) confirming the turn-diff scene is unchanged.

## Review targets

Concept review of the plan (pass 1, before code). Checkable once Pass 1 lands:

- `grep -n "SessionTurnDiff" swift/Loopflow/Views/Chat/ChatTimelineProjection.swift` shows `case diff(SessionTurnDiff.ID)`; no `Capture` type exists in Swift.
- A join arriving on an open card issues no second `work.diff` read and keeps `main.swift` on screen (Pass 1 step 5).
- `ChatTurnDiffCard` holds no disclosure `@State`; `SessionChatModel.expandedDiffs` is the only store.

## Deferred findings

- **d1 — The interval list has a different owner than the transcript and the disclosure state.** `SessionChatView.turnDiffReading` is view `@State`; `SessionChatModel` owns the transcript and, after this change, which intervals are open. On every remount (Terminal and back, panel switch) the cards are absent until `session.turn_diffs` answers, with a 1 s sleep first in a live Session (`SessionChatView.swift:391`), then an open card re-reads `work.diff`. The document height therefore never equals the saved one, so `takeChatOffset()` cannot restore an exact offset in any Session that shows checkout cards. Pre-existing; disclosure survives it. Moving the reading into `SessionChatModel` (refresh task stays in the view) is about 40 lines plus test moves. Separate outcome: Pass 1 landed on the passage and reopened the well with unchanged deadlines, so the race did not appear.
- **d2 — Loaded patch stays card-local.** A recycled open card shows "Loading patch…" again. Follows d1; same owner question.
- **d3 (note) — Two skipped intervals recorded in the same second share an ID** (`nil`, `nil`, `recordedAt`); `placing` keeps the first. They are not expandable, and no real case is known.
- **d4 (note) — `willToggleDisclosure` and `disclose` both clear latest-follow.** Same double write as every other chat row; leave it with them.
- **d5 (note) — "Expand all in turn" skips checkout cards.** Unchanged; ask only if someone misses it.
- **d6 (note) — `expandedDiffs` is never pruned**, unlike `expandedKeys` (intersected with present keys). Bounded by the server's 64 captures per Session; a stale entry matches nothing. Pruning needs the interval list in the model, so it follows d1.
