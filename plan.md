# Desktop Review names an away Machine calmly; PageReader re-reads on its own

Task 291851. Follow-up to #2369 (Task 0e585e), which gave Mobile the away
states and left Desktop on the old ones. Indivisible change, one PR, about 60
lines plus tests. Flow: `desktop`.

## What to build

Today on Desktop, a Review page whose Machine is away fails its re-read and
shows **Page unavailable** in failure red with the transport error in the
mono Machine slot, above the page it is still showing. A page that never
loaded shows the same raw error as an empty state.

After this change Desktop shows what Mobile shows:

| State | Desktop shows |
| --- | --- |
| Page held, its Machine away | One line above the page: `Mini is away; showing what was last read` + **Retry**, in the stopped tone. The page stays mounted and keeps its scroll. |
| Page never loaded, Machine away | `Page unavailable` / `Mini is away. This page opens when it reconnects.` + **Retry**. |
| Machine returns | The page re-reads without a click and the notice goes. |
| Live Machine, read fails | Unchanged: `Page unavailable` with the server's reason. That is a real diagnostic. |

`PageReader` also stops depending on its caller to notice the Machine came
back. It re-reads when `away` crosses between nil and non-nil, as well as on
`attempt`.

## Demo

Dev build, two Machines, a compiled page from the peer open in
**Companion → Review** (⌥⌘5). Stop `lf server` on the peer. Within the state
push the red mono callout that used to appear is instead one grey line naming
the peer; scroll position holds. Start the peer again: the line disappears and
the page is current, no click.

## Data structures

No new types. `PageAway` (shared, `swift/Loopflow/Views/PageReader.swift`)
gains nothing; Desktop only ever builds `.machine(name)`.

`.link` stays Mobile-only. It means "the phone's own link is down and the
connection line already says so". Desktop has no connection line, so a held
page with a silent `.link` would say nothing at all. Desktop reads through
the local server and keeps cached `MachineReport`s with labels, so it can
always name the Machine.

## Key functions

`WorkReviewView` (`swift/LoopflowMac/Work/WorkReviewView.swift`):

```swift
private func pageAway(_ machine: String) -> PageAway? {
    store.isLive(machine) ? nil : .machine(store.machines[machine]?.label ?? "Another Machine")
}
```

Pass `away: pageAway(machine)` at both `PageReader` call sites (`.retainedPage`
in `detail`, and `reader(_:workspace:…)`, using `files.machine`). The fallback
is `"Another Machine"`, not `store.machineName`, which falls back to the raw
Machine id.

`PageReader.body`:

```swift
.task(id: Read(attempt: attempt, live: away == nil)) { … }   // private Hashable pair
```

Consequences of keying on liveness, all wanted:

- Machine returns: one re-read, for every caller.
- Machine goes away: one re-read that fails into `.interrupted`, so the held
  callout appears on the state push instead of waiting for some other reload.
- The task body's `away == nil ? .read(…) : .interrupted` now always sees the
  `away` it was started under. Before, a read started while away and failing
  after return recorded `.interrupted` against a live Machine and showed
  nothing.
- A caller that bumps `attempt` in the same update as the liveness change
  (both Review views do) still gets one task restart, since the id changes
  once.

## Constraints

- Compose from existing controls only: `InlineCallout(tone: .stopped)`,
  `StateView`, `ReadingView`. Nothing new in `LoopflowDesign`.
- Copy is fixed by #2369 and lives on `PageAway` / `PageReader.display`. No new
  sentences on Desktop.
- The `Review unavailable on …` banner above the Desktop columns stays. At
  ≥720 pt the list is on screen beside the page and the banner is about the
  list. See questions.md Q1 for the narrow layout.
- Link taps on Desktop while away are unchanged (Mobile's `refusal` is not
  adopted here). See questions.md Q2.

## Delete — do not maintain

- Nothing is removed from `WorkReviewView.reload()` or
  `MobileReviewView.reload()`: both still bump `pageAttempt` because
  `checkpoints.listed`, `connectionRetry` and the banner's **Retry** need the
  page re-read for reasons other than liveness. Do not add a comment or guard
  explaining the overlap.
- No Desktop-only away wording, no `showsAway` flag, no second code path in
  `PageReader.display`. If Desktop needs a different sentence later it goes on
  `PageAway`.

Must survive: `PageReader`'s default `away: nil` (the `WorkCompanionTests`
harness and any future plain caller), and the live-Machine diagnostic path.

## Verify

Headless, one at a time:

```bash
cd swift && swift test --filter WorkCompanionTests      # Desktop
cd swift && swift test --filter SessionChatTests        # shared reader + Mobile
```

(Use whatever `scripts/test.py --list` names for these suites if the filters
differ.)

New and changed tests:

1. `WorkCompanionTests`: extend the `pageRefreshKeepsRenderedHTML` harness with
   an `away` state. Render, fail the read and set `away = .machine("Mini")`
   with **no** `attempt` bump: expect `Mini is away; showing what was last
   read`, `Rendered review` still present, and no `Page unavailable`. Clear
   the outage and set `away = nil`, again without touching `attempt`: expect
   the callout gone and the page present. This test fails on main at the
   first expectation (nothing re-reads).
2. `WorkCompanionTests`, through the real view: mount `WorkReviewView` on a
   fixture page, `transport.disconnect(machine)`, expect the Machine's label
   in the held line and no `Page unavailable`. This is the test that breaks
   if a call site loses `away:`.
3. `SessionChatTests.testReviewReadFailureOnlyShowsDiagnosticsFromALiveMachine`
   stays green unchanged (it exercises `display`, which does not change).

## Slices

1. `PageReader` task id (riskiest: shared with Mobile) + harness test 1.
2. `WorkReviewView.pageAway` at both call sites + test 2.
3. `docs/surfaces.md`: the Desktop outage paragraph gains the sentence Mobile's
   already has (held page names the Machine and offers **Retry**; an unread
   page opens when the Machine returns).
4. Screenshots, then publish.

## Visual Intent

- **Chrome budget.** Adds no header or pane chrome. Replaces one failure-red
  callout carrying a mono error line with one single-sentence stopped-tone
  callout in the same slot above the page; net height goes down by the mono
  row.
- **Hierarchy.** The rendered page dominates. The away line is one
  `Typography.textStrong` sentence in secondary ink with a neutral **Retry**;
  it reads below the pane header and above content, and is absent when the
  Machine is live.
- **Surfaces and themes.** `InlineCallout(tone: .stopped)`, `StateView`,
  `ReadingView` only. No red or green for an away Machine; red stays for a
  failed read from a live one. No stripes, pills or dots.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots`
  with a Review page in three states (held + away, never loaded + away, live
  read failure) in `Loopflow Dark`, `Loopflow Light` and `Terracotta`, at
  ≥720 pt and <720 pt. Add the states to the screenshot set if it has no
  Review-away entry. Inspect each PNG before publishing; #2369 never rendered
  the Desktop layout after `PageReader` gained its leading `VStack`, so check
  that the page still fills the pane.

## Observations

- Desktop's `.onChange(of: reach) { reload() }` already bumps `pageAttempt`, so
  Desktop would recover today even without the key change. The key change is
  for callers that do not (the test harness, future adopters) and for the
  stale-`away` capture above.
- `InlineCallout`'s `machine:` slot is where the mono text comes from;
  `ReadingView` passes the failure string into it. `PageReader.display`
  already routes around it whenever `away` is set.
