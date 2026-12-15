# Q7a · Keep Mobile replies through disconnect

## Outcome & demo

On iPhone, Undo leaves Work open even when Complete loses its reply. Leaving the terminal mid-send keeps a copy to inspect without opening a terminal. Returning to Waiting or Work shows the original question, winning choice, recorded party and source Machine, even after another stop appears. Sending A and typing B leaves B editable while A settles.

**Reproduced in concept review.** Compiled unchanged `CheckpointReply.swift` with synthetic types and closures in `.lf/scratch/review-checkpoint.swift`. An unknown write followed by a waiting read returned to ready. A second check skipped the read that would have supplied the winner. Throwing cancellation also returned to ready. Reproduce these transitions and the terminal and Chat findings in their fixtures before changing behavior.

## Shipping docs

- `docs/surfaces.md` covers checking the original answer, Undo across reconnect, recovering terminal and Chat text, and clearing local copies with Forget Machine.
- `docs/server.md` describes ordered Complete and Reopen delivery and checking the exact checkpoint after it leaves Waiting.

## Source of truth & affected surfaces

The phone owns intent and recoverable text. Chat works for interactive and headless Sessions. Opening the raw terminal is an explicit action for an interactive Session or shell. Keep the four delivery rules separate.

| Phone action | Evidence | On return |
| --- | --- | --- |
| Complete then Undo | Command answer orders delivery. A covering Work reading retires the preview. | Retry the same request within the paired feed. |
| Terminal Reply | The same attachment answered a later ordered heartbeat. | Inspect uncovered text locally. Never send it again automatically. |
| Checkpoint choice | Exact answer or terminal status for the saved stop. | Read the original stop. A live report governs choices only. |
| Chat send | Receipt for the saved request ID. | Preserve the next draft. Only an explicit Resend can retry an uncertain write. |

Use the paired Machine's `TaskFeed` for the deck, sheets and Session streams. Keep the existing per-Session Draft files. Share only `SessionTranscriptCache`'s protected file handling with separate terminal and checkpoint records under the same Machine directory. Separate file namespaces, encode opaque IDs safely and validate the stored key. The verified pairing scopes local files. A reporting Machine can be different. Give each record one owner. `TaskFeed.stop()` stops observation during backgrounding. Reserve invalidation for Forget and verified client replacement in `MachineConnectionView`. Invalidate before the replacement deck loads from disk, including callbacks from suspended streams. Save before dispatch and apply completions to the current record by identity. Missing starts empty. On a corrupt, locked, mismatched or unwritable file, warn, preserve available text and prevent a send that would lose recovery. Retry storage without overwriting unreadable data.

### Terminal Reply UI · mobile flow

- Replace the view drafts in `TaskWorkspaceView.swift` with `link.replies.draft(for:)` and `edit(_:for:)` bound to the resolved `link.address`. Remove the unconditional clear in `TerminalView.swift` and `@discardableResult` from `TerminalActions.reply`. Only successful admission consumes the draft in the model. Surface `warning` with `retryStorage()`. Keep editing on the original target across reconnect.
- Show `client.terminalReplies(for: task.id).uncertain` as full selectable text, original Session or Shell and Dismiss in that Work’s Chat including the empty state when closed, and in the disconnected terminal. No automatic paste, Return, attach, grid takeover or shell start. Invalidate the old client's terminal replies on verified replacement alongside pending changes, before loading the replacement deck. Test remount offline without a ticket or start and inspect rendered captures.

### 3. Checkpoint receipts

Build on 23635d / #2161, #2180 and 4186a8 / #2191. Desktop `WorkStore` keeps replies by Work. Mobile's `ReadyCheckpointView` owns one in view state and `SessionChatModel` owns a separate single reply. `TaskWorkspaceView.chatPanel` drops the no-Session branch when the live target disappears. The receipt view's task disappears too.

