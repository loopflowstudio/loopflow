# Carry errors as FailureText at the remaining Desktop callouts

Follow-up to PR #2423. Indivisible change, one PR, Swift only, on the `desktop` flow.

## Observations (read at 56770f7d16)

- Thirteen failure surfaces still store a caught error as `String` (`error.localizedDescription`) and
  render it through `InlineCallout(_, machine:, tone: .failure)`. Everything lands in selectable mono.
- Two kinds of text are flattened that way today:
  - `RegistryQueryError("guidance")` — authored prose, shown in mono.
  - `ServerError` with `outcome_unknown` — `errorDescription` glues
    `"<raw>. It may have happened; refresh before retrying."` into one mono string.
- `FailureText(error)` already separates both: `.sentence` renders in Atkinson `meta`, `.machine` in mono.
  For every other error it yields `.machine(localizedDescription)`, i.e. exactly what the screen shows now.
- `InlineCallout(_, failure:)` and `FailureText.inlineText` exist (`swift/Loopflow/Design/FailureText+Views.swift`).
- The Task brief's line numbers drifted by a few lines; the sites below are the current ones.

## What to build

Each site keeps the error as `FailureText` from the catch to the view. No new types, no new helpers.

| Site (view) | State to retype | Producer |
|---|---|---|
| `WorkDetailView.swift:217` "Work details unavailable" | `@State detailError: FailureText?` | `:199` |
| `WorkSessionDeckView.swift:167` "Session … unavailable" | `SessionNotice.Reason.failed(FailureText)` | `:419` |
| `WorkSessionDeckView.swift:443,445` viewer / notes | `PaneNotice.openViewerFailed(FailureText)`, `.insertNotesFailed(FailureText)` | `:510`, `:854` |
| `WorkSessionDeckView.swift:667` "Could not load more transcript." | `SessionTranscriptStore.pagingFailure: FailureText?` | `SessionTranscriptStore.swift:309,347` |
| `LandedDetail.swift:115` "PR summary unavailable" | `readError: FailureText?`, computed `failure: FailureText?` | `:84-87`, `:164` |
| `LandedDetail.swift:214` "Could not confirm creation" | `@State failure: FailureText?` | `:245` |
| `RepositoriesWindowView.swift:122` membership | `RepositoriesStore.curationError: FailureText?` | `RepositoriesStore.swift:219` |
| `RepositorySetup.swift:73` "Couldn’t save setting" | `RepositorySettings.saveError: FailureText?` | `RepositorySettings.swift:70` |
| `ScopedSettingRow.swift:48`, `SettingsSearch.swift:261` | `ScopedSettingsModel.RowError.failure: FailureText` (replaces `message`) | `ScopedSettingsModel.swift:43` |
| `MachineFileAccess.swift:30` "File access unavailable" | none — `failure: FailureText(error)` at the view; `Result<FileAccess?, Error>` stays | — |
| `WorkShellDock.swift:178` "Could not confirm shell closure" | `Viewer.Close.failed(FailureText)` | `:78` |
| `SessionChatView.swift:439-445` checkout snapshots | `@State turnDiffFailure: FailureText?` | `:384` |

Every catch becomes `FailureText(error)`; every callout becomes `InlineCallout(title, failure: x) { same actions }`.
`Close` stays `Equatable` (`FailureText` is `Hashable`).

Two producers are wire strings, not caught errors. Both are raw Machine output, so both are `.machine`:

- `SessionTranscriptStore.swift:309` — `.unreadable(reason:)`. `SessionChatModel.apply` already maps the same
  reason to `.machine(reason)`.
- `LandedDetail.swift:85` — `PrBody.unavailable(reason:)`, the error from `observe_landed_pr_by_url`
  (`rust/loopflow-execution/src/ops/work.rs:124`).

`SessionChatView` turn-diff failure, mirroring `ProofOfWorkStrip.swift:56-60`:

```swift
if link == .connected, let turnDiffFailure {
    VStack(alignment: .leading, spacing: Spacing.xxs) {
        Text("Could not read checkout snapshots.").font(Typography.meta)
        turnDiffFailure.inlineText
    }
    .foregroundStyle(palette.textSecondary)
    .padding(.horizontal, density.textInset)
    Button("Retry checkout snapshots") { … }   // unchanged
}
```

This view is shared, so iPhone chat gets the same split.

## What a person sees

