# Open questions — c3c5ce

Assumptions taken headless during design and kickoff. Each is reversible; the alternative is named.

1. **Sixteen posters, not six.** The brief names six files. Ten more sites flatten an error the same way (`LoopflowApp`, `RepositoriesStore`, `WorkWindow` ×3, `ScopedSettings`, `ScopedSettingsModel`, `MobileSubmissions` ×2, `MobileDeckView`). All move in this PR, guarded by `DesignDisciplineTests`, so "remaining" ends at zero. Alternative: stop at the six and file the rest.

2. **Local unconfirmed sentences carry no inspect step.** `UnconfirmedWrite` says the local fact (`Loopflow stopped retrying after a day.`) and does not repeat Rust's `Inspect the affected work before retrying.` A Swift copy would drift from the Rust constant, and each of these surfaces rereads on its own. Cost: a Desktop one-minute timeout Notice ends without a next step while a Machine-returned one has it. Alternative: author the step in Swift, or carry the constant on the wire at connect.

3. **Three Swift-built `outcome_unknown` errors, not two.** `LiveWorkTransport.answer:324` is included, and `WorkStore.setAttended` switches to `leavesWriteUnconfirmed` in the same pass. Corrected in concept review: no `linkReturned()` behaviour changes. `PendingChanges.deliver:175` throws outside its `do`, and `LiveWorkTransport` does not feed `PendingChanges` (Desktop's only one, in `WorkMemoryView`, sends through `RegistryQuery.change`).

4. **`lead` is required on `Notice(_:failure:)`.** Every failure Notice names what failed; the leads are new copy for sixteen sites and deserve a read (with `LoopflowApp:254` as `"Repository couldn’t be opened"` and `WorkWindow:445` as `"File couldn’t be shown"` alongside `:383`). Alternative: an optional lead that falls back to the failure's sentence.

5. **Desktop triage and attend adopt the subject/verb sentence** (concept review; reverses the earlier action-name lead). `Notice.write(title, verb, unconfirmed:failure:)` owns `Release checklist couldn't be completed` / `Release checklist may not have been completed.` for `PendingChanges` and `WorkStore` alike. Reason: `Complete Release checklist` alone over a mono diagnostic does not say anything failed, and iPhone already words the same write the other way. `setAttended(failureAction:)` goes; a failed Undo Unattend reads `Release checklist couldn't be attended`. Alternative: keep action-name leads (`Complete Release checklist may not have gone through.`).

6. **A cancelled write's lone lead gains a period** (`Note may not have been saved.`) because `PendingChanges.make` now shares `Notice(_:failure:)` / `led(by:)` punctuation. Alternative: keep a separate join in `PendingChanges`.

7. **iPhone hold covers diagnostic Notices only**, matching Desktop hover. An action Notice (`Completed X · Reopen`) still expires under a resting finger. Alternative: hold any event Notice on touch.

8. **Touch-hold mechanism settled on `UIGestureRecognizerRepresentable` in `NoticePresentation.swift`.** `DragGesture(minimumDistance: 0)` risks dropping `onEnded` on iOS when a system gesture (like the Copy menu) cancels touches, leaving `held = true`. A non-cancelling simultaneous `UILongPressGestureRecognizer` (`minimumPressDuration = 0`) matches `ChatComposerInputIOS.swift`'s `TranscriptSelectionPress`, guarantees `.ended`/`.cancelled`/`.failed` release, and keeps `import UIKit` inside whole-file-gated `NoticePresentation.swift` so `scripts/check_swift_multiplatform_boundaries.py` passes. After the finger lifts, the system Copy menu has six seconds before the Notice expires.

9. **Flow placement.** The Run is on `desktop`; the iPhone capture runs via `uv run python scripts/test_ios.py --screenshots` inside this Run. Alternative: move the Task to the `mobile` flow.

10. **`CheckpointReply.checkStatus` on iPhone** shows a `URLError` as a mono diagnostic under `"Reply status couldn’t be read"` because the shared class has no `describe:` hook like `PendingChanges`. Left as is; `MobileDeckView:325` (`openDeepLink` in `LoopflowiOS`) does pass `machineConnectionMessage(error)`.

11. **`MobileSubmissions` persisted refusal text stays `String`.** Lines 215 and 258 (local store write/delete errors) move to `Notice(_:failure:)`, while persisted `PendingCreation.State.refused(String)` / `.unconfirmed(String)` keeps its existing on-disk string representation.

12. **An unfamiliar Machine error code is unconfirmed everywhere** (concept review). `leavesWriteUnconfirmed` is the complement of `isDefiniteRefusal` for a `ServerError`, so `PendingChanges.make` and `WorkStore.setAttended` stop rolling such a write back as refused and reread instead, matching the steer composer and `CheckpointReply.submit`. Alternative: `UnconfirmedWrite || mayHaveHappened`, which keeps an unfamiliar code refused in those two places only.

13. **`MobileSubmissions` leads lose their period** (`Saved request couldn’t be removed`, `Refusal couldn’t be saved`) so every definite-failure lead joins its sentence the same way. Alternative: keep the sentence-form leads.

14. The sidebar assembles mixed drop confirmations before calling Notice(text). Preserve the last successful Open action, give the failed item a lead, and keep app-authored WorkDrop and file-open guidance as structured sentences.
15. PendingChanges.describe returns FailureText directly. Its only custom caller can pass machineConnectionMessage without flattening and rebuilding the result. The default now keeps unstructured file errors as diagnostics.

16. During compress, keep posting each successful sidebar drop immediately. Return its confirmation directly from staging so a mixed batch carries that drop’s Open action without reading the window’s current event. Keep cancellation handling specific to PendingChanges.
