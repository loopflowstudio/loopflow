# Link-return recovery lives in the models

Task b8f8cf. Follow-up to #2355 (ship-review f1, choice 1a). Indivisible change, one PR, ~40 product lines plus tests.

## Direction (quoted from the brief)

> Move the remaining .connected link-return hooks (ready.checkPending() and feed.submissions.reconcile()) out of MobileDeckView.onChange and scenePhase into MobileReadyFeed and MobileSubmissions (~15 lines plus a link-change callback on PendingChanges) so recovery never depends on which view is mounted.

## Observations at HEAD 036a6ef5a5

- `MobileDeckView` owns two recovery triggers:
  - `.onChange(of: feed.pendingChanges.link)` → on `.connected`: `ready.checkPending()` and `feed.submissions.reconcile()` (`MobileDeckView.swift:167`).
  - `.onChange(of: scenePhase, initial: true)` → on `.active`: `if !followsReady { ready.checkPending() }` (`:154`).
- `onChange` compares `link` between renders, so a loss and return inside one render pass (`.connected → .blip → .connected`) fires nothing. `linkGeneration` still advances, so Waiting goes stale and nothing reads the unconfirmed replies back until a view appears.
- `MobileReadyFeed` already holds `PendingChanges` (#2355). `MobileSubmissions` does not.
- `TaskFeed.submissions` is `lazy` because its refresh closure captures `self`. `TaskFeed.start()` already ends with `submissions.reconcile()` and is what the app calls on every foreground (`.task(id: scenePhase == .active)`).
- `MobileReadyFeed.checkStatus(entry)` is idempotent: it skips an entry already checking, not unconfirmed, or while the link is not `.connected`. When Waiting is followed, the first `apply` on a new link sets `recheck` on a check already in flight. So a `checkPending()` that overlaps `follow` costs at most one extra `checkpoint.get` per unconfirmed reply.
- `RemoteMobileClient.connection()` calls `linkReturned()` inside the opening task before it returns the link; a read started from the callback awaits that same `opening` task. Starting recovery synchronously from `linkReturned()` is safe.
- `MobileReadyView.swift:92,172` and `TaskWorkspaceView.swift:481,615` also call `ready.checkPending()` when a reply becomes visible. Those retry a read that failed for a reason other than the link when the person looks at it. They stay.

## What to build

`PendingChanges` tells its listeners when the Machine answers again. `MobileReadyFeed` and `MobileSubmissions` each listen for themselves. `TaskFeed.start()` covers foreground. `MobileDeckView` loses both hooks and no longer knows recovery exists.

Nothing renders differently. What changes for a person: an unconfirmed checkpoint reply or an unsent Work request recovers the moment the link returns, including after a blip shorter than a frame.

## Data structures and key functions

`swift/Loopflow/Services/PendingChanges.swift`

```swift
@ObservationIgnored private var returns: [@MainActor () -> Void] = []

/// `recover` runs each time the Machine answers again after a loss.
public func whenLinkReturns(_ recover: @escaping @MainActor () -> Void) { returns.append(recover) }
```

`linkReturned()` runs `returns` last, after `linkGeneration += 1; link = .connected`, so listeners see `link == .connected`. The existing `guard link != .connected` keeps a repeated report from firing them. `invalidate()` clears `returns`. No removal handle: listeners capture `[weak self]` and live exactly as long as the pairing.

`swift/LoopflowMobile/MobileReadyFeed.swift` — in the designated `init`, before `retryStorage()`:

```swift
changes.whenLinkReturns { [weak self] in self?.checkPending() }
```

`swift/LoopflowMobile/MobileSubmissions.swift` — `init` gains `changes: PendingChanges` (not stored) and registers:

```swift
changes.whenLinkReturns { [weak self] in self?.reconcile() }
```

`swift/LoopflowiOS/TaskListView.swift` (`TaskFeed`)

- `submissions` passes `changes: pendingChanges`. `init` ends with `_ = submissions` so saved requests listen from pairing on, not from first read.
- `start()` calls `ready.checkPending()` right after `client.reportControlLink(to:)`, unconditionally. This replaces the view's `!followsReady` test: the model can't know which panel is up, and the overlap costs one redundant read.

`swift/LoopflowiOS/MobileDeckView.swift`

- Delete the `.onChange(of: feed.pendingChanges.link)` block.
- Delete `if !followsReady { ready.checkPending() }` from the `scenePhase` handler. `setForeground` and `terminal.close()` stay.

## Constraints

- Listener order is registration order: Ready, then submissions (today's order).
- No `withObservationTracking` on `link` inside the models: it fires on willSet, needs re-arming and a Task hop, and would reintroduce the missed-blip gap.
- No wire, storage, or protocol change. No release note.

## Delete — do not maintain

- The two `MobileDeckView` hooks above. Nothing of them survives in the view.
- Any test that reaches link-return recovery only by mounting `MobileDeckView` and waiting for `onChange`: rewrite against the model.
- Keep `MobileReadyFeed.checkPending()` public: the visible-reply call sites still use it.

## Slices (riskiest first)

1. `PendingChanges.whenLinkReturns` + `PendingChangesTests`: fires once per return from `.blip` and from `.away`, not on a second `linkReturned()`, not after `invalidate()`.
2. `MobileReadyFeed` listens. `MobileReadyTests`: a reply left unconfirmed by a failed read is read back after `changes.linkLost(); changes.linkReturned()` with no `apply`, no `checkPending()`, no view. The two calls run back to back in one turn — the case `onChange` missed.
3. `MobileSubmissions` listens; `TaskFeed` wiring. `MobileTaskCreationTests`: a request left `.waiting` by a lost send resolves from its receipt after `linkLost(); linkReturned()` without calling `reconcile()`.
4. `TaskFeed.start()` checks pending replies; remove both view hooks. `TaskFeedTests`: a restored unconfirmed reply is read back by `start()` with no deck mounted.

## Verify

```bash
cd swift && swift test --filter 'PendingChangesTests|MobileReadyTests|MobileReadyLiveTests' < /dev/null
uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/MobileTaskCreationTests -only-testing:LoopflowiOSTests/TaskFeedTests
grep -n "checkPending\|reconcile\|pendingChanges.link" swift/LoopflowiOS/MobileDeckView.swift   # only the connectionLine read remains
```

Expected: all pass; the grep shows one line (`MobileConnectionLine(link: feed.pendingChanges.link …)`). `gate`/CI owns `SessionChatTests` and the rest of the iOS suite.

## Demo

On the Simulator build, answer a Waiting checkpoint, drop the Mac's link mid-send so the reply reads "Reply unconfirmed", switch to the Work list (Waiting not shown), restore the link. Open Waiting: the reply already reads "Recorded answer". Headless equivalent is slice 2's test.

## Visual Intent

No pixel changes; `MobileDeckView` only loses two non-rendering modifiers.

- **Chrome budget.** Unchanged. Nothing added, folded, or removed.
- **Hierarchy.** Unchanged.
- **Surfaces and themes.** No primitives touched.
- **Visual verification.** No affected PNG. #2355's offline Waiting, Waiting detail, and Chat captures (Light, Dark, Terracotta) remain the reference; `SessionChatTests/testOfflineWaitingListDetailAndChatAcrossThemes` in CI guards them.

## Placement

Wave `flow`, under LOO-1270, on the `mobile` flow (already so).
