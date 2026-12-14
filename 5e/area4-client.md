# Area 4 — Client & responsiveness craft (Step 5E, HEAD 4b3d2384a5, protocol revision 35)

Read-only audit. Nothing was built, run, or tested; every status below is from reading source and `git show`.
Paths are relative to the checkout root.

## Findings

### [P1] Optimistic changes are fenced on a planning-only reading, but write answers name every domain that moved

- Claim: A write's answer lists every store domain that advanced between two snapshots taken around it, including other writers' domains (`sessions`, `history`, `graphs`, `processes`). The readings Desktop and Mobile fence on carry only `planning`. `covers` treats an absent domain as 0, so such an answer is never covered and the optimistic value stays until the app restarts or the person toggles again.
  - Desktop: Attend/Unattend clicked while any Session writes a transcript event inside the write window leaves `pendingAttendance[id]` in `.answered` for good. `isAttended` then returns the optimistic value and ignores a later `lf work unattend`, a phone change, or another window.
  - Mobile: every `PendingChanges` command whose write itself touches a non-planning domain (`pause`, `run`, `interrupt`, likely `auto`, and `complete` when it ends Sessions) is never covered by the joined Tasks reading. `.pause` keeps forcing `execution.status = .stopped` on the row, and `controlRequest` keeps saying "Pausing…" / "Starting…" with the control waiting.
- Evidence:
  - `rust/loopflow/src/server/answers.rs:124-138`: `before = revision_map()`, `run()`, `after = revision_map()`, `advanced = after.advanced_since(&before)`; the attend fence only adds `planning` (`:131-135`).
  - `rust/loopflow-storage/src/sqlite/revisions.rs:64-75`: `revision_map` returns every `store_revisions` domain plus `history`.
  - `rust/loopflow-execution/src/ops/machine_state.rs:68-71`: `read_at.0.retain(|domain, _| domain == "planning")` with the comment "Only attendance is fenced on this."
  - `rust/loopflow-storage/src/sqlite/work_detail.rs:183-189`: `WorkList.revisions` is `WHERE domain='planning'` only.
  - `swift/Loopflow/Services/ServerProtocol.swift:82-84`: `covers` is `answer.domains.allSatisfy { (domains[domain] ?? 0) >= revision }`.
  - `swift/LoopflowMac/Work/WorkStore.swift:653-658`: release requires `report.state?.readAt.covers(revisions)`; `:552-554` `isAttended` prefers the pending value.
  - `swift/LoopflowMobile/RemoteTaskObservation.swift:139-148`: `var readAt = list.revisions`, then per-domain `min` with the paired Machine's `state.readAt`.
  - `swift/Loopflow/Services/PendingChanges.swift:235-240` (`uncovered`), `:250-256` (`prune`), `:86-96` (`controlRequest` reads `changes` directly).
  - `swift/LoopflowTests/PendingChangesTests.swift:236-237` pins the rule that makes this stick: `#expect(!Revisions(["planning": 6]).covers(answer))` for an answer with `sessions` and `usage`.
  - Tests only ever answer with planning: `swift/LoopflowTests/WorkStoreTests.swift:494`, `swift/LoopflowTests/WorkFixtureTransport.swift:337`.
  - Attend alone bumps only `planning` (`work_local` triggers in the migrations), so Desktop needs the concurrent writer; the write window includes the `BEGIN IMMEDIATE` lock wait (`rust/loopflow-storage/src/sqlite/work_local.rs:36`), which grows exactly when Sessions are writing.
  - Both planning-only fences date from #2175/#2177 (`git log -S'domain == "planning"'`, `git log -S'var readAt = list.revisions'`).
- Status: VERIFIED-BY-READING for the mechanism and for Desktop attendance. INFERRED for which domains each Mobile write advances (I did not trace `run.pause` / `run.continue` / `work.auto` to their triggers) and for how often the Desktop race hits.
- Smallest check: a Rust test beside `answers.rs:194` that runs `write(..., Fence { shows: Some("planning") }, ...)` while another connection inserts an `agent_sessions` row inside `run`, asserting the answer's domains are a subset of what `machine_state` reports in `read_at`. On the Swift side, extend `WorkStoreTests` attendance cases with `Revisions(["planning": n, "history": 9])` and expect the pending change to release.

