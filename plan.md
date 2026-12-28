# Adopt PageAway in Desktop Review and self-recover PageReader

Task `291851`. Follow-up to #2369 (Task `0e585e`, commit `606855d155`), which gave Mobile the calm away states and left Desktop on the old failure-red callout and `PageReader` dependent on caller-driven `attempt` bumps. Indivisible single PR (~70 lines of production Swift plus tests, docs, and snapshot coverage). Flow: `desktop`.

## Outcome & demo

When a Review page's Machine goes away on Loopflow Desktop, Desktop stops showing a failure-red **Page unavailable** callout with raw monospace transport errors and matches Mobile's calm states:

| State | Desktop shows |
| --- | --- |
| Page held, its Machine away | One line above the page: `<Name> is away; showing what was last read` + **Retry**, in `.stopped` tone. The `WKWebView` stays mounted and keeps its scroll position. |
| Page never loaded, Machine away | `Page unavailable` / `<Name> is away. This page opens when it reconnects.` + **Retry**. |
| Machine returns | `PageReader` re-reads automatically (even without a caller `attempt` bump) and clears the notice. |
| Live Machine, read fails | Unchanged: `Page unavailable` in failure tone with the server's verbatim error. |
| Unzoomed / narrow pane (`< 720 pt`) with a page open | The list-level `Review unavailable on …` banner hides while a page is open (matching Mobile's `!readingPage` gate) so only the page's single stopped-tone line appears. Wide panes (`≥ 720 pt`) keep the banner because `ReviewList` stays visible beside the page. |

**Headless acceptance check:**
```bash
scripts/test_desktop.sh --filter WorkCompanionTests
uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionChatTests
```
1. `PageReader` harness test renders HTML, flips `away` from `nil` → `.machine("Mini")` → `nil` **without incrementing `attempt`**, and verifies the held stopped-tone callout appears on disconnect, rendered HTML stays mounted, no `Page unavailable` appears, and the callout clears on return.
2. Real `WorkReviewView` test mounts on a two-Machine `WorkFixtureTransport` (live `.page` and `.retainedPage`), calls `transport.disconnect(machine)`, asserts `<Machine label> is away; showing what was last read` (with no `Page unavailable` and, at `< 720 pt`, no stacked `Review unavailable on …`), then restores the Machine to `.live` and asserts recovery.
3. Existing Mobile `SessionChatTests` pass unchanged.

**Interactive demo:** Dev build with two Machines. In **Companion → Review** (`⌥⌘5`), click a peer's compiled page in the list so the address names it (`.page`); a zoomed pane that only auto-shows the newest page is the known limit under `## Deferred findings` (d1). Stop `lf server` on the peer: on the fleet push, the page stays in place at its scroll position under one calm `<Peer> is away; showing what was last read` line with **Retry**. Start the peer again: the line disappears and the page refreshes with no click.

## Noun inventory

No new public types or wire shapes. Migration-only pieces: none.

| Noun | Status | Role / rationale |
| --- | --- | --- |
| `PageAway` (`swift/Loopflow/Views/PageReader.swift`) | `survives` | Canonical shared enum (`.link` Mobile-only, `.machine(String)` shared). Desktop constructs only `.machine(name)`; no new cases or flags. |
| `PageReader.Failure` (`.interrupted`, `.read(String)`) | `survives` | Separates away interruptions from live-Machine diagnostics so `display(_:failure:)` keeps verbatim errors for live failures and calm copy for away Machines. |
| `PageReader.Read` (private `Equatable` `{ attempt: Int; live: Bool }`) | `survives` | `.task(id:)` key in `PageReader.body` so every caller gets automatic re-reads on `away == nil` transitions and eliminates the stale-`away` error race. |
| `WorkReviewView.pageAway(_:)` | `survives` | Maps `store.isLive(machine)` and `store.machines[machine]?.label ?? "Another Machine"` to `PageAway?` for both Desktop `PageReader` call sites without leaking raw Machine IDs. |
| `WorkReviewView` unavailability banner (`Review unavailable on …`) | `survives` | One private `unavailableBanner` view, placed at the top level for the `!review.hasAnswer` / empty-list states and inside `columns` when `wide || !readingPage`. `readingPage` comes from the resolved `selected` (`review.selection(target, wide:)`), never from `target`: an ambiguous `.page` address resolves to `nil` and shows the list, so the banner must show too. |
| `ReviewContents.unavailableMachines` | `survives` | Machines with no `work.review` reply. `ReviewContents.load` asks only Machines that are live, so an away Machine lands here without any failed read: for an away Machine the banner and `PageAway` restate the same `stateReach.isLive` fact. Collapsing the two is d2. |
| Desktop-only away wording / `showsAway` flag / second `display` branch | `deleted` (never added) | Collapsed into existing `PageAway` and `PageReader.display(_:failure:)`. |

## Source of truth & affected surfaces

- **Canonical liveness & labels:**
  - Desktop: `WorkStore.machines` (`[String: MachineReport]`, `stateReach.isLive`, `label`). `MachineReport.merge(_:holding:)` retains `previous[machine]?.state` on `.unreachable`, so `store.projection.workspace($0.place)?.value` keeps the cached `Workspace` and `linkedOwner(workspace, path:)` keeps an explicitly selected `.page` mounted across peer disconnects.
  - Mobile: `TaskFeed.liveMachines` (`Set<String>`) and `feed.machines[machine]?.label ?? feed.ready.reports[machine]?.label`.
  - Shared presentation: `PageReader.display(_:failure:)` + `ReadingView`.
- **Affected consumers:**
  - `swift/Loopflow/Views/PageReader.swift` — key `.task(id:)` on `Read(attempt: attempt, live: away == nil)`.
  - `swift/LoopflowMac/Work/WorkReviewView.swift` — add `pageAway(_:)`, pass `away: pageAway(machine)` to `.retainedPage` (`detail`, line 124) and `away: pageAway(files.machine)` to `reader(...)` (line 186). Lift the banner into one private `unavailableBanner`; render it at the top level only in the `!review.hasAnswer` and empty-list branches, and inside `columns` (above the `HStack`) when `wide || !readingPage`, with `readingPage` derived from the resolved `selected`.
  - `swift/LoopflowiOS/MobileReviewView.swift` — unchanged consumer of `PageReader`; verified against `SessionChatTests`.
  - `swift/LoopflowTests/WorkFixtureTransport.swift` — add `guard isAvailable(machine) else { throw FixtureError.offline }` to `workReviewPage` (matching lines 388, 539, 709, 1058, 1090) so `disconnect(machine)` fails retained page reads honestly.
  - `swift/LoopflowTests/WorkCompanionTests.swift` — add self-recovery `PageReader` test and real `WorkReviewView` disconnect/reconnect tests.
  - `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift` — add Desktop Review-away snapshot coverage.
  - `docs/surfaces.md` — edited (Review outage bullet ~line 606 and `Keep reading through a reconnect` ~line 1194).
- **Sibling parity (Desktop vs Mobile):**
  - Desktop has no phone-style connection line, so it never builds `.link`; even if the local Machine's server restarts, `.machine(label)` gives a visible sentence rather than silence.
  - Desktop's fallback label is `"Another Machine"` (matching Mobile), never `store.machineName` (which falls back to the raw Machine ID).
  - Desktop keeps default `message: { $0.localizedDescription }` for live-Machine read diagnostics (Mobile passes `machineConnectionMessage`).
  - Both `WorkReviewView.reload()` and `MobileReviewView.reload()` continue bumping `pageAttempt` because `checkpoints.listed`, `connectionRetry`, and banner **Retry** need reloads independent of liveness. If a liveness change and `onChange(of: reach) { reload() }` execute in successive SwiftUI passes, `Task.checkCancellation()` cancels the first idempotent read cleanly.
- **Absent & error states:**
  - Unknown Machine (`store.machines[machine] == nil`): `isLive` is `false` → `.machine("Another Machine")`.
  - `html == nil` + `failure != nil` + `away != nil`: `StateView("Page unavailable", sentence: away.empty)` + **Retry**.
  - `html != nil` + `failure != nil` + `away == .machine(name)`: `InlineCallout("\(name) is away; showing what was last read", tone: .stopped)` + **Retry** above the mounted page.
  - `away == nil` + `failure == .read(msg)`: verbatim live diagnostic in failure tone.
  - `load()` succeeds while `away != nil`: updates `html` and clears `failure` (never shows a false away notice after an actual read succeeded).

## Boundaries & security

- **Security & privacy:** No auth, secrets, credentials, outbound requests, or untrusted-input parsing changes. `lf security-review` is not needed.
- **Recovery & latency:** Going away triggers one read expected to fail fast on an unreachable peer so the held callout appears on the state push; returning triggers one live read immediately on the state push. `PageReader`'s `watchFiles` subscription already reconnects across link drops via `ServerSubscription` (`swift/Loopflow/Services/ServerLink.swift`), so `.task { try? await watch?() }` stays untouched.
- **Known limits (reversibly out of scope; see `.lf/scratch/questions.md`):**
  - Cross-page links tapped on Desktop while away still navigate to the empty state (`PageAway.refusal` is Mobile-only for now).
  - Deep links or pages whose Machine has no cached `MachineReport` (`workspace == nil`) still hit `unavailable("This page is no longer available")` (Desktop has no `ReviewPageOwner`).
  - Wide mode with implicit `target == .review` re-evaluates `review.selection(.review, wide: true)` if a peer drops out of `review.pages` while another Machine answers; explicitly selected `.page` and `.retainedPage` targets stay mounted.

## What goes

- Nothing removed from `WorkReviewView.reload()`, `MobileReviewView.reload()`, or `PageReader`'s default `away: nil` initializer parameter.
- Zero new `LoopflowDesign` controls or tokens.
- Zero Desktop-only away strings outside `PageAway`.

## Passes

1. **Self-recovering `PageReader` (riskiest — shared with Mobile).**
   - In `swift/Loopflow/Views/PageReader.swift`, add private `struct Read: Equatable { let attempt: Int; let live: Bool }` and replace `.task(id: attempt)` with `.task(id: Read(attempt: attempt, live: away == nil))`.
   - In `swift/LoopflowTests/WorkCompanionTests.swift`, add a `PageReader` away/return test (without bumping `attempt`) verifying held callout, preserved rendered HTML, absent `Page unavailable`, and automatic recovery when `away` returns to `nil`, plus unloaded-away empty state recovering when `away` becomes `nil`.
   - Verify with `scripts/test_desktop.sh --filter WorkCompanionTests` and `uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionChatTests`.

2. **Desktop `WorkReviewView` adoption, narrow banner gating, and docs.**
   - In `swift/LoopflowMac/Work/WorkReviewView.swift`, add `pageAway(_:)`, pass `away:` at both `PageReader` call sites (`.retainedPage` and `reader(...)`), and render the single `unavailableBanner` inside `columns` only when `wide || !readingPage` (resolved `selected`, not `target`), keeping it at the top level for `!review.hasAnswer` and the empty-list state.
   - In `swift/LoopflowTests/WorkFixtureTransport.swift`, guard `isAvailable(machine)` in `workReviewPage`.
   - In `swift/LoopflowTests/WorkCompanionTests.swift`, mount `WorkReviewView` on a two-Machine fixture for both a live `.page` and a `.retainedPage`, disconnect the peer Machine, verify the stopped-tone held callout names the peer with no `Page unavailable` and no duplicate narrow list banner, then reconnect and verify the notice clears.
   - Keep `docs/surfaces.md` (already drafted under Review and `Keep reading through a reconnect`) aligned with the final copy.
   - Verify with `scripts/test_desktop.sh --filter WorkCompanionTests` and `uv run python scripts/check_swift_multiplatform_boundaries.py`.

3. **Snapshot coverage & visual verification.**
   - In `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift`, add Desktop Review-away captures covering held + away, never-loaded + away, and live read failure across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` at both wide (`≥ 720 pt`, zoomed) and narrow (`< 720 pt`, unzoomed) widths.
   - Run `uv run python scripts/loopflow-dev.py screenshots` and inspect every affected PNG directly before publishing — explicitly confirming `PageReader`'s leading `VStack` lets `TaskHTMLView` fill the pane cleanly with and without the away callout.

## Visual Intent

- **Chrome budget.** Adds zero header or pane chrome. Replaces a failure-red callout carrying a verbatim monospace row with one single-sentence stopped-tone callout in the same slot above the page (net height shrinks by the mono row), and removes the redundant failure-red `Review unavailable on …` banner above an open page in `< 720 pt` panes (the default unzoomed Desktop split).
- **Hierarchy.** The rendered Review page dominates. The away line is one `Typography.textStrong` sentence in secondary ink with a neutral **Retry**, reading below the pane header and above content, and absent whenever the Machine is live.
- **Surfaces and themes.** Composes strictly from existing `LoopflowDesign` primitives: `InlineCallout(tone: .stopped)`, `StateView`, and `ReadingView`. The page notice never uses red or green for an away Machine; on the page, failure red is only for a failed read from a live Machine. The list banner is the exception this Task leaves standing: in a zoomed pane (`≥ 720 pt`) an away Machine still gets the failure-red `Review unavailable on …` beside the list while the page shows the stopped-tone line (d2). Inspect that pairing in the wide held-away PNGs. Zero stripes, pills, or decorative dots across all 24 themes.
- **Visual verification.** Capture and directly inspect real PNGs via `uv run python scripts/loopflow-dev.py screenshots` for Desktop Review in held-away, unread-away, and live-read-failure states across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` at both `≥ 720 pt` and `< 720 pt` before publishing.

## Deferred findings

Concept review of the plan (before code), 2026-12-28. Nothing here blocks the passes above; each is for `ship-review`.

- **d1 — A zoomed pane's auto-shown page still vanishes (separate outcome, ~15 lines shared + tests).** `ReviewContents.load` asks only live Machines and `reviewPages` rebuilds the list from the replies, so when the Mini goes away and the laptop answers, the Mini's rows leave `review.pages`. An address that names the page (`.page`, `.retainedPage`) stays mounted and gets this Task's notice. A zoomed pane on `target == .review` shows `pages.first` (newest by `modifiedAt`, often the always-on Machine's) and swaps to another page or `Choose a page or landed Work` with no notice. Recommended: `ReviewContents.apply` keeps the previous rows of Machines listed in `unavailableMachines`, so the list and the auto-shown page hold exactly like the open page; a held row then opens this Task's `Page unavailable` / `<Name> is away…` state. Changes Mobile's list too, which is why it is not folded in here. Passed over: Desktop writing the auto-shown page into the address (changes Back history).
- **d2 — One fact, two notices in a zoomed pane (this Task if wanted, ~4 lines; else separate).** With a held page and an away peer at `≥ 720 pt`, the red banner and the stopped page line both say the same Machine is away. Recommended: the banner takes `tone: .stopped` when every Machine in `unavailableMachines` is not live, and stays failure-red when a live Machine failed to answer. Applies to Mobile's banner as well.
- **d3 — The away notice waits on a read sent to a Machine already known to be away (note).** `display` shows the held line only when `failure != nil`, so going away fires one read whose only job is to fail; if that read hangs on a transport timeout, the pane shows nothing until it returns (`questions.md` 5). Deriving the notice from `away` alone would delete `Failure.interrupted` and the probe, but would also claim "showing what was last read" over a page a read just refreshed, and would show `Another Machine is away` before the first fleet report. Kept as #2369 shipped it; revisit only if QA sees the hang.
- **d4 — Two owners re-read on a liveness change (note).** After pass 1, `PageReader`'s task key and `reload()`'s `pageAttempt += 1` both fire on a `reach` change; the second cancels the first. `reload()` stays undifferentiated because `checkpoints.listed`, `localMachineId` and banner **Retry** need the bump. Splitting it is not worth a line today.
