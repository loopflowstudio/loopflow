# Q7a decisions made headless

- Treat reconnect for Complete and Undo as the lifetime of the paired feed, including background and view changes. Keep dependent commands in memory. A durable queue could replay a destructive completion after the server's one-day answer cache expires. On cold launch read actual Work state. Persist text and unresolved answers across cold launch.
- The terminal guarantee ends at receipt by the terminal owner. A later ordered heartbeat proves the owner processed the input frame. It cannot prove that a program acted on it. Pass over draining on close, guessing from output and resending. Keep raw keystrokes out of storage.
- Reuse the phone's protected draft directory for recovery. Keep failed A alongside draft B, even if they happen to have identical text. Do not merge the strings, send recovery records through draft handoff, or introduce a server outbox.
- The active Run was admitted on code. Leave it running for kickoff. Swift UI implementation belongs on the mobile flow for this same Work, with auto off. No second Run, no live pairing or device QA. If physical proof is still needed after fixtures, record the gap for 591524.

## Concept review · reversible choices

- Inspect uncertain terminal replies in the existing Work Chat panel while the terminal is closed. Opening Shell can start it. A local read must work offline without that side effect.
- Keep an unresolved checkpoint record until the result has been presented once. If the answer arrives offscreen, retain the pin for exact readback after relaunch. Keep presented results dismissible in memory. The wire identifies a person or Session and the source Machine, with no device attribution.
- Preserve the current unsent held-draft behavior up to dispatch. Split A from B when the write begins. Only a refused A competing with a newer draft needs a separate failed record.
- No irreversible decision is needed for these changes. Device-specific proof, if required, stays with 591524.

## Pass 1

- Count the server’s one-day retry window from the first dispatch using the continuous clock. A successful successor supersedes a revisionless preview even if that preview’s refresh still waits. A refusal leaves the earlier preview intact for its own refresh.

## Pass 2

- The active Run is still on code. Build through the terminal controller and its admission result here. Bind the fields and show local recovery in the mobile flow. Keep per-Work terminal records on the paired RemoteMobileClient so both the existing TaskFeed and links can use the same owner, including offline. Keep the Chat draft paths unchanged.

## Pass 3

- Keep the paired Machine’s unpresented checkpoints together in one protected checkpoints.json. An empty Waiting list still needs all their exact targets after relaunch. Reject duplicate keys and foreign or unreadable files before dispatch. Retire a pin when its settled result is presented. An explicit Dismiss also counts as presentation.
- The active code Run owns the shared reply model, paired feed, persistence and transport checks. Leave the Waiting, no-Session and Chat view changes and screenshots on mobile. The existing Desktop dock resumes live choices after a waiting read.
- Device evidence gap for 591524. iOS 26.2 Simulator returned nil for FileAttributeKey.protectionKey. The isolated control in .lf/scratch/protection.swift printed “none nil”, “complete nil”, “atomic-complete nil”. Backup exclusion, restoration and Forget passed. Keep the .complete assertion for a device run. Do not claim device lock behavior from the Simulator.

## Pass 4

- Keep the existing pre-upgrade local route and immediate delivery for saved steers without a Work or delivery mode. A Work-bound resend must match its original Work. A failed copy is dismissible only.
- If storage becomes readable after a new unsent edit, use the existing stageDraft behavior to keep the current edit first and append the recovered draft. This applies only to unsent text. Failed and unconfirmed submissions remain separate.
- This code pass removed the redundant submission-ID persistence observer. The visible two-line receipt limit, storage retry control and client replacement bindings still need the mobile flow. The active code Run cannot start another Run on this Work.

## Pass 5

- A verified replacement takes ownership of the recovery files. A stale Forget from the previous deck must fail before reaching Keychain. When cleanup itself fails, retire writers immediately and keep the same pairing for a retry. A Keychain-only retry need not repeat successful disk cleanup.
- Keep the Work and Machine reading filenames for standard Machine IDs. Simulator reproduced a prefix collision with a second Machine. A Swift fixture also showed that URL.appending(component:) on this host preserves a slash in a file path. Escape percent signs, separators and NUL and delete exactly the two readings after earlier writes drain.
- The active code Run has no mobile transition before review-and-publish. Finish model work here, then replan on the same Work before any publication. Use the mobile flow after this Run stops per AGENTS.md. No concurrent Run.

## Built review · pass 1 at 1c6ed9aac4

- Flow handoff is required by AGENTS.md:67. The frozen code Run has no mobile step. After it stops, take the same Work through the named mobile flow from sync with auto off. The design, plan and docs exist. No change to the public protocol, schema or release scope needs a decision.
- Count a settled result as presented only when the person can see the receipt. The deck keeps hidden panels mounted. Preserve the attempted label alongside the winner in memory until Dismiss even after the disk copy retires. Use the existing saved attempt for cold recovery.

## Mobile implement · first pass

- Keep the existing two-line preview for saved and held Chat submissions. In the iPhone captures the original 128 pt area clipped both recovery buttons. Let failed and unconfirmed messages scroll within 192 pt and put the outcome and actions before the full text so a multi-page draft cannot bury Resend or Dismiss. Leave the resting composer alone.
- Disable the addressed Reply field only when the original record could not be read. Let write failures keep the current field editable and offer Retry. Show shell, workspace and Machine from the original address so a moved Work cannot silently relabel uncertain text.
- The a7874d Simulator run in scroll-before.log finished at 16:59:28. Released 57D32E72-0949-4DAB-B719-7957DEC09A52 after recovery.log completed. Its subsequent build-for-testing succeeded before the next launch. Use a single disposable Simulator with exact-UDID cleanup and two jobs.

