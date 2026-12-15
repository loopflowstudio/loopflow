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

### Checkpoint bindings · mobile flow

- The paired TaskFeed owns ready. Route Waiting list and detail, no-Session Work and SessionChatContainerView → SessionChatActions → ChatComposerView to that same MobileReadyFeed. Replace ReadyCheckpointView’s @State and SessionChatModel’s single checkpointReply and its old test. Remove automatic reads from MobileCheckpointReceiptView. The existing tap handlers still bypass the feed.
- Show ready.receipts even for absent or cached reports, missing or read-only Sessions, or a newer question for the same Work. Filter by Work and exact target, render each once. Keep the original question, choice and reply.sentence. Render live choices independently. Use ready.canReply(to:) and ready.answer(_:at:) with Chat readiness checked on tap. Show ready.warning with retryStorage(). Report presentation of settled outcomes with ready.presented(_:) and allow ready.dismiss(_:). Wire Check status to ready.checkStatus(_:).
- follow handles a new report including an empty list. On foreground, link return or remount without a fresh subscription call ready.checkPending(). Invalidate the old feed on verified replacement alongside terminal replies and pending changes. Verify all three surfaces including the empty Waiting list, a second generation and absent Sessions on a disposable Simulator.

### Chat recovery UI · mobile flow

- In `ChatComposerView.swift` let failed and unconfirmed bodies display full selectable text beyond the two-line preview. Keep the resting composer size. In `SessionChatContainerView.swift` offer `stream.retryStorage()` with `draftWarning`. The stream handles submission changes while closed. Only draft text edits still use the view observer.
- Q5a (c6f90a) owns atomic steer identity, forwarding and Desktop recovery. Preserve its shared model changes. #2200 merged at the current base. Keep new stream tests in `SessionTranscriptStreamTests`.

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
3. Feed and recovery done in `ab76784702`. Two concurrent answers produced one winner and one advancement. A fresh feed recovered it beside the next stop. All ten MobileReadyTests, focused Chat and Desktop checks and two disposable Simulator tests passed. Simulator omits the protection attribute even for control writes, so device lock evidence stays with 591524. Tap bindings and rendering above remain on mobile.
4. Chat recovery done in `1daa50995b`. Gated rejections lost A in six cases before the change. Direct and held sends now retain failed A alongside B, including identical text and an attachment-only edit. All 24 focused Swift checks, six strengthened stream checks and four disposable Simulator tests passed. Use `sessionChats.invalidate()` before verified replacement.
5. Finish paired feed lifetime in `swift/LoopflowiOS/TaskListView.swift` and `swift/LoopflowiOSTests/TaskFeedTests.swift`. Retire old observers, retries, previews and writers together before a verified replacement reads the same directory. Prove background stop keeps recovery, replacement preserves it without a late overwrite and Forget can retry a failed deletion. The replacement hook in `MachineConnectionView.swift` and shared feed ownership in `MobileDeckView.swift` must precede rendering on mobile. Keep auto off. Complete all mobile bindings, screenshots and security review before one scoped PR and stop at after-ship-review.

Use isolated fixtures only. Limit Swift and Xcode to two jobs. Unset LF_* for Xcode and regenerate with `xcodegen generate --spec swift/ios.yml`. For native tests use a disposable Simulator with `xcodebuild test -jobs 2` and focused `-only-testing` selectors. The current `scripts/test_ios.py` hardcodes four jobs. Follow the brief's Cargo limits for any fixture build. No installed app, live device, service changes or external sends. Record any remaining physical-device evidence gap for 591524.