### [P1] Step 5D left no recorded measurements, and the native measurement no longer exists

- Claim: The plan requires measured proof of responsiveness before cutover. The repo holds no per-metric result, the Swift measurement the harness drives was deleted in #2177, and the UI shipped in #2173–#2185 has never been measured. A green `desktop_latency.py` run today covers the server and SQLite phases only.
- Evidence:
  - Original thresholds: Task fb32aa brief (`lf work show fb32aa --json`) and `master-plan.md:172`.
  - Relaxed budgets: `git show 8873097f75 -- scripts/performance-budgets.json` (keys renamed `atlas_*` → `desktop_*` in 3b9cf45962, values unchanged at HEAD).
  - Recorded results: only prose, `scripts/benchmarks/desktop-performance/README.md:396-402` ("the SwiftUI mount and page-jump draws measure 0.1–1 s on this store", "31 spawns in 35 s"). No `measure.html`, no numbers in the PR body, comments, or any scratch directory I could reach.
  - Deleted: `swift/LoopflowTests/AtlasLatencyMeasurement.swift` (398 lines, added in #2164, renamed `DesktopLatencyMeasurement`) removed by c777cc5592 (#2177). `scripts/benchmarks/desktop_latency.py:617` still launches `"DesktopLatencyMeasurement"`; README `:228-230` says "Leave it off."
  - #2183 dropped: `run`, `write-visible`, `verify-fixture`, `report`, `prepare-snapshot` from `scripts/desktop_performance.py` (1449 lines changed), the stand-in `scripts/benchmarks/desktop-performance/claude`, 606 lines of `python/tests/test_desktop_performance.py`, and the checkout sandbox step in CI. It kept `preflight`, `terminal-feedback`, `snapshot`, `volume`. Its own notes say quiet-host release trials "were not run".
  - Budget check skips a metric with no samples: `desktop_latency.py:659-661` (`p95 is not None and p95 >= limit`).
  - README `:274` filters on `SessionPaneChatTests`, which no file under `swift/LoopflowTests` defines.
- Status: VERIFIED-BY-READING.

| Metric | Original threshold (fb32aa) | Relaxed budget (#2164) | Measured | Source |
|---|---|---|---|---|
| **Frame / draw timings** | | | | |
| Cold launch → first painted tree | < 100 ms | `cached_tree_draw` 2500 ms | unavailable (prose: mounts "0.1–1 s") | README:398-400 |
| Work switch, no PTY | < 16 ms p95 | `work_page_switch_draw` 1500 ms | unavailable (prose: page jumps "0.1–1 s") | README:398-400 |
| Work switch, 4–6 streaming Sessions | < 16 ms p95 | `streaming_work_switch_draw` 1500 ms | unavailable | — |
| Outliner scroll | < 16.7 ms p95, zero dropped frames | `outliner_scroll_draw` 900 ms; no dropped-frame metric | unavailable | — |
| `⌘K` filter | < 16.7 ms p95 | `outliner_filter_draw` 550 ms | unavailable | — |
| Chat → TUI | < 16 ms | `chat_to_tui_draw` 450 ms | unavailable | — |
| TUI → Chat | < 16 ms | `tui_to_chat_draw` 300 ms | unavailable | — |
| PTY resizes on toggle | 0 | 0 (structural test) | not a timing; `chatToggleDoesNotResizeSurface` exists | GhosttyModifierInputTests.swift:19 |
| **UI echo timings** | | | | |
| Open echo, synchronous state | < 16 ms | `open_echo_action` 16 ms | unavailable | — |
| Close echo, synchronous state | < 16 ms | `close_echo_action` 16 ms | unavailable | — |
| Open echo through draw | < 16 ms | `open_echo_draw` 700 ms | unavailable | — |
| Close echo through draw | < 16 ms | `close_echo_draw` 1500 ms | unavailable | — |
| Steer echo through draw | < 16 ms | `steer_echo_draw` 1400 ms | unavailable | — |
| Checkpoint echo through draw | < 16 ms | `checkpoint_echo_draw` 700 ms | unavailable | — |
| Steer / checkpoint server ack, local and RTT | p95 reported | no budget key (`steer_ack`, `checkpoint_ack` are collected only) | unavailable | desktop_latency.py:69-72 |
| **Server** | | | | |
| Idle CPU, quiet | `server_idle` ≤ 1 % | `desktop_server.quiet` 12 % | unavailable | — |
| CPU under 4–6 writers | `server_idle` ≤ 5 % | `desktop_server.db_writes` 35 % | unavailable | — |
| Quiet spawns | 0 | 45 | 31 in 35 s | README:401-402 |
| Quiet store opens | 0 | `server_idle` 1, `desktop_server` 2 | unavailable | — |
| SQLite write-lock wait | "no regressions" | no budget key (sampled only) | unavailable | desktop_latency.py:743 |

  The only echo budgets that kept 16 ms are the two `*_action` rows, which time a synchronous state check and no frame. Every row that ends in a drawn frame was loosened 19× to 156×.
- Do the measured paths still exercise the shipped UI? No. The deleted measurement drove `AtlasView` / `AtlasStore`. Since then #2173 renamed them, #2174 rebased Waiting on Machine state, #2177 removed the legacy repository windows and ~75 RPCs, #2180 moved checkpoint answers into a docked reply, and #2185 added the changes/files/workflow/pages/shell companions. The "wire-28 release baseline" describes a client at revision 28; HEAD is 35 with `MIN_REVISION` 35.
- Smallest check: `uv run python scripts/benchmarks/desktop_latency.py --native --runs 1` on a display host reports each trial as failed; `git grep -n DesktopLatencyMeasurement swift/` returns nothing.

### [P2] `steer.send` runs once only while the Machine still remembers the answer

- Claim: A steer has no identity of its own. Exactly-once rests on `command_answers`, which is written in a second transaction after the steer is saved and is kept 24 hours. (a) Mobile keeps an unconfirmed steer on disk with no expiry and its Resend reuses the request ID; resent more than a day later, the steer is delivered twice. (b) A server exit between saving the steer and recording the answer, followed by Desktop's automatic 60-second resend, runs it twice. (c) Desktop's Work composer cannot resolve an unknown outcome at all: the request ID is discarded, the draft is cleared, the body survives only in a one-line receipt, and retyping sends a second steer.
- Evidence:
  - `rust/loopflow/src/lf/commands/write.rs:459-474`: `SteerSend` calls `send_steer(target, body, *delivery, origin, steering)`; `key` is unused. Compare `WorkAttend` at `:412-415`, which passes `key` into the same transaction.
  - `rust/loopflow/src/server/answers.rs:125` then `:147-158`: run, then `record_command_answer`; a failure there logs "a repeat runs again".
  - `rust/loopflow-storage/src/sqlite/command_answers.rs:10`: `ANSWER_LIFETIME_SECONDS = 24 * 60 * 60`.
  - `swift/LoopflowMobile/SessionTranscriptStream.swift:391-396` persists `PendingSessionSteer`; `swift/Loopflow/Views/Chat/SessionChatModel.swift:818-826` resends under the original ID.
  - `swift/LoopflowMac/Work/LiveWorkTransport.swift:278-295`: resend across a lost link for 60 s.
  - `swift/LoopflowMac/Work/WorkSessionComposerView.swift:125-139`: `requestID: UUID().uuidString` inline, `.unconfirmed(text)`, then `clear()`; `:349-350` renders it with `lineLimit(1)`.
- Status: VERIFIED-BY-READING for the client paths and the two-transaction order. INFERRED that `send_steer` has no other dedupe (I did not read its body).
- Smallest check: in `rust/loopflow/tests`, send `steer.send` under key K, delete K from `command_answers`, send again, and count rows in `steers`.

### [P2] Mobile Undo can lose to the change it undoes, and queued taps replay with no time limit

- Claim: `PendingChanges.make` starts an independent task per change and retries a lost link forever. Complete then Undo during a blip leaves two retry loops; the newer one has the shorter backoff, so `work.reopen` tends to arrive first, is refused or does nothing, and `work.complete` then lands. The Task ends completed after the person undid it. Separately, a tap made before the link dropped is sent whenever the link returns, however much later, as long as the app stayed in memory. Desktop bounds the same resend at 60 seconds for this stated reason.
- Evidence: `swift/Loopflow/Services/PendingChanges.swift:108-113` (task per change), `:154-169` (no deadline, backoff restarts at 250 ms per change); `swift/LoopflowiOS/TaskListView.swift:107-115` (Undo notice posted before the answer, calls `change(.reopen…)`); `swift/LoopflowMac/Work/LiveWorkTransport.swift:276-277` ("A later resend could replay a click the person has long moved past").
- Status: VERIFIED-BY-READING on the client. INFERRED for how the server answers `work.reopen` on Work that is still open.
- Smallest check: a `PendingChangesTests` case with a `send` that fails both writes with `ServerLink.disconnected` once, then records arrival order.

### [P2] Any Session's activity republishes the whole Desktop projection and rewrites the snapshot file

- Claim: `WorkStore.projection` is one observed value replaced on every changed fleet frame. `MachineState` embeds each Session with its `usage`, so token counts from one streaming Session change the frame, and every view reading `store.projection` (15 files, 66 reads) is invalidated, including the sidebar and Outliner for unrelated Work. Each such frame also re-encodes and atomically rewrites the entire `desktop-snapshot.json` (Work tree plus all Machines), awaited inside the feed loop.
- Evidence: `swift/LoopflowMac/Work/WorkStore.swift:832-843` (merge, whole-fleet `!=`, rebuild, `saveMachines`), `:875-896` (`projection = next`); `swift/LoopflowMac/Work/DesktopSnapshotCache.swift:51-63`; `rust/loopflow-model/src/contract/session.rs:36` (`pub usage: TokenUsage`); the server coalesces to at most one frame per cooldown of up to 1 s (#2164 notes).
- Status: INFERRED. Untraced: whether `usage` inside `machine.state` moves per provider response or is rolled up less often, and what the invalidation costs in frames. With the native measurement gone there is no number.
- Smallest check: subscribe to `machines.state` on a copied store while one Session streams and count frames per minute; in `WorkStoreTests`, publish two states differing only in one Session's `usage` and count `sidebarEntries` evaluations.

### [P3] Session wire DTOs decode leniently on both sides and still carry Wave-era fields

- Claim: `SessionRecord` (returned by `session.ls`) has twelve `Option` fields with no `deserialize_with = "Option::deserialize"` in Rust and `decodeIfPresent` in Swift, so an absent key reads as nil instead of failing. `WorkLinkTarget` does the same for six fields. Swift also keeps a legacy tagged-`work` decode path and `wave_id`.
- Evidence: `rust/loopflow-execution/src/ops/session.rs:392-420` (`transition`, `preview`, `primary_scope`, `availability`, `program_status`, `agent_process_id`, `workspace`, `wave_id`, `work_path`, `provider`, `account`, `model`); `swift/Loopflow/Models/SessionRecord.swift:462-496`, `:146-147`; `rust/loopflow/src/lf/commands/open.rs:93-102`; `swift/Loopflow/Models/WorkLink.swift:78-83`; also `swift/Loopflow/Models/TaskWork.swift:172-173`.
- Status: VERIFIED-BY-READING.
- Smallest check: decode `tests/fixtures/dto/sessions.json` with `provider` removed in both languages and expect a failure.

### [P3] Attendance rolls back with a misleading notice when the server restarts mid-write

- Claim: The resend loop retries only `lostLink` errors. If the first attempt reached the server and the reconnect meets a missing socket, `ServerWatchUnavailable` is treated as a refusal: Desktop reverts the row and posts "Attend · Loopflow server socket is unavailable", then flips back when the next reading shows the write landed.
- Evidence: `swift/Loopflow/Services/ServerLink.swift:66-79` (`lostLink` does not include `ServerWatchUnavailable`); `swift/LoopflowMac/Services/ServerClient.swift:323-325`; `swift/LoopflowMac/Work/WorkStore.swift:620-634`.
- Status: VERIFIED-BY-READING. Likely to be seen during the cutover install itself.
- Smallest check: a `LiveWorkTransportTests` case whose second attempt throws `ServerWatchUnavailable`.

### [P3] Smaller items

- Saved creations from before revision 31 cannot be recovered or checked: `CreationSubmissions.save` compares the old payload with a freshly encoded one and throws before `creation.get` is asked, and `reconcile` refuses the version (`swift/Loopflow/Services/CreationJournal.swift:60-68`, `:122-124`). The previous allowlist accepted 15, 18 and 30. VERIFIED-BY-READING; affects only a phone holding such a file.
- `lf machine ready` lists every person-addressed checkpoint in the state (`rust/loopflow/src/lf/commands/machine.rs:146-149`); Desktop and Mobile also require `status == .waiting` (`swift/Loopflow/Services/CheckpointReply.swift:30-32`). Held Work with a checkpoint shows in the CLI and not in the apps. INFERRED (did not read `work_status` for the held case).
- Desktop preference writes are queued and nothing awaits them at quit: `flushPreferences` (`WorkStore.swift:104`) has no caller outside tests, and `applicationShouldTerminate` (`LoopflowApp.swift:54-71`) waits only for relays. #2164 named this as a known limit.
- Live-tail frames are decoded on the main actor (`swift/Loopflow/Views/Chat/SessionLiveTailController.swift:84`), as is Session continuity (`SessionContinuityController.swift:66`). Payloads are small.
- An unconfirmed attend with known owners stays shown until an owner's reading changes (`WorkStore.swift:865-870`); the server sends no frame for a clock-only change, so an idle Machine can hold the unconfirmed value for a long time.
- Desktop and Mobile never send `work.update`; there is no optimistic rename or edit to audit.

## Verified sound

- **`work.attend` binds its key in the write's own transaction.** `rust/loopflow-storage/src/sqlite/work_local.rs:36-67`, `migrations/work_attend_receipts.sql`. Test: `a_retried_attend_leaves_a_newer_one_standing` (`work_local.rs:231`).
- **A repeated key returns the first answer and runs nothing; a different body under the same key is refused; an unknown outcome is not remembered.** `rust/loopflow/src/server/answers.rs:101-123`, `:146-147`. Test: `a_repeated_idempotency_key_returns_the_first_answer_without_running_again` (`answers.rs:194`).
- **Body-identified writes refuse a key, and Swift sends none for them.** Server `rust/loopflow/src/server/service.rs:1195-1199`; catalog `Replay::Body` on `run.admit`, `run.answer`, `work.create`, `workspace.file.save`, `config.edit` (`catalog.rs:254-299`); Swift `RegistryQuery.swift:201-206`. Swift never sends `workspace.file.save`, and `config.edit` goes out as a server operation without a key.
- **Every operation kind Swift encodes exists in the catalog.** Compared the 90 `TaggedFields` kinds under `swift/` with the 118 catalog rows; none is missing server-side.
- **`work.create` request shape is unchanged from revision 31 through 35**, so replaying saved bytes is safe. `git show <rev>:rust/loopflow/src/lf/commands/write.rs` at eb57df9675, c777cc5592, cf91151ec1, 06ccc8e055 and HEAD all show `creation_id, parent_id, title, request, flow, session_id, run`. `CreationLookup` keys match `CreationReceipt` (`rust/loopflow-storage/src/sqlite/creation.rs:12-31`, `swift/Loopflow/Services/CreationLookup.swift:19-39`), both strict on nullable keys; fixture `tests/fixtures/dto/creation_lookup.json` was updated in #2182.
- **Creation recovery asks before it resends and never sends concurrently.** `CreationJournal.swift:111-130` (`active` set claimed before the first await, `creation.get` first, resend only on `continue`).
- **Checkpoint answers are first-wins by step and generation, and a lost reply becomes a readback, never a blind resend.** `CheckpointReply.swift:70-117`, `:148-162`; server comment and `Replay::Body` at `catalog.rs:259-263`. A readback that names another checkpoint is rejected (`:104-107`).
- **Chat steer resend is explicit and reuses the original request ID on both clients.** `SessionChatModel.swift:818-826`. Tests: `explicitResendAfterRelaunchReusesOriginalRequestAndNeverAttaches`, `rejectionRestoresDraftButLostReceiptStaysPendingAndFollowsDeliveryAfterResend` (`SessionTranscriptStreamTests.swift:497`, `:640`), `hostReceiptSettlesAnUnconfirmedRequestWithoutResending` (`SessionChatModelTests.swift:507`).
- **An attend refusal restores the prior pending change and the prior navigation only if the person has not navigated since.** `WorkStore.swift:626-633`.
- **A second attend click cannot overlap the first.** `WorkStore.swift:572`, `:598`.
- **A clock-only change sends no frame.** Test: `machine_clocks_do_not_emit_frames_but_changed_evidence_does` (`read_stream.rs:1853`).
- **Large readings are decoded off the main thread.** Transcript pages `@concurrent` (`swift/LoopflowMac/SessionTranscriptStore.swift:268-272`); Mobile Tasks via `Task.detached` (`RemoteTaskObservation.swift:52`); Desktop fleet and Work tree in a nonisolated stream task (`LiveWorkTransport.swift:297-332`); projection rebuilt in `Task.detached` with a generation guard (`WorkStore.swift:875-884`).
- **Six Session panes share one fleet subscription; Chat/TUI toggle does not resize the PTY.** Tests: `sixWorkPanesUseOneFleetSubscription` (`ServerClientTests.swift:159`), `chatToggleDoesNotResizeSurface` (`GhosttyModifierInputTests.swift:19`).
- **Draft handoff does not clobber newer typing or another seat's draft.** Edit and reading counters guard each reply (`SessionContinuityController.swift:147-155`, `:241-248`); an empty local composer never clears the other seat's draft (`:94`).

## Gaps

- No measurement of any kind was taken; the hard rules forbid builds and the native harness is gone. Every latency statement here is either the repo's own prose or absent.
- I did not find the Step 5D per-metric results. The fb32aa workspace no longer exists under `~/.lf/workspaces`, and `gh pr view 2164` comments hold no numbers. If a `measure.html` survives elsewhere, the table's "unavailable" cells should be filled from it.
- Not traced: which `store_revisions` domains `run.pause`, `run.continue`, `work.auto` and `work.complete` advance; the body of `send_steer`; how `work.reopen` answers for open Work; how often `usage` in `machine.state` changes.
- Not audited: `OwnerProtocol` terminal frames, the Rust-side DTO fixtures under `rust/loopflow-execution/tests/fixtures/dto/server/` beyond confirming they moved in #2180, #2184 and #2182, docs and skills for references to removed operations, and whether `scripts/check_repo_rules.py` is meant to catch the lenient `Option` fields.
- `DTOFixtureTests` / `ContractFixtureTests` were not read; I cannot say which revision 33–35 shapes have a Swift round-trip beyond the fixture files that changed.
- A write has no deadline by design. A server that holds the socket open and never answers leaves an attend in `.sending` with the toggle disabled; I did not establish whether anything other than three stalled bounded reads closes that link.
