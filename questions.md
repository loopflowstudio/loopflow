# Open questions — b8f8cf

Assumptions taken headless; each is reversible in a few lines.

1. **Foreground check lives in `TaskFeed.start()`, not in `MobileReadyFeed`.** The brief names `scenePhase` but `MobileReadyFeed` has no lifecycle of its own besides `follow`, which only runs while Waiting is shown. `start()` is the model's foreground entry and already reconciles submissions. Alternative: drop the foreground check entirely and rely on link return plus the visible-reply call sites; rejected for now because a read that failed for a non-link reason would then wait until the person opens the reply.

2. **The `!followsReady` guard is dropped.** Cost: one redundant `checkpoint.get` per unconfirmed reply on a foreground where Waiting is already followed. If that read turns out to matter, the fix is in `MobileReadyFeed` (skip while `active != nil`), not back in the view.

3. **Each model registers itself, versus one registration in `TaskFeed.init`.** One closure in `TaskFeed` calling both would be ~4 lines, need no `changes:` parameter on `MobileSubmissions`, and no `_ = submissions`. Chosen the per-model form because the brief names it and because `MobileReadyTests` / `MobileTaskCreationTests` build the models without a `TaskFeed`, so recovery is testable where it lives.

4. **`_ = submissions` in `TaskFeed.init`** moves the saved-request disk load from `start()` to pairing (both on the main actor, moments apart). Making `submissions` a `let` would need the refresh closure to stop capturing `self`; out of scope.

5. **Visible-reply `checkPending()` calls** in `MobileReadyView` and `TaskWorkspaceView` are left alone. They are view-triggered recovery too, but for a different cause (non-link read failure) and outside this brief.
