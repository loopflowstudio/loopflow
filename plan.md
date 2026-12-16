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

### Checkpoint bindings · mobile flow

- The paired TaskFeed owns ready. Route Waiting list and detail, no-Session Work and SessionChatContainerView → SessionChatActions → ChatComposerView to that same MobileReadyFeed. Replace ReadyCheckpointView’s @State and SessionChatModel’s single checkpointReply and its old test. Remove automatic reads from MobileCheckpointReceiptView. The existing tap handlers still bypass the feed.
- Show ready.receipts even for absent or cached reports, missing or read-only Sessions, or a newer question for the same Work. Filter by Work and exact target, render each once. Keep the original question, choice and reply.sentence. Render live choices independently. Use ready.canReply(to:) and ready.answer(_:at:) with Chat readiness checked on tap. Show ready.warning with retryStorage(). Report presentation of settled outcomes with ready.presented(_:) and allow ready.dismiss(_:). Wire Check status to ready.checkStatus(_:).
- follow handles a new report including an empty list. On foreground, link return or remount without a fresh subscription call ready.checkPending(). Verify all three surfaces including the empty Waiting list, a second generation and absent Sessions on a disposable Simulator.

- Q5a (c6f90a) owns atomic steer identity, forwarding and Desktop recovery. Preserve its shared model changes. #2200 merged at the current base. Keep new stream tests in `SessionTranscriptStreamTests`.

## Visual Intent

- **Chrome budget.** Reuse the Reply bar, receipt area and Undo Notice. Fold recovery into the existing stage. Add zero headers, toolbars or resting rows. Preserve the 72–76 pt resting shared composer and keep it hidden under the terminal.
- **Hierarchy.** Conversation or terminal dominates. Question and input outrank quiet metadata. Maintain aligned top edges. Show uncertainty only while actionable. Keep current options distinct from older receipts.
- **Surfaces and themes.** Reuse `CheckpointCard`, `CheckpointOptionButton`, `LoopflowButtonStyle`, `StateView`, `Typography` and palette tokens on one stage. Neutral healthy states across all 24 themes. No new badges or color cues.
- **Verification.** The current Run is on `mobile` with auto off. Keep the same Work and single PR. Stop at after-ship-review. Inspect affected PNGs from `uv run python scripts/loopflow-dev.py screenshots --catalog` and `uv run python scripts/loopflow-dev.py screenshots` plus disposable Simulator fixture captures in Loopflow Dark, Loopflow Light and Terracotta. Include long uncertain text, B beside failed A, an old winner beside a reopened stop and the quiet resting state.

## Boundaries & security

**Security and privacy.** Terminal replies can contain secrets. Include `lf security-review` before publishing for new local retention and server-provided IDs. Use atomic complete file protection and exclude the directory from backup before writing. No logs of text or IDs, shared defaults, telemetry, continuity export of recovery records, or new outbound data. Invalidate callbacks and cancel retries before `TaskFeed.forget` clears memory and deletes this pairing's protected files and tails. Surface deletion failure and allow retry. Changing address on the same verified Machine retains recovery. No Mobile or Tailscale auth, rental credentials, install or release changes.

## What goes

Remove view-owned terminal drafts, unconditional clearing, split reply writes, view-owned checkpoint state and automatic reads, and the lossy rejection branch. Replace single-model receipt tests with ownership and remount checks. Keep held-answer, stale-generation, revision, paste-mode and legacy draft fixtures. No wire, database, provider or tracker changes.

## Passes