- Raw server / OS errors: unchanged (title, mono diagnostic, same buttons).
- Authored guidance (`RegistryQueryError("…")`): now Atkinson `meta` under the title instead of mono.
- Uncertain writes (`outcome_unknown`), most visibly "Could not confirm shell closure" and
  "Could not confirm creation": "It may have happened; refresh before retrying." in Atkinson, the raw
  message alone in mono beneath. Before, one mono string with the guidance appended after the raw text.

## Constraints

- No change to `InlineCallout`, `FailureText`, `StateView`, or any wire DTO.
- `ScopedSettingsModel.report` keeps posting `Notice(error.localizedDescription)`; notices are single-line.
- Don't add a convenience that accepts `String` on the failure path; the point is that a `String` can't reach it.

## Delete — do not maintain

- `RowError.message` (both readers move to `.failure`). `isConflict` survives.
- The `"Could not read checkout snapshots. \(…)"` interpolation.
- No `String`-typed copy of any retyped state may remain beside the `FailureText` one.

`InlineCallout(machine:)` itself survives: non-error callers use it (`WorkFilesView:245` recovery directory,
`RepositoriesWindowView:240,243` scan paths, `ThemeEditor:73` validation list, the catalog).

## Tests

Update what pins the old shape; add nothing that restates the type system.

- `WorkDesktopTests.swift:827` `.failed("rpc: EOF")` → `.failed(.machine("rpc: EOF"))`; assertions on
  `callout.machine` hold.
- `WorkDesktopTests.swift:843-857` pane notices: pass `.machine(error)`; add one authored case
  (`.sentence("Install Ghostty.", machine: error)`) expecting `detail == "Install Ghostty."` and `machine == error`.
  This is the one test that fails if a site flattens again.
- `WorkShellDockTests.swift:43` `.failed("Offline")` → `.failed(.machine("Offline"))`; add an `outcome_unknown`
  close asserting `detail == ServerError.uncertainOutcome`, `machine == "Offline"`.
- Any test reading `curationError`, `saveError`, `pagingFailure`, `RowError.message` — compile-driven.

## Demo and verification

Make two existing snapshot scenes show the split, so the PNGs carry the proof:

- `sessionFailureSnapshots` (`OffscreenSnapshotHarnessTests.swift:771`): finish the feed with
  `RegistryQueryError("The Machine closed this Session’s feed.", machine: "transport: stream reset")`.
- `.shellCloseFailure` (`:420`): fail the close with `ServerError(code: "outcome_unknown", message: "transport: connection lost", …)`.

```bash
swift build --build-tests --package-path swift < /dev/null
swift test --skip-build --package-path swift --filter 'WorkDesktopTests|WorkShellDockTests|FailureTextTests|RepositoriesTests' < /dev/null
uv run python scripts/loopflow-dev.py screenshots --skip-build
```

(Run with `LF_*` unset.) Expected: tests pass; in `.lf/scratch/screenshots/`,
`session-failure-pane-*.png` shows the feed sentence in Atkinson with `transport: stream reset` in mono below,
and `shell-close-failure-pane-*.png` shows "It may have happened; refresh before retrying." in Atkinson above
mono `transport: connection lost`. Inspect both in Loopflow Dark, Loopflow Light, Terracotta.

Closing check: `grep -rn 'machine: .*tone: .failure' swift/LoopflowMac swift/Loopflow` lists only the sites in
`questions.md` plus the non-error callers above.

## Slices (one PR)

1. `WorkSessionDeckView` + `SessionTranscriptStore` + `WorkShellDock`, with their tests and the two snapshot
   scenes — the only sites with pinned tests and screenshots, so breakage shows first here.
2. `ScopedSettingsModel.RowError` and its two readers; `RepositorySettings`, `RepositoriesStore`.
3. `WorkDetailView`, `LandedDetail`, `MachineFileAccess`.
4. `SessionChatView.turnDiffFailure`.
5. Screenshots, inspect, closing grep.

Size: ~60 changed lines of product code, ~30 of tests. No release note or upgrade step.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed. Callouts keep their place and actions.
- **Hierarchy.** Title (`textStrong`, failure ink) > guidance (`meta`, secondary) > diagnostic (`mono`, secondary)
  > buttons. A callout with only a diagnostic looks exactly as it does now.
- **Surfaces and themes.** Reuses `InlineCallout` and `FailureText.inlineText` only. No new colour, surface, or
  primitive; no pills, bars, or nested cards.
- **Visual verification.** The two scenes above via `scripts/loopflow-dev.py screenshots`, inspected in
  Loopflow Dark, Loopflow Light, and Terracotta. The chat turn-diff line has no fixture scene; it reuses the
  `ProofOfWorkStrip` layout that is already rendered, and is not separately captured unless QA adds a scene.
