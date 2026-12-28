# Open questions — b8f8cf

Assumptions taken headless; each is reversible in a few lines.

1. **Foreground check lives in `TaskFeed.start()`, not in `MobileReadyFeed`.** The brief names `scenePhase`, and `MobileReadyFeed` has no lifecycle of its own besides `follow` (which only runs while Waiting is shown). `TaskFeed.start()` is the model's foreground entry and already reconciles submissions. Calling `ready.checkPending()` right after `client.reportControlLink(to: pendingChanges)` starts readback immediately when `.connected` and skips cleanly when offline (leaving `whenLinkReturns` to run once the link opens). Alternative: drop the foreground check and rely only on link return + visible-reply call sites; rejected because a read that failed for a non-link reason while connected would wait until the person opens the reply.

2. **The `!followsReady` guard is dropped.** Cost: at most one extra `checkpoint.get` per unconfirmed reply when foregrounding onto Waiting (deduplicated by `entry.check` and bounded by one `recheck`). If that extra read ever matters, skip inside `MobileReadyFeed` while `active != nil` rather than putting view state back into `MobileDeckView`.

3. **Each model registers itself, versus one registration in `TaskFeed.init`.** Chosen per-model registration (`MobileReadyFeed` and `MobileSubmissions` each call `changes.whenLinkReturns`) because the brief names it and because `MobileReadyTests` and `MobileTaskCreationTests` exercise both models directly without `TaskFeed`.

4. **`submissions` stays lazy (concept review reversed the eager `_ = submissions`).** Every first access is followed by `start()`'s `submissions.reconcile()`, so a link return before the listener registers loses nothing. `MobileTaskCreationTests` setup order stays as written. Also dropped: the `invalidated` guards on `whenLinkReturns` and `linkReturned`; `invalidate()` empties the listener list instead.

5. **Visible-reply `checkPending()` calls** in `MobileReadyView` (`:92, :172`) and `TaskWorkspaceView` (`:481, :615`) stay: they retry non-link read failures when a receipt appears and are outside this brief.

6. **`SessionChatTests.testWorkWithoutSessionChecksTheOriginalAnswerOfflineAndAfterReturn` keeps its `"Check status"` tap.** It runs synchronously right after `linkReturned()`, before the spawned readback `Task` sets `isChecking = true`, so it remains idempotent and continues to cover the `"Check status"` button tap.

7. **Recovery test scope.** Both loss states take the same recovery path in PendingChanges.linkReturned(). Exercise two immediate returns in the callback test and leave the ten-second transition to SessionChatTests.testControlLinkDropHasOneSentenceAcrossTheDeckAndRetryRestoresChat. Check New Work recovery in the existing restart scenario, where the original request ID has to survive storage too.
