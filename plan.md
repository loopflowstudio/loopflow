# 3ff70f — Machine errors travel in `machine:`

## Problem (observed)

`InlineCallout` has three text lines: a human `sentence`, an optional human `detail`
(meta font), and optional verbatim `machine` bytes (mono, selectable). DESIGN.md:163
defines that anatomy. Four callouts break it:

| Site | Today | Source of the string |
|---|---|---|
| `LoopflowMac/Work/WorkSessionDeckView.swift:172-175` | sentence = `"Session \(id) unavailable · \(error)"` | `errors[address]` — either `error.localizedDescription` (line 384) or the human sentence `"Session feed closed."` (line 381) |
| `Loopflow/Views/LandedDetail.swift:115` | `detail: failure` | `PrBody.unavailable(reason)` (Rust `observe_landed_pr_by_url` error, `ops/work.rs:124`) or `readError = error.localizedDescription` |
| `Loopflow/Views/LandedDetail.swift:214` | `detail: failure` | `error.localizedDescription` (line 245) |
| `LoopflowMac/Work/WorkShellDock.swift:178` | `detail: error` | `Close.failed(error.localizedDescription)` (line 78) |

All four strings are machine output (RPC/gh/transport errors), except the
`"Session feed closed."` case, which is ours.

## What to build — one indivisible change, one PR

### 1. Session notices become a type (the only structural part)

The notice crosses two views (`WorkSessionDeckView` canvas → `WorkDetailView.brief`
and the deck's pane list, `sessionNotices: [String]` at WorkSessionDeckView.swift:218,
:418 and WorkDetailView.swift:12). A `String` can't carry sentence + machine, so:

```swift
// LoopflowMac/Work/WorkSessionDeckView.swift (internal, beside the deck)
struct SessionNotice: Hashable {
    let sentence: String
    let machine: String?
}
```

- Replace `@State errors: [Address: String]` with `@State notices: [Address: SessionNotice]`,
  built where the failure is known (`read(_:)`):
  - stream ends: `SessionNotice(sentence: "Session \(address.id) feed closed", machine: nil)`
  - stream throws: `SessionNotice(sentence: "Session \(address.id) unavailable", machine: error.localizedDescription)`
- `sessionNotices` = `candidates.compactMap { notices[$0] }` behind the existing
  `hasWakeableSession` guard; `onChange(of: candidates)` filters `notices` like it filtered `errors`.
- `[String]` → `[SessionNotice]` at the three parameter sites; both `ForEach` render
  `InlineCallout(notice.sentence, machine: notice.machine, tone: .neutral)` with `id: \.self`.
- Tone stays `.neutral` (#2411 chose it; this Task is anatomy, not tone).

No wrapper beyond this struct; no new view.

### 2. Three one-word moves (`detail:` → `machine:`)

- `LandedDetail.swift:115` `InlineCallout("PR summary unavailable", machine: failure, tone: .failure)`
- `LandedDetail.swift:214` `InlineCallout("Could not confirm creation", machine: failure, tone: .failure)`
- `WorkShellDock.swift:178` `InlineCallout("Could not confirm shell closure", machine: error, tone: .failure)`

Sentences are already concise and human; keep them word for word.

### 3. `detail` stays

Grep (2026-12-29) shows nine other `detail:` callers carrying human text (ThemeEditor,
ScopedSettings, ReviewList, MissingCheckoutCallout, …), so the parameter keeps its job.
`ThemeEditor.swift:75` passes `$0` (a theme problem): check while there; if it is a parser
error string, move it to `machine:` too, otherwise leave it.

## Visual Intent

- **Hierarchy:** sentence (textStrong, tone ink) stays the read; machine bytes drop to mono secondary beneath.
- **Density:** unchanged line count except session notices gain a second (mono) line.
- **Tone:** unchanged per site (`.neutral` session notices, `.failure` the other three).
- **Controls:** only existing `InlineCallout` + `LoopflowButtonStyle` actions; nothing new from outside `LoopflowDesign`.

## Demo

Desktop Dev build: open a landed Work whose PR body fetch fails (fixture
`contract_work_review_pr.json` entry 2, reason `Offline`). The callout reads
**PR summary unavailable** in failure ink, with `Offline` beneath in mono, selectable.
Same anatomy for a session whose feed errors in the deck.

## Verify

- Existing `LoopflowTests/WorkReviewTests.swift:~1212` already waits for AX `"Offline"`
  (the PR-body reason) and `"Could not confirm creation"`; it must still pass with the
  reason rendered as `machine:`. Run that suite focused:
  `uv run python scripts/test.py --list` to find the Swift suite name, then run only it.
- Build LoopflowMac (`WorkSessionDeckView`/`WorkDetailView` signature change compiles or it doesn't).
- Screenshots: `uv run python scripts/loopflow-dev.py screenshots`; inspect the landed-Work
  review and a deck with a session notice if a scene covers it. If no scene shows a session
  notice, add a `DesignCatalogView` frame for `InlineCallout(sentence, machine:, tone: .neutral)`
  rather than wiring a fake failing feed.

## Delete — do not maintain

- `errors: [Address: String]` state and the `"Session … unavailable · \(error)"` interpolation.
- `"Session feed closed."` as an error string masquerading as machine text.

## Slices

1. Session notice type + both renderers (riskiest: signature ripple through the deck).
2. Three `detail:` → `machine:` moves.
3. Screenshots; focused tests.