1. Done in `67ca4df07`. Both drops reproduced Complete → Reopen → Complete on the base. Now Complete A retries as A before Reopen B and both readers finish open. All 19 `PendingChangesTests` and three disposable Simulator `TaskFeedTests` passed.
2. Controller and storage done in `9f1e609c3c`. Stalling the old writer showed a 12-byte paste and separate 6-byte Return. Now one 13-byte frame, recovery until an ordered heartbeat, no replay. Six TerminalRepliesTests, ticket expiry, heartbeat, legacy draft and four disposable Simulator checks passed.
3. Feed and recovery done in `ab76784702`. Two concurrent answers produced one winner and one advancement. A fresh feed recovered it beside the next stop. All ten MobileReadyTests, focused Chat and Desktop checks and two disposable Simulator tests passed. Simulator omits the protection attribute even for control writes, so device lock evidence stays with 591524. Tap bindings and rendering above remain on mobile.
4. Chat recovery done in `1daa50995b`. Gated rejections lost A in six cases before the change. Direct and held sends now retain failed A alongside B, including identical text and an attachment-only edit. All 24 focused Swift checks, six strengthened stream checks and four disposable Simulator tests passed.
5. Model lifetime and Forget retry done in `1c6ed9aac4`. Reproduced prefix deletion across Machines and slash handling in file URLs. Seven focused Swift and six disposable Simulator tests passed.

6. Pairing ownership done in `a59332f5f`. Simulator passed same-URL replacement and late writes, failed cleanup and retry via the Work menu with Keychain preserved until success, and opening paused Work.

7. Terminal UI done in `a890bdacb`. Simulator passed field rejection and storage retry, disconnected copy, sheet over a stalled write and offline Work with no Session or attach. Inspected the Terracotta offline-shell PNG in `.lf/scratch/recovery-shots/`.
8. Chat UI done in `1ae48f3a7`. Simulator passed storage retry, explicit resend and both failed and unconfirmed A beside editable B. Inspected `.lf/scratch/recovery-final/` in Dark and Light after fixing clipped actions. The post-Dismiss capture shows edited B while the transcript wakes. Still capture the live resting state in QA.

## Review targets

1. **Unmet · exact checkpoint from every tap.** With a dropped write, the Waiting and Chat handlers each restored zero receipts. The feed restored one and found the winner with an empty report. See `.lf/scratch/review-remount.swift` and its log. Route Waiting, Work without a Session and Session Chat through `MobileReadyFeed.answer` as described above. In `SessionChatView.swift` pass values and actions across the existing module boundary. Remove view-driven automatic reads. Recheck on link return and remount. Test a competing answer beside a newer generation without resending.
   - The settled `CheckpointReply` exposes only the winner. `MobileReadyFeed.Entry.choice` is private and doubles as the disk retention flag. Keep the attempted label available to the visible receipt after settlement and presentation, including when Land loses to Keep open. Keep the disk lifetime separate from the displayed choice.
   - `MobileDeckView.swift:376–380` moves panels offscreen while they stay mounted. `TaskWorkspaceView.swift:614–616` hides Chat with opacity. Never call `presented` just because a view mounted or an answer arrived. Resolve with Chat covered or offscreen, recreate the feed before viewing, and confirm the receipt survives. Viewing the settled result retires its disk copy. Dismiss removes the visible copy.
2. **Proof before publishing.** Inspect the checkpoint and live resting scenes, run the shared screenshot and catalog checks in Visual Intent and review local retention and opaque IDs with security-review before the single scoped PR. For shared captures prebuild the focused Swift tests with two jobs, then pass --skip-build. The Mobile captures above cover the terminal and Chat recovery states.

Use isolated fixtures only. Limit Swift and Xcode to two jobs. Unset LF_* for Xcode and regenerate with `xcodegen generate --spec swift/ios.yml`. For native tests use one disposable Simulator at a time. `.lf/scratch/run-sim.sh` accepts Class/test selectors, creates one device and cleans it up by exact UDID. Use `xcodebuild test -jobs 2` and focused `-only-testing` selectors. The current `scripts/test_ios.py` hardcodes four jobs. Follow the brief's Cargo limits for any fixture build. No installed app, live device, service changes or external sends. Record any remaining physical-device evidence gap for 591524.

## Deferred findings

- **Separate outcome · 591524.** Device lock protection needs a physical-device check. The Simulator omitted the protection attribute even on control writes. Keep the existing backup exclusion, remount and deletion checks here.
- **Separate outcome · Q5a.** Server-side steer identity and forwarding remain with Q5a. The phone preserves the original request and requires explicit Resend. Verify the server commit/answer gap there.
