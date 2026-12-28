# Open questions — b8225d

Assumptions taken headless; each is reversible.

1. **Owned by the registry, not a sibling singleton.** The brief says "beside `SessionTranscriptRegistry`". The plan puts `reviewQueues` *on* `SessionTranscriptRegistry` (Desktop) and `SessionChats` (Mobile) because each already constructs `SessionChatModel` and already carries directory/pairing isolation. A peer `ReviewQueues.shared` singleton would duplicate that isolation and require a second injection path.

2. **The in-progress note is shared too.** `ReviewComments.selection` and `.draft` sit on the queue, so line selection and half-typed note text mirror across windows, like a Chat draft. Keeping them per window would mean splitting them off `ReviewComments`; not planned.

3. **Queues are never evicted on Desktop.** They used to die with their window; now with the process (and on Mobile, on pairing `invalidate()`). Sent tints therefore outlive a closed window, matching `"Relaunching Desktop clears all tints"` in `docs/surfaces.md`. Pending marked-image PNGs are the only heavy contents and clear on send.

4. **Chat queue = the Session's Work (`key.task`).** Today a Chat pane uses the selected Work's queue. The plan binds `SessionChatModel.review` to `key.task` (`projection.work(for:)`). These agree for every selection that shows a Chat (`.work(id)`, `.session`, `.workspace`), and binding an unbound Session changes `key.task` from `nil` to `work.rawValue`, opening a new `SessionTranscriptStore` with that Work's queue.

5. **Steer text drafts stay per window.** Only Review notes are unified. Two windows can each hold a different Steer draft for the same Work (`WorkWindow.composers`) and whichever sends first drains the shared notes.

6. **Two WebViews on one review page (probed, guard deferred).** Reading `rust/loopflow-definitions/src/builtins/page/runtime.js` showed that peer WebViews converge without looping: `__lfDesktopApplyState` never calls `saveState()`, and `applyState` updates `syncedImageIds` so peer text edits preserve composites. A page also receives its own `sync` back, which can race keystrokes in `data-question` textareas. That race exists on `main` with one window, so concept-review moved the `lastState` guard to `## Deferred findings`; this Work keeps only the two-WebView convergence test.

7. **Test isolation by a required registry.** Several tests build `WorkSessionDeckStore(query: query)`, which defaulted to `SessionTranscriptRegistry.shared`. With queues on the registry those parallel tests would share Review notes. Concept-review replaced the planned `query:` parameter on `WorkStore.window` (test-only in production) with deleting the default: `transcripts:` is required and tests pass `store.transcripts`.

8. **Fixture isolation during compress.** A test that overrides the query should still open the window with that store’s registry. Keep fixture setup in the test target. Snapshot windows use their own deck, and each simulated Mobile relaunch creates fresh SessionChats over the fixture cache.
