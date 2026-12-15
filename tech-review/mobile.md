# Mobile reconnect and replies

Static review of `5a72a43403..b185b55efd`, including unchanged input paths. **A phone can lose a reply or its receipt. I found no path for a stale Mobile answer to advance a later generation.** References point to HEAD unless marked otherwise.

## Raw terminal replies can disappear silently

Tap Send and immediately background the phone or open a sheet. The live-only Reply bar clears the draft unconditionally. Paste and Return enter the writer separately (`swift/LoopflowiOS/TerminalView.swift:69–74,141–147`, `swift/LoopflowiOS/SessionTerminal.swift:203–207`). Both transitions close the terminal (`swift/LoopflowiOS/MobileDeckView.swift:121–129`, `swift/LoopflowMobile/TerminalLink.swift:210–223`). Close cancels the writer without draining it. Failure reporting ignores an already closed attachment (`swift/LoopflowMobile/RemoteMobileClient.swift:441–460,486–497,526–529`). The ordinary network-error warning therefore misses this case. Reopening can show nothing or a paste awaiting Return. Retain a recoverable copy marked uncertain, never automatically replay terminal input. Verify by stalling the writer before each send and backgrounding.

## Checkpoint receipts can vanish on disconnect

With no Session stream, Work mounts the reply view only while connected with a live target (`swift/LoopflowiOS/TaskWorkspaceView.swift:454–470`). Losing the link removes the view that owns the reply in local state (`swift/LoopflowiOS/MobileReadyView.swift:153–172`). A server write can stand after disconnect (`rust/loopflow/src/server/service.rs:2245`). The automatic status check lives inside the disappearing receipt (`swift/Loopflow/Views/Chat/ChatCheckpointCard.swift:37–51`). Reconnection can show a new question without confirming the old winner. Keep unresolved replies by Machine, step and generation above the conditional view. Drop the response after commit and verify readback after remount.

The schema permits null generation to select the current stop (`tests/fixtures/dto/server_schema.json:18262–18282`). Mobile supplies the observed generation, step, Work and Machine (`swift/Loopflow/Services/CheckpointReply.swift:23–25`, `swift/LoopflowMobile/RemoteMobileClient.swift:369–381`, `swift/Loopflow/Services/RegistryQuery.swift:214–216`). SQLite rejects stale generations and rechecks inside the transaction that advances and records the winner (`rust/loopflow-storage/src/sqlite/runs.rs:155–165,742–755,776–832`). Race two devices and replay the loser after another stop.

## Chat recovery has two gaps

- Send A, type B before a definite rejection, then relaunch. The phone removes pending A and persists B. The model restores A only for a held submission or empty composer (`swift/LoopflowMobile/SessionTranscriptStream.swift:405–423`, `swift/Loopflow/Views/Chat/SessionChatModel.swift:854–872`). “Steer failed” is visible in memory. Keep failed text until dismissed. The restoration test awaits rejection without typing B (`swift/LoopflowTests/SessionTranscriptStreamTests.swift:652–658`).
- Lost receipts retain the original request ID for explicit resend (`swift/LoopflowMobile/SessionTranscriptStream.swift:322–331,391–406`). A crash after the fresh UUID steer commits but before its command answer persists can duplicate it (`rust/loopflow-storage/src/sqlite/steers.rs:947–968`, `rust/loopflow/src/server/answers.rs:88–109,119–143`). Interrupt there and count rows after resend. Commit the request identity with the steer.

## Mixed versions block reconnect

Base supports revisions 10–15. HEAD requires 36 on both ends (`swift/Loopflow/Services/ServerProtocol.swift:8–15`, `rust/loopflow-execution/src/machine/wire.rs:23–28`, same files at base lines 7–9 and 17–19). Hello refuses disjoint ranges before writes (`rust/loopflow/src/server/service.rs:785–809`, base 795–797). Coordinate upgrades. Verify both upgrade orders show actionable errors and retain pending text. No runtime checks performed.
