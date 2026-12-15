# Q7a · Keep Mobile replies through disconnect

## Outcome & demo

On iPhone, Undo leaves Work open even when Complete loses its reply. Leaving the terminal mid-send keeps a copy to inspect. Returning to Waiting or Work shows who answered the original question, even after another stop appears. Sending A and typing B leaves B editable while A settles.

First headless check from the repo root, after adding the test in pass 1

```sh
swift test --package-path swift --jobs 2 --filter PendingChangesTests/completeThenUndo
```

Hold Complete, tap Undo, drop the connection, then reconnect. Exercise loss both before execution and after saving Complete. The row reappears immediately. Observe Complete with key A, its retry with A, then Reopen with B, once. Both the authoritative fixture and a second reader end open. Deliver an old completed reading and then a covering reading. The preview never flips back and eventually disappears.

**Reproduced at 943e4a5edc.** Compiled the checkout's `PendingChanges.swift` with Swift 6.2.3, synthetic value types and a sender that drops the first Complete before commit. Saw Complete → Undo → Complete with the original key. Final state was ended with zero previews. The Simulator test `testCompleteHidesTheRowBeforeTheMachineAnswers` currently waits for two writes while `HeldServer` still withholds the first answer. The other findings below were traced in source. Reproduce them in their fixtures before changing behavior.

## Source of truth & affected surfaces

Keep list previews, a terminal reply, a checkpoint answer and a Chat send distinct. The phone owns text and intent. The Work reading, terminal owner, checkpoint store and steer receipt each establish different facts. Continue using the terminal for interactive programs and Chat for headless Sessions. Neither path can supply evidence for the other.

Use the paired Machine's `TaskFeed` for lifetime above the deck, sheets and Session streams. Extend `SessionTranscriptCache`'s protected file handling in `LoopflowMobile`. Keep existing per-Session Draft files and add separate terminal and checkpoint records under the same Machine directory. Use typed keys encoded as data, safe filename components and validated contents. Keep one in-memory owner per record. When changing address rebuild from disk and invalidate the old owner before replacing the deck. Save before dispatch, update by exact ID against current state after an await, and remove settled records. A missing file starts empty. A corrupt, locked, mismatched or unwritable file keeps the draft visible, warns and prevents a send that would lose recovery. Retry storage without overwriting unreadable data.

### 1. Complete and Undo

`TaskListView.TaskFeed` takes swipes, the Notice action and `TaskWorkspaceView` menu changes. `PendingChanges.make` appends previews in tap order but starts independent tasks. #2189 fixed planning revision coverage, which cannot order these requests.

- In `PendingChanges` chain only `workComplete` and `workReopen` by the write's typed WorkId within this Machine. Register the predecessor synchronously before launching the task. Keep separate request IDs, the original child policy and immediate previews. Use WorkId for matching these rows in `MobileTaskList.apply`, retaining the issue label for notices. Other Work and independent actions proceed.
- Hold the next delivery through the predecessor's retries. Release on the command answer, independently of subscription refresh. Retire only the matching tail. Preserve `recordAnswer`, `uncovered` and the joined planning revision in `RemoteTaskObservation`. A definite Complete refusal cancels its queued Undo, restores the row and retains Show. A Reopen refusal rolls back its own preview. For an unknown outcome, stop dependent sends, refresh and show the uncertainty. Never infer success from stale rows.
- Reuse same-key transport retry (250 ms up to 4 s) within the server's 24-hour remembered-answer window. Stop on expiry or Forget, including during backoff. The server serializes identical keys and records answers after execution in `server/answers.rs`. It cannot guarantee exactly once across a store failure. No replay of saved Work commands on launch.

### 2. Terminal Reply

`TerminalView` clears even if the weak controller is gone. `SessionTerminalController.reply` sends paste and Return separately. `MobileDeckView` closes on sheet presentation, background, navigation and teardown. `RemoteAttachment.close` cancels the writer and suppresses later failure reporting.