- Add WorkId to `WaitingStop.ID` alongside reporting Machine, step and generation. Keep `MobileReadyFeed` on `TaskFeed`. Its reports can be replaced. Keep one `CheckpointReply` per exact ID outside those reports. Share it through Waiting list/detail, no-Session Work and `SessionChatContainerView` → `SessionChatActions` → `ChatComposerView`. Pass Work receipts through even when the Session is missing or read-only. Avoid duplicate rows. Render a newer question independently of the old receipt.
- Use the existing Codable Checkpoint to save the pinned question, options, target and attempted value before dispatch. Restore in-flight as unconfirmed. Keep the protected record until the result can be shown. If settled offscreen, a relaunch before presentation must still be able to read the answer. Once presented, remove the settled disk record and keep the result dismissible in the feed.
- Validate the exact current live target and its options on tap, plus connection and Chat readiness where applicable. A cached report or pinned option list cannot authorize a write. Keep Desktop's offline Hold and Cancel behavior. Mobile sends only on a live tap. `run.answer` omits the generic key. SQLite checks generation and commits the winner with advancement.
- Separate the attempted choice from permission to answer. A possible dispatch followed by cancellation, loss or an unreadable answer stays unconfirmed. A definite first refusal reports why and reopens live choices. A read of `waiting` can precede commit. Preserve the attempt and Check status while allowing another explicit live choice. A refusal of that choice cannot settle the first attempt. Keep the existing Desktop behavior of offering choices again after a waiting read.
- Move automatic status checks out of the receipt view. On uncertainty, remount, foreground, reconnect, departure from a live report or Check status, read `checkpoint.get` for the saved Machine, Work, step and generation even if the Waiting list is empty. Use the existing 60 s read deadline. Coalesce per target. If the stop leaves while a read is in flight and that read returns waiting, honor the intervening trigger once. No polling or recovery writes. A stalled write has no read deadline, so a disconnect must allow readback even if the original callback has yet to return.
- Validate returned step and generation on both submit and readback. Accepted, already answered and recorded show the winning value, party (person or Session) and source Machine from the answer. Never infer which phone won. Stale or not found ends the receipt without a winner. A mismatched reply, failed read or cancelled check preserves uncertainty. A late waiting read or failure cannot erase a winner or recreate a dismissed record.

### 4. Chat drafts

`SessionTranscriptStream.steer` saves A first. On first rejection `removePending(restore:)` loses A if B exists. The container observes submission IDs, so a state-only change can also miss persistence.

- Until a held submission actually starts, preserve the existing unsent draft and cancellation behavior in `wakingPhoneKeepsHeldTextAsDraftUntilTheFirstLiveAnswer`. At dispatch save pending A separately from editable B. Remove the held exception in `SessionChatModel.send` that prepends rejected A to nonempty B. Include attachment-only B in the empty-composer check.
- On a definite first rejection restore A to an empty composer as today, with no pending retry. With a newer draft, keep A under its ID as failed until Dismiss, even when A and B have identical text. Add an optional failure marker to the local `PendingSessionSteer` and restore a generic sentence. Preserve the existing delivery fallback for old unconfirmed records. Show full selectable recovery text beyond the current two-line preview.
- Persist from the stream at completion, dismissal and suspend. Merge by request ID against the latest draft. A saved receipt removes only A even if its submission stays visible. Uncertain A retains body, delivery, Session, Work, paired Machine and key. Validate the saved route before explicit Resend. Refusing that retry leaves the first send uncertain. Machine previews stay read-only. Never infer receipt from transcript text.
- Work Chat uses the Work route for interactive and headless Sessions across harnesses. Ready previews address the reporting Machine. Starting Work, starting a shell and opening a terminal have separate creation or attachment contracts. Leave those alone. Q5a (c6f90a) owns atomic steer identity, forwarded delivery and Desktop recovery. Preserve its shared model changes. #2200 (68d7397299, outside this base) owns Simulator handoff waits and cleanup. Sync before implementation and keep new stream tests in `SessionTranscriptStreamTests`.

