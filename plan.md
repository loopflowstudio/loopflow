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

- Q5a (c6f90a) owns atomic steer identity, forwarding and Desktop recovery. Preserve its shared model changes. #2200 merged at the current base. Keep new stream tests in `SessionTranscriptStreamTests`.

## Visual Intent

- **Chrome budget.** Reuse the Reply bar, receipt area and Undo Notice. Fold recovery into the existing stage. Add zero headers, toolbars or resting rows. Keep the two resting rows unchanged and hide them under the terminal. The base branch checks 80–84 pt in SessionChatViewTests in both densities. Both passed.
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
3. Feed and recovery done in `ab76784702`. Two concurrent answers produced one winner and one advancement. A fresh feed recovered it beside the next stop. All ten MobileReadyTests, focused Chat and Desktop checks and two disposable Simulator tests passed. Simulator omits the protection attribute even for control writes, so device lock evidence stays with 591524.
4. Chat recovery done in `1daa50995b`. Gated rejections lost A in six cases before the change. Direct and held sends now retain failed A alongside B, including identical text and an attachment-only edit. All 24 focused Swift checks, six strengthened stream checks and four disposable Simulator tests passed.
5. Model lifetime and Forget retry done in `1c6ed9aac4`. Reproduced prefix deletion across Machines and slash handling in file URLs. Seven focused Swift and six disposable Simulator tests passed.

6. Pairing ownership done in `a59332f5f`. Simulator passed same-URL replacement and late writes, failed cleanup and retry via the Work menu with Keychain preserved until success, and opening paused Work.

7. Terminal UI done in `a890bdacb`. Simulator passed field rejection and storage retry, disconnected copy, sheet over a stalled write and offline Work with no Session or attach. Inspected the Terracotta offline-shell PNG in `.lf/scratch/recovery-shots/`.
8. Chat UI done in `1ae48f3a7`. Simulator passed storage retry, explicit resend and both failed and unconfirmed A beside editable B. Inspected `.lf/scratch/recovery-final/` in Dark and Light after fixing clipped actions. The post-Dismiss capture shows edited B while the transcript wakes.

9. Checkpoint bindings done in `cc483903dc`. Waiting, no-Session Work and Chat share the paired feed. Unseen answers survive remount. Presentation retires the disk copy and keeps both choices until Dismiss. Twelve focused Swift tests, both resting densities and five Simulator tests passed. All disposable devices released.

10. Mobile concept review at `9ff5bddee9` verified the remount and rendering targets. `.lf/scratch/qa/after.log` covers empty Waiting, storage retry, offline Work without a Session, a competing answer beside generation three and read-only Chat under a sheet. See `.lf/scratch/qa/after/views/` for native captures and `.lf/scratch/qa/{shared,catalog-*}.log` for shared renders in the three themes. Keep the offscreen checks if changing presentation.

11. Draft read during wake fixed in `e88d259815`. Hold, ⌘Return and live sends leave text editable until the draft loads. Retry preserves current edits, earlier text and saved requests across relaunch with zero steers. See `.lf/scratch/hold-{before,after,sim}.log` for the reproduction, ten passing Swift cases and three passing Simulator tests. Inspected all four PNGs in `.lf/scratch/hold-captures/` and released the disposable device.

12. Concept review pass 2 at `6e0d5e646e` verified the prior Hold failure is resolved. Nine focused tests passed in `.lf/scratch/concept-review-pass2.log`, covering unreadable drafts during wake and live Chat, rejection beside B, explicit resend, checkpoint races, ordered Undo and stalled terminal writes. Prior QA evidence in `.lf/scratch/qa2/{swift,final}.log` covers the private Machine race, keyboard, remount and Forget. Reviewed the native captures in `qa2/final/views/` and `qa2/finaltouch-*.png`. No blocking review targets remain. See `.lf/scratch/concept-review.html`.

13. Publishing review at `eb91e58abe`. Parent completions now offer Reopen. Children stay moved or abandoned. Leaf completions keep Undo. All 25 focused Simulator checks passed in `.lf/scratch/qa2/publishreview.log`. Inspected recovery captures and Reopen at 375 pt in Dark, Light and Terracotta in `.lf/scratch/qa2/reopenthemes/views/`. The Notice can briefly cover a transcript line. Send and tabs remain accessible. The disposable Simulator was deleted.

## Verification notes

If a combined catalog times out, use `uv run python scripts/loopflow-dev.py screenshots --skip-build --themes "<theme>"` and the same command with `--catalog`, with separate --output paths under .lf/scratch/screenshots/. The shared fixtures use the Mac renderer. Check real iOS layout in the disposable Simulator captures.

Use isolated fixtures only. Limit Swift and Xcode to two jobs. Unset LF_* for Xcode and regenerate with `xcodegen generate --spec swift/ios.yml`. For native tests use one disposable Simulator at a time. `.lf/scratch/run-sim.sh` accepts Class/test selectors, creates one device and cleans it up by exact UDID. Use `xcodebuild test -jobs 2` and focused `-only-testing` selectors. The current `scripts/test_ios.py` hardcodes four jobs. Follow the brief's Cargo limits for any fixture build. No installed app, live device, service changes or external sends. Record any remaining physical-device evidence gap for 591524.

## Deferred findings

- **Separate outcome · 591524.** Device lock protection needs a physical-device check. The Simulator omitted the protection attribute even on control writes. Keep the existing backup exclusion, remount and deletion checks here.
- **Separate outcome · Q5a.** Server-side steer identity and forwarding remain with Q5a. The phone preserves the original request and requires explicit Resend. Verify the server commit/answer gap there.