- Key by pairing, Work and `TerminalTarget` (Session ID or shell, retaining the resolved shell Machine and Workspace from `TaskCheckout.shell`). Bind the field to its draft above the view. Save the original reply and a local attempt ID separately from the next draft. Keep existing control filtering, multiline and bracketed-paste rules. Enqueue paste plus CR as one `OwnerStream.input` frame. Clear only on successful admission to the live attachment. Missing controller, invalid input, overflow or closed link leaves the field intact. Keep the 64-frame / 65,536-byte queue and 5 s socket send bound.
- Use the existing 10 s heartbeat. At enqueue associate its request ID with the preceding reply IDs on that attachment. Expose the matched controlled response from `OwnerStream` to `RemoteAttachment` and retire only those copies. Rust `transport/hosted.rs` consumes frames in order and queues input before answering controlled. `PendingInput.forward` can still fail later. Output, a socket send, or a heartbeat queued before the reply proves nothing about that reply.
- On close, failure or cold restore, keep all uncovered attempts as uncertain. On reopening the same target show selectable text and Dismiss even while disconnected. Leave B alone. No automatic paste, Return, attach or replay. Preserve immediate close. Hardware keys, key row and Ghostty responses stay transient.

### 3. Checkpoint receipts

Build on 23635d / #2161, #2180 and 4186a8 / #2191. Desktop `WorkStore` keeps replies by Work. Mobile's `ReadyCheckpointView` owns one in view state and `SessionChatModel` owns a separate single reply. `TaskWorkspaceView.chatPanel` drops the no-Session branch when the live target disappears. The receipt view's task disappears too.

- Include WorkId in `WaitingStop.ID` alongside reporting Machine, run step and generation. Keep `MobileReadyFeed` with `TaskFeed` so Forget and the deck use the same instance. Keep one `CheckpointReply` per exact target, separate from replaceable reports. Make `WaitingStop` locally Codable using the existing Codable Checkpoint. Persist the pinned snapshot and selected value before sending. Restore in-flight as unconfirmed. Share that instance through Waiting list/detail, no-Session Work, and `SessionChatContainerView` → `SessionChatActions` → `ChatComposerView`. Render outstanding receipts independently of live options, including when the Waiting list empties. Keep settled results visible for review and dismissible. Avoid duplicate rows and let a new generation have its own controls.
- Recheck connected, live `canReply`, option membership and existing Chat readiness at submission. `run.answer` omits the generic idempotency key. SQLite checks the generation and commits the winner with advancement. A cancelled or unreadable dispatched write can still commit. Keep it unconfirmed. A definite refusal reopens only live options and reports why.
- Drive `CheckpointReply.checkStatus` from the owner on remount, foreground and reconnect, plus Check status. Coalesce per target, one read per trigger using the existing 60 s deadline. Always issue read-only `checkpoint.get` to the saved Machine, Work, step and generation, even with no Session or a different current report. Validate returned step and generation on submission and readback. Show the actual winner for accepted, already answered or recorded. Waiting is a snapshot that can precede a late commit. Keep the attempted value recoverable, check again when that stop leaves a live report, and allow a new explicit choice only after live validation. Stale or not found ends the old receipt without claiming a winner. Transport failure, cancellation or mismatch retains uncertainty. Ignore superseded completions. Never submit during recovery.

### 4. Chat drafts

`SessionTranscriptStream.steer` saves A first. On first rejection `removePending(restore:)` loses A if B exists. The container observes submission IDs, so a state-only change can also miss persistence.

- Extend `PendingSessionSteer` with an optional failed flag. Restore a generic rejection sentence instead of saving server error text. Old records remain unconfirmed with the existing delivery fallback. Restore failed entries as failed submissions with selectable text until Dismiss. Restore A to an empty composer as today. In `SessionChatModel.send` drop the held exception that prepends failed A to a nonempty B. Preserve explicit cancellation of unsent held text.
- Persist transitions from the stream at completion and on dismissal/suspend. Merge by request ID against the latest draft. Confirmed A removes only A. Uncertain A retains original body, delivery, Session, Work, paired Machine and key. Explicit Resend reuses that operation. A refused retry cannot disprove the first send. Validate the saved Work route before reuse. Machine previews stay read-only. No inferred receipt from matching transcript text.
- Work Chat uses the Work route for interactive and headless Sessions across harnesses. Ready previews address the reporting Machine. Starting Work, starting a shell and opening a terminal have separate creation or attachment contracts. Leave those alone. Q5a (c6f90a) owns atomic steer identity, forwarded delivery and Desktop recovery. Preserve its shared model changes. #2200 (68d7397299, outside this base) owns Simulator handoff waits and cleanup. Sync before implementation and keep new stream tests in `SessionTranscriptStreamTests`.