## Visual Intent

- **Chrome budget.** Reuse the Reply bar, receipt area and Undo Notice. Fold recovery into the existing stage. Add zero headers, toolbars or resting rows. Preserve the 72–76 pt resting shared composer and keep it hidden under the terminal.
- **Hierarchy.** Conversation or terminal dominates. Question and input outrank quiet metadata. Maintain aligned top edges. Show uncertainty only while actionable. Keep current options distinct from older receipts.
- **Surfaces and themes.** Reuse `CheckpointCard`, `CheckpointOptionButton`, `LoopflowButtonStyle`, `StateView`, `Typography` and palette tokens on one stage. Neutral healthy states across all 24 themes. No new badges or color cues.
- **Verification.** The current Run is on `code`. Use `.lf/flows/mobile.yaml` for UI implementation and QA on this Work once the current Run stops. Never start a concurrent Run. Inspect affected PNGs from `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots` plus disposable Simulator fixture captures in Loopflow Dark, Loopflow Light and Terracotta. Include long uncertain text, B beside failed A, an old winner beside a reopened stop and the quiet resting state.

## Boundaries & security

**Security and privacy.** Terminal replies can contain secrets. Include `lf security-review` before publishing for new local retention and server-provided IDs. Use atomic complete file protection and exclude the directory from backup before writing. No logs of text or IDs, shared defaults, telemetry, continuity export of recovery records, or new outbound data. Invalidate callbacks and cancel retries before `TaskFeed.forget` clears memory and deletes this pairing's protected files and tails. Surface deletion failure and allow retry. Changing address on the same verified Machine retains recovery. No Mobile or Tailscale auth, rental credentials, install or release changes.

## What goes

Remove view-owned terminal drafts, unconditional clearing, split reply writes, view-owned checkpoint state and automatic reads, and the lossy rejection branch. Replace single-model receipt tests with ownership and remount checks. Keep held-answer, stale-generation, revision, paste-mode and legacy draft fixtures. No wire, database, provider or tracker changes.

## Passes

1. Done in `67ca4df07`. Both drops reproduced Complete → Reopen → Complete on the base. Now Complete A retries as A before Reopen B and both readers finish open. All 19 `PendingChangesTests` and three disposable Simulator `TaskFeedTests` passed. Call `pendingChanges.invalidate()` on verified replacement as Forget does, never on background stop.
2. Controller and storage done in `9f1e609c3c`. Stalling the old writer showed a 12-byte paste and separate 6-byte Return. Now one 13-byte frame, recovery until an ordered heartbeat, no replay. Six TerminalRepliesTests, ticket expiry, heartbeat, legacy draft and four disposable Simulator checks passed. UI above remains on mobile.
3. Extend `MobileReadyTests` and the isolated `MobileReadyLiveTests.swift` fixture. Drop a committed reply, destroy the original owner, reopen, race a second answer and verify exact reads, one advancement and no stale write. Gate a waiting read across removal of the stop and return a winner on the next read. Exercise cancellation after dispatch. Mount all three phone surfaces, including missing Sessions and absent or cached reports. Check Desktop selection tests for the shared ID.
4. Gate `TranscriptPeer` replies while typing B. Test direct and initially held sends, acceptance, refusal, loss, explicit retry, relaunch and dismiss. Include identical text and a long first message. Verify isolation across Machines, unreadable files and Forget during every in-flight path. Run focused tests and inspect captures before one scoped PR. Stop at after-ship-review with auto off.

Use isolated fixtures only. Limit Swift and Xcode to two jobs. Unset LF_* for Xcode and regenerate with `xcodegen generate --spec swift/ios.yml`. For native tests use a disposable Simulator with `xcodebuild test -jobs 2` and focused `-only-testing` selectors. The current `scripts/test_ios.py` hardcodes four jobs. Follow the brief's Cargo limits for any fixture build. No installed app, live device, service changes or external sends. Record any remaining physical-device evidence gap for 591524.
