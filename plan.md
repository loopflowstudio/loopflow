# Link-return recovery lives in the models

Task `b8f8cf`. Follow-up from `9875c3` (PR #2355, ship-review f1, choice 1a). Indivisible change, one PR, ~15 product lines plus tests.

## Outcome & demo

**Settled direction (quoted from brief):**
> Move the remaining .connected link-return hooks (ready.checkPending() and feed.submissions.reconcile()) out of MobileDeckView.onChange and scenePhase into MobileReadyFeed and MobileSubmissions (~15 lines plus a link-change callback on PendingChanges) so recovery never depends on which view is mounted.

**User-visible outcome:** An unconfirmed checkpoint reply or an unsent New Work request recovers the moment the paired Machine answers again, regardless of which panel is mounted — including after a sub-frame `.connected → .blip → .connected` drop that SwiftUI's `.onChange` previously missed. Foregrounding the app still checks pending checkpoint replies without a view-layer guard. Nothing renders differently.

**Demo (Simulator), a regression walk:** Answer a Waiting checkpoint, drop the Mac's link mid-send so the receipt reads `"Reply unconfirmed"`, switch to the **Work** list (Waiting unmounted), and restore the link. Open **Waiting**: the receipt already reads `"Recorded answer"`. This walk also passes on `main`: `MobileDeckView` is the paired root (`MachineConnectionView.swift:80`) and stays mounted across panels. The check that tells old from new is the headless one below — back-to-back `linkLost(); linkReturned()` with no view.

**Headless acceptance check:**
```bash
# MobileReadyLiveTests extends MobileReadyTests and needs a built `lf` binary
# (pass LOOPFLOW_TEST_LF="$(which lf)" or build `cargo build -p loopflow --bin lf`).
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') LOOPFLOW_TEST_LF="$(which lf)" \
  sh -c 'cd swift && swift test --filter "PendingChangesTests|MobileReadyTests"' < /dev/null
uv run python scripts/test_ios.py \
  -only-testing:LoopflowiOSTests/MobileTaskCreationTests \
  -only-testing:LoopflowiOSTests/TaskFeedTests \
  -only-testing:LoopflowiOSTests/SessionChatTests/testWorkWithoutSessionChecksTheOriginalAnswerOfflineAndAfterReturn
rg -n "checkPending|reconcile|pendingChanges\.link" swift/LoopflowiOS/MobileDeckView.swift
```
Expected: all tests pass (including back-to-back `linkLost(); linkReturned()` in one turn with no view mounted), and `rg` matches only `MobileConnectionLine(link: feed.pendingChanges.link, asOf: asOf)`.

## Noun inventory

| Noun | Status | Rationale |
|---|---|---|
| `MobileDeckView.onChange(of: feed.pendingChanges.link)` | **deleted** | View-mounted recovery hook; missed sub-frame blips and coupled recovery to deck lifecycle. |
| `MobileDeckView.scenePhase` `if !followsReady { ready.checkPending() }` | **deleted** | Collapsed into `TaskFeed.start()`; `MobileDeckView` no longer inspects `followsReady` for recovery. |
| `PendingChanges.whenLinkReturns(_:)` | **survives** (new) | Single synchronous callback point on `.blip`/`.away` → `.connected` transitions; fires even when loss and return happen within one render pass. |
| `MobileReadyFeed` link-return registration | **survives** (new) | Calls `checkPending()` from `changes.whenLinkReturns` in designated `init`; model owns its own link-return recovery. |
| `MobileSubmissions` `changes: PendingChanges` init param | **survives** (new) | Not stored; registers `reconcile()` with `changes.whenLinkReturns` in `init` so saved requests recover without `MobileDeckView`. |
| `TaskFeed.start()` `ready.checkPending()` | **collapsed** | Replaces the view's `scenePhase` hook inside the model's existing foreground entry (alongside `submissions.reconcile()`). |
| `TaskFeed.init` `_ = submissions` | **deleted from the plan** (concept review) | `submissions` stays lazy. Every first access is followed by `start()`'s `submissions.reconcile()` (`TaskListView.swift:203`), so a link return before the listener registers loses nothing. |
| `MobileReadyFeed.checkPending()` | **survives** | Still public for visible-reply non-link retries (`MobileReadyView`, `TaskWorkspaceView`) and `TaskFeed.start()`. |
| `MobileReadyView` / `TaskWorkspaceView` `ready.checkPending()` hooks | **survives** | Triggered when a receipt becomes visible after a non-link read failure; outside link-return scope. |

Migration-only pieces: none. No wire, SQLite, or on-disk format changes.

## Source of truth & affected surfaces

**Canonical source of truth:** `PendingChanges` (`swift/Loopflow/Services/PendingChanges.swift`) is the single owner of control-link state (`link`, `linkGeneration`) and link-return transitions (`linkReturned()`). `RemoteMobileClient.connection()` reports control-link drops and reopenings to it via `reportControlLink(to:)`.

**Consumers & state transitions:**
- **`MobileReadyFeed`** (`swift/LoopflowMobile/MobileReadyFeed.swift`): already holds `changes: PendingChanges` (#2355). Registers `{ [weak self] in self?.checkPending() }` in its designated `init` before `retryStorage()`.
  - `checkStatus(_:)` is idempotent: skips entries already checking (`entry.check != nil`), not unconfirmed (`!entry.reply.needsReadback`), or while `changes.link != .connected`.
  - If `retryStorage()` fails (`warning != nil`), `entries` is empty so `checkPending()` is a safe no-op until storage recovers.
  - After `invalidate()`, `entries` is cleared so `checkPending()` is a no-op even if a shared `PendingChanges` outlives the feed (as in `MobileReadyLiveTests`).
- **`MobileSubmissions`** (`swift/LoopflowMobile/MobileSubmissions.swift`): gains `changes: PendingChanges` in `init(client:changes:notices:support:refreshTasks:)` (mirroring `MobileReadyFeed`'s `(client:changes:notices:)` order; not stored). Registers `{ [weak self] in self?.reconcile() }` before `store.load()`.
  - `reconcile()` guards `active && !pending.isEmpty`, deduplicates concurrent runs via `checking`/`recheck`, and skips `.refused` items and in-flight `sends[id]`.
  - If `store.load()` fails (`storageUnavailable == true`), `pending` is empty so `reconcile()` returns `nil`.
- **`TaskFeed`** (`swift/LoopflowiOS/TaskListView.swift`):
  - Passes `changes: pendingChanges` to `MobileSubmissions`.
  - `submissions` stays `lazy`; it registers its listener when first touched. `start()` reconciles after its restore `await`, so nothing is missed before then, and registration order between Ready and Submissions carries no meaning.
  - Calls `ready.checkPending()` in `start()` right after `client.reportControlLink(to: pendingChanges)`, unconditionally. When foregrounding while offline (`link != .connected`), `checkPending()` skips and `whenLinkReturns` runs once the control link opens; when foregrounding while already `.connected`, `checkPending()` retries any prior non-link failure immediately without waiting for `RemoteTaskObservation.restore` disk I/O.
- **`MobileDeckView`** (`swift/LoopflowiOS/MobileDeckView.swift`): drops `.onChange(of: feed.pendingChanges.link)` and `if !followsReady { ready.checkPending() }`. Keeps `setForeground`, `terminal.close()`, `followsReady` (for `ready.follow(client)`), and `MobileConnectionLine(link: feed.pendingChanges.link, asOf:)`.
- **Sibling surfaces (Desktop):**
  - `WorkStore` (`swift/LoopflowMac/Work/WorkStore.swift`) runs over local Unix socket (`LiveWorkTransport`) without a paired remote `PendingChanges` control link; unconfirmed checkpoint replies use explicit `readCheckpoint(_:notices:)` from `WorkCheckpointDock`. No change needed.
  - `WorkMemoryView` (`swift/LoopflowMac/Views/WorkMemoryView.swift`) is the only Desktop `PendingChanges` user; it registers no link-return callbacks and is unaffected.
- **Test callers checked:**
  - `MobileTaskCreationTests.swift` is the only other `MobileSubmissions.init` caller; its `submissions(_:)` helper passes a test `PendingChanges`.
  - `MobileTaskCreationTests.testCreationSheetAndRowsAcrossThemesAndLargeText` (`:333`) builds `TaskFeed` before saving its three fixture submissions and relies on `submissions` being lazy until `feed.start()`. It stays as written.
  - `SessionChatTests.testWorkWithoutSessionChecksTheOriginalAnswerOfflineAndAfterReturn` (`:1494–1497`) calls `feed.pendingChanges.linkReturned()` then synchronously taps `"Check status"`. Because `checkPending()` spawns an async `@MainActor Task`, `reply.isChecking` is still `false` synchronously on the next line, so the tap stays valid, idempotent (`entry.check != nil`), and continues covering the button action.

## Design details

### `swift/Loopflow/Services/PendingChanges.swift`
```swift
@ObservationIgnored private var returns: [@MainActor () -> Void] = []

/// `recover` runs each time the Machine answers again after a loss.
public func whenLinkReturns(_ recover: @escaping @MainActor () -> Void) {
    returns.append(recover)
}
```
- In `invalidate()`: append `returns.removeAll()`.
- In `linkReturned()`: keep the existing `guard link != .connected` (no new `invalidated` guard: `invalidate()` empties `returns`, the client drops its `linkObserver`, and both listeners are no-ops once their models are invalidated), clear away notices, advance `linkGeneration += 1`, set `link = .connected`, then run `for recover in returns { recover() }` last so listeners observe `link == .connected` and the new `linkGeneration`.
- No removal token: closures capture `[weak self]` and live for the pairing's lifetime until `invalidate()`.
- No `withObservationTracking`: it fires on `willSet`, requires re-arming + a `Task` hop, and misses sub-frame blips.

### `swift/LoopflowMobile/MobileReadyFeed.swift`
- In designated `init`, before `retryStorage()`:
  ```swift
  changes.whenLinkReturns { [weak self] in self?.checkPending() }
  ```

### `swift/LoopflowMobile/MobileSubmissions.swift`
- Add `changes: PendingChanges` parameter to `init` (not stored); before `store.load()`:
  ```swift
  changes.whenLinkReturns { [weak self] in self?.reconcile() }
  ```

### `swift/LoopflowiOS/TaskListView.swift` (`TaskFeed`)
- Pass `changes: pendingChanges` in `lazy var submissions`.
- In `start()`, call `ready.checkPending()` right after `client.reportControlLink(to: pendingChanges)`.

### `swift/LoopflowiOS/MobileDeckView.swift`
- Delete `.onChange(of: feed.pendingChanges.link) { ... }`.
- Delete `if !followsReady { ready.checkPending() }` from `.onChange(of: scenePhase, initial: true)`.

## Boundaries & security

- **Re-entrancy & concurrency:** `RemoteMobileClient.connection()` calls `linkObserver?.linkReturned()` inside its `opening` task right before returning the link; any read started from `whenLinkReturns` awaits that same `opening` task, so synchronous kickoff inside `linkReturned()` is safe. `for recover in returns` iterates an array value snapshot, so mutating `returns` (e.g. `invalidate()`) inside a callback cannot corrupt iteration.
- **Overlap cost:** Dropping `!followsReady` means foregrounding while Waiting is already followed can overlap `start()`'s `checkPending()` with `follow`'s first `apply`. `checkStatus` deduplicates concurrent tasks (`entry.check == nil`) and `apply` sets `recheck = true`, bounding overlap to at most one extra `checkpoint.get` per unconfirmed reply.
- **In-flight send limit:** A `MobileSubmissions` request whose `client.create` is still suspended on a dead socket when `linkReturned()` fires is skipped while `sends[id] != nil` (unchanged from today).
- **Listener cardinality:** Bounded to 2 closures per pairing (Ready, Submissions), released on `PendingChanges.invalidate()`.
- **Security and privacy:** No auth, secrets, outbound data, untrusted input, storage schema, or wire protocol changes. `lf security-review` is not needed.

## What goes

- `MobileDeckView.swift`: delete `.onChange(of: feed.pendingChanges.link)` block and `if !followsReady { ready.checkPending() }`.
- **Exclusions:** Keep `MobileReadyFeed.checkPending()` public; keep the visible-reply `checkPending()` hooks in `MobileReadyView.swift` (`:92, :172`) and `TaskWorkspaceView.swift` (`:481, :615`); keep `SessionChatTests.swift`'s `"Check status"` tap. No release note needed.

## Passes

Land together in one PR:

1. **Model-layer callback & listeners (`PendingChanges`, `MobileReadyFeed`, `MobileSubmissions`) + unit tests**
   - Add `PendingChanges.whenLinkReturns(_:)`, call in `linkReturned()`, clear in `invalidate()`.
   - `PendingChangesTests`: fires once per return from `.blip` and `.away` (in registration order, seeing `link == .connected`), not on repeated `linkReturned()`, not after `invalidate()`.
   - Register `MobileReadyFeed` on `changes.whenLinkReturns`.
   - `MobileReadyTests`: an unconfirmed reply whose initial read failed is read back after back-to-back `changes.linkLost(); changes.linkReturned()` in one turn — no `apply`, no `checkPending()`, no view.
   - Add `changes: PendingChanges` to `MobileSubmissions.init` and register `reconcile()`.
   - Update `MobileTaskCreationTests.submissions(_:)` helper and add a test: a request left `.waiting` after a lost send resolves from its receipt after back-to-back `changes.linkLost(); changes.linkReturned()` without calling `reconcile()`.
2. **`TaskFeed` wiring, `MobileDeckView` cleanup & iOS integration tests**
   - Wire `changes: pendingChanges` into `lazy var submissions`; add `ready.checkPending()` in `TaskFeed.start()`.
   - Remove both view hooks from `MobileDeckView.swift`.
   - `TaskFeedTests`: a restored unconfirmed reply on disk is read back by `feed.start()` with no `MobileDeckView` mounted.
   - Run full focused verification suite (`PendingChangesTests`, `MobileReadyTests`, `MobileReadyLiveTests`, `MobileTaskCreationTests`, `TaskFeedTests`, plus `SessionChatTests/testWorkWithoutSessionChecksTheOriginalAnswerOfflineAndAfterReturn`).

## Visual Intent

No pixel changes; `MobileDeckView` only drops two non-rendering lifecycle modifiers.

- **Chrome budget.** Unchanged. Nothing added, folded, or removed.
- **Hierarchy.** Unchanged.
- **Surfaces and themes.** No `LoopflowDesign` primitives or theme tokens touched.
- **Visual verification.** No affected PNGs. PR #2355's offline Waiting list, Waiting detail, and Chat captures (Loopflow Light, Loopflow Dark, Terracotta) remain the reference, guarded by `SessionChatTests/testOfflineWaitingListDetailAndChatAcrossThemes` in CI.

## Deferred findings

For `ship-review`. None blocks this work.

- **The link has no type of its own.** `PendingChanges` owns both the changes shown early and the link to the Machine. `MobileSubmissions` takes `changes: PendingChanges` only to hear the link return and never stores it. Splitting out a link type touches `RemoteMobileClient.reportControlLink`, `TaskFeed`, `MobileReadyFeed`, Desktop's `WorkMemoryView` and their tests (roughly 150 lines). Separate outcome.
- **Two names for one act.** `MobileReadyFeed.checkPending()` (public kick) and `MobileSubmissions.reconcile()` (public kick) do the same job, and `MobileSubmissions.checkPending()` is a private loop body with the first one's name. A rename is about ten call sites. Separate outcome.
- **Recovery after a read that failed while connected still depends on a view.** `MobileReadyView` (`:92, :172`) and `TaskWorkspaceView` (`:481, :615`) call `ready.checkPending()` when a receipt becomes visible. The brief scopes this work to link return; the receipt also offers `"Check status"`.
- **`TaskFeed.refresh()` reconciles submissions but does not check replies.** Pull-to-refresh on Work retries saved requests, not unconfirmed replies. One line if wanted.
- **`ready.checkPending()` sits at the top of `start()`, `submissions.reconcile()` at the end.** The top placement skips the disk-restore wait; moving `reconcile()` beside it would put both foreground retries in one place. Note only.
- **`link` starts `.connected` before any connection has opened,** so the first open is not a "return" and launch recovery needs the explicit calls in `start()`. An honest initial state would let one trigger serve both, but it changes what `acceptsChanges` and `isCurrent` mean at launch. Note only.

