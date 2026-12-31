# Open questions — c3c5ce

Assumptions taken headless during design. Each is reversible; the alternative is named.

1. **Sixteen posters, not six.** The brief names six files. Ten more sites flatten an error the same way (`LoopflowApp`, `RepositoriesStore`, `WorkWindow` ×3, `ScopedSettings`, `ScopedSettingsModel`, `MobileSubmissions` ×2, `MobileDeckView`). Assumed all move in this PR as the last slice, guarded by a `DesignDisciplineTests` rule, so "remaining" ends at zero. Alternative: stop at the six and file the rest.

2. **Local unconfirmed sentences carry no inspect step.** `UnconfirmedWrite` says the local fact (`Loopflow stopped retrying after a day.`) and does not repeat Rust's `Inspect the affected work before retrying.` A Swift copy would drift from the Rust constant, and each of these surfaces rereads on its own. Cost: a Desktop one-minute timeout Notice ends without a next step while a Machine-returned one has it. Alternative: author the step in Swift, or carry the constant on the wire at connect.

3. **Three Swift-built `outcome_unknown` errors, not two.** `LiveWorkTransport.answer:324` is included. It changes behaviour beyond wording: `PendingChanges.deliver` stops calling `linkReturned()` for it, and `WorkStore.setAttended` must switch to `leavesWriteUnconfirmed` in the same commit.

4. **`lead` is required on `Notice(_:failure:)`.** Every failure Notice names what failed; the proposed leads are new copy for sixteen sites and deserve a read. Alternative: an optional lead that falls back to the failure's sentence.

5. **Unconfirmed attend wording.** Proposed `"Attend Release checklist may not have gone through."`. `WorkStore` keeps its action-name leads (`Attend`, `Undo Complete`) rather than adopting `PendingChanges`' subject/verb pair. Alternative: route triage through one shared subject/verb helper.

6. **A cancelled write's lone lead gains a period** (`Note may not have been saved.`) because the join now reads the lead's punctuation. Alternative: keep a separate join in `PendingChanges`.

7. **iPhone hold covers diagnostic Notices only**, matching Desktop hover. An action Notice (`Completed X · Reopen`) still expires under a resting finger. Alternative: hold any event Notice on touch.

8. **Touch mechanism is unproven.** `simultaneousGesture(DragGesture(minimumDistance: 0))` may fight the Copy long-press; the fallback is a non-cancelling `UIGestureRecognizerRepresentable`. After the finger lifts, the system Copy menu has six seconds before the Notice goes.

9. **Flow placement.** The Run is on `desktop`; the iPhone capture needs a Simulator (`scripts/test_ios.py --screenshots`). Assumed that runs inside this Run's QA. Alternative: move the Task to the `mobile` flow.

10. **`CheckpointReply.checkStatus` on iPhone** shows a `URLError` as a mono diagnostic under "Reply status couldn’t be read" because the shared class has no `describe:` hook like `PendingChanges`. Left as is.