## Mobile implement · second pass

- Reuse SessionChatView’s composerHeader for receipts, including read-only Chat. Pass the live target and answer action through SessionChatActions. A missing Session gets the same receipt header with no Chat controls.
- Count a settled answer as seen when its sentence is in the scroll viewport of the active, uncovered panel or sheet. Dismiss still retires it explicitly. Keep the attempted label in the feed after presentation. A Waiting detail follows the selected Work and reporting Machine, including a new generation while the detail is open.
- The plan’s 72–76 pt shared resting composer conflicts with the unchanged 80–84 pt check in SessionChatViewTests.swift at 3c1def20e6. Preserve the current two rows and existing test. Capture iOS separately. The recovery header contributes no resting height.
- ViewInspector fabricates a zero-filled GeometryProxy for an extracted workspace. It yielded an almost single-character column in the first read-only capture, leaving the result below the viewport. Host MobileDeckView for viewport checks.

## Compress
- Use each pending write’s Work ID for all Mobile previews and controls. Tracker labels remain display text. Keep delivery ordering limited to Complete and Reopen. Preserve the existing on-disk formats and server protocol.
- 48 focused Swift tests passed in compress-swift.log and 19 Simulator tests in compress-sim.log. Inspected all nine captures in compress-shots, including the old winner above the next question, read-only Chat behind a sheet and each recovery action above the full text. Disposable device deleted. The physical lock check stays with 591524.

## Mobile QA

- Use a disposable SE and private fixture traffic only. First launch and invalid input run in the debug bundle. The paired journeys use the native Simulator fixtures and the command-only private Machine test. No paired device, Tailscale changes or provider activity.
- The original on-disk address remains authoritative. The first long shell capture exposed three opaque keys. Resolve labels only from the matching Machine, Workspace or Session. When a label is unavailable, name the kind of source without substituting the current Workspace or exposing its identifiers.
- QA evidence is in .lf/scratch/qa.html. The realistic address failed before the fix in qa/before.log. The 21 native checks in qa/after.log and 44 shared checks in qa/swift.log passed, including the private Machine race. The temporary gesture harness missed Dismiss twice while scrolling, then captured the button in view and verified a successful tap, a clean disk read and no attach in qa/gesture3.log. Removed the temporary hold and deleted the Simulator. The final labels leave opaque values in storage and use the original identities to look up display names.

## Mobile concept review · 9ff5bddee9

- While a Session’s existing draft cannot be read, prefer leaving the text editable and Hold unavailable until Retry succeeds. A local read failure gives no Machine verdict. Keeping an accepted Hold recoverable separately is also valid. Preserve normal held delivery, the existing draft file and the current attachment lifetime. No public contract decision is needed.

## Sync onto main

- Combined the retry and checkpoint notes in `docs/server.md` with Mobile’s Complete and Undo ordering. Verified the 24-hour retry window in `PendingChanges`; the incoming wording left that cutoff implicit.

## Mobile draft read during wake

- Gate new Chat submissions on the stream's loaded draft for both Hold and live sends. The live path used to produce a local “Steer failed” without a Machine decision. Keep submitting checkpoint choices independent of Chat draft storage. Retry still merges earlier text below current edits and restores requests by ID.

## Compress after the draft fix

- Keep the storage formats, receipt presentation and delivery rules. Both Complete controls have a MobileTaskRow. Use its Work ID throughout, including for the current child count. The Task list and deck can use the feed’s client and notices directly.
- The paired client owns both the recovery files and saved readings. A receipt owns its in-flight check and any follow-up read. The weak Chat action runs the same request preparation from Hold, Send and Resend.
- In compress-recovery-swift.log 24 tests passed, including the private Machine race. After the final receipt cleanup five focused tests passed again in compress-recovery-pin.log. All 15 native cases passed in compress-recovery-sim.log. Inspected the eight captures in compress-recovery-shots and verified the disposable Simulator was deleted. Device lock protection remains open under 591524.

## QA after draft recovery and client ownership

- Reused an isolated Simulator and paired fixtures. A no-tracker Work showed its internal key in the child prompt. Use the title for the question and completion, keep the identifier or Work ID for Copy Work ID, and keep the failure subject short so the reason fits. Put “Completed” first so long titles still leave the action clear.
- On an SE, Undo overlaid the tabs. Raising it above the tabs covered Send. Keep the existing Notice over the stage below the header in Chat and Companion, and at the bottom of the list. This keeps the terminal grid stable. The overlay can briefly cover the first transcript line. Evidence in qa2.

## Publishing review

- Use Reopen for both child policies. The command reopens only the parent. Keep Undo for a completion with no child decision.

## Ship review

- Preserve the existing wrapping labels in Waiting and Terminal. MetaLine can hide a source when space is tight, so use MetaText in LoopflowDesign for facts that must stay visible. Leave the iOS design limits unchanged. Keep the two existing owners for device lock and server forwarding. No additional Task is needed.