## Visual Intent

- **Chrome budget.** Reuse the Reply bar, receipt area and Undo Notice. Fold recovery into the existing stage. Add zero headers, toolbars or resting rows. Preserve the 72–76 pt resting shared composer and keep it hidden under the terminal.
- **Hierarchy.** Conversation or terminal dominates. Question and input outrank quiet metadata. Maintain aligned top edges. Show uncertainty only while actionable. Keep current options distinct from older receipts.
- **Surfaces and themes.** Reuse `CheckpointCard`, `CheckpointOptionButton`, `LoopflowButtonStyle`, `StateView`, `Typography` and palette tokens on one stage. Neutral healthy states across all 24 themes. No new badges or color cues.
- **Verification.** The current Run is on `code`. Use `.lf/flows/mobile.yaml` for UI implementation and QA on this Work once the current Run stops. Never start a concurrent Run. Inspect affected PNGs from `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots` plus disposable Simulator fixture captures in Loopflow Dark, Loopflow Light and Terracotta. Include long uncertain text, B beside failed A, an old winner beside a reopened stop and the quiet resting state.

## Boundaries & security

**Security and privacy.** Terminal replies can contain secrets. Include `lf security-review` before publishing for new local retention and server-provided IDs. Use atomic complete file protection and exclude the directory from backup before writing. No logs of text or IDs, shared defaults, telemetry, continuity export of recovery records, or new outbound data. Invalidate callbacks and cancel retries before `TaskFeed.forget` clears memory and deletes this pairing's protected files and tails. Surface deletion failure and allow retry. Changing address on the same verified Machine retains recovery. No Mobile or Tailscale auth, rental credentials, install or release changes.

## What goes

Remove independent delivery for dependent edits, view-owned terminal drafts, unconditional clearing, split reply writes, view-owned checkpoint state and automatic reads, and the lossy rejection branch. Replace the two-writes-while-held assertion and single-model receipt tests with ownership and remount checks. Keep held-answer, stale-generation, revision, paste-mode and legacy draft fixtures. No wire, database, provider or tracker changes.

## Passes

1. Prove the ordering demo with `HeldMachine` and `TaskFeedTests`. Cover refusal, unknown, distinct Work concurrency, child policy and delayed revisions.
2. Stall a fake `TerminalCarrier` before paste and between paste and Return on the old path. Assert one complete input frame on the new path. Close before write, after write and before heartbeat, then remount and reconstruct from disk. Exercise shell and Session, an older heartbeat, a new draft, backpressure, late callbacks and zero retransmission.
3. Extend `MobileReadyTests` and the isolated `MobileReadyLiveTests.swift` fixture. Drop a committed reply, destroy the original owner, reopen, race a second answer and verify exact reads, one advancement and no stale write. Mount all three phone surfaces, including absent and cached reports. Check Desktop selection tests for the shared ID.
4. Gate `TranscriptPeer` replies while typing B. Test acceptance, refusal, loss, explicit retry, relaunch and dismiss. Verify isolation across Machines, unreadable files and Forget during every in-flight path. Run focused tests and inspect captures before one scoped PR. Stop at after-ship-review with auto off.

Use isolated fixtures only. Limit Swift and Xcode to two jobs. Unset LF_* for Xcode and regenerate with `xcodegen generate --spec swift/ios.yml`. For native tests use a disposable Simulator with `xcodebuild test -jobs 2` and focused `-only-testing` selectors. The current `scripts/test_ios.py` hardcodes four jobs. Follow the brief's Cargo limits for any fixture build. No installed app, live device, service changes or external sends. Record any remaining physical-device evidence gap for 591524.
