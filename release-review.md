# Loopflow minor release · 15 December 2026

**Hold Step 6.** The frozen build starts recovery and Hub sync before verification. Repository identity repair and inherited instructions during moves also need integrated proof. Frame targets alone do not justify a hold.

v0.16.1 `5a72a434032e081765e27322a1f3b20991c422d6` → Workspace `b185b55efddc395391d8bb66607612ed6c5c2a9e` · Work 4cfbb9 / Step 5E 591524 / LOO-1270. [Combined review](release-review.html) · [Map](tech-map.html) · [Census](tech-map.md) · [11 decisions](tech-topics.html)

GitHub PR snapshot at 13:22 Pacific. “Integrated” means present in this SHA. Every open PR below is outside it. Evidence is static unless explicitly attributed to an earlier rehearsal. Numbered links open the relevant contracts and exact code.

## Seven original Step 5E blockers

| Journey | State at HEAD | Remaining decision or proof |
|---|---|---|
| [Old writers](tech-topics.html#topic:1) | ed2bc9 #2196 integrated. Minimum reader checks depend on markers. None of the 22 additions has one. Tag clients accept an extended ledger. | **Block until excluded.** Inventory direct clients, holders, launchers, timers and old binaries on both Machines. Protocol refusal covers RPC only. Verify the first marked incompatible migration separately. |
| [First boot](tech-topics.html#topic:1) | **Block.** a7874d #2192 open. `server/service.rs:392–397` starts recovery and sync. `docs/dev/cutover-writers.md:126` requires the missing hold. | Prove zero effects on two cold boots per Machine and deliberate coordinated resume in isolation. |
| [Rollback](tech-topics.html#topic:1) | 7dddca #2187 integrated. `scripts/cutover_rollback.py:24–39` includes state, history, installation and hold. | Rehearse paired restore after a one-sided advance, including displaced sidecars, prior marker and real packaged app. Automatic clones omit history. |
| [Shared configuration](tech-topics.html#topic:8) | e11549 #2193 integrated. `config/files.rs:196–200` refuses shared edits. | Confirm Desktop, CLI and Linear leave tracked YAML byte-identical. Check both ends speak 36. |
| [Personal settings](tech-topics.html#topic:8) | 617ca3 #2188 integrated. Per-key fallback replaces bulk import (`config/settings.rs:1110–1129`). | Verify sets, clears, Machine name and precedence. File-only theme remains a known gap, `docs/dev/cutover-settings.md:25–31`. |
| [Optimistic changes](tech-topics.html#topic:7) | 10848e #2189 integrated. `server/answers.rs:119–130` returns a planning fence. | Confirm the first covering owner reading releases previews despite unrelated writes. Mobile retry ordering remains separate. |
| [Latency proof](tech-topics.html#topic:11) | 3e4d2d #2194 integrated. Native instrument restored. Historical measurements used 7caf753489 / protocol 35. | Remeasure the integrated candidate. Missing samples remain unknown. Check actual usability before promoting a target miss to a blocker. |

## Other release risks, in order

1. **Block affected sync.** [8655ab #2195](tech-topics.html#topic:2) open. Earlier copies lost abandonments despite empty queues. A branch rehearsal preserved five aliases and 315 divergent histories through 320 edits. Reconfirm on the combined revision with explicit, private elections. Separately, a lost acknowledgement across v1/v2 page clearing can replay an old title over a newer Hub edit. Reconcile pending pages before that upgrade. v3→4 preserves pages. Check first contact while offline too ([delivery](tech-review/delivery.md)).
2. **Block unverified rental deletion.** [The holdings probe](tech-topics.html#topic:3) misses ordinary dirty files and local-only commits in linked Workspaces. The final copy carries scratch. Inspect every checkout and refuse unknown inventory. No matching fix found. Pre-existing exposure, independent of the two-Machine rollover.
3. **Block affected moves.** [048865 #2198](tech-topics.html#topic:4) open. Scenario 21 lost the Wave steer. `sqlite/steers.rs:834–842` still selects only direct Task instructions. Check retry after partial import and after a lost receipt. Require one continuation and no rewind.
4. **High, verify before release.** [Replay](tech-topics.html#topic:5) can duplicate a steer between its commit and the cached answer. Persist identity atomically. [Tracker lookup](tech-topics.html#topic:6) can acknowledge an edit without enqueuing it on configuration failure. Propagate errors or retain the obligation. Check equal Asana comments separately. No matching fixes found.
5. **High, device check.** [Mobile](tech-topics.html#topic:7) can clear raw input before close, lose a view-owned receipt, or reorder Complete and Undo. Keep uncertain text, reconcile exact stops and serialize dependent edits. [4186a8 #2191](tech-topics.html#topic:10) integrated fresh reopen generations and ambiguous-address refusal. No stale Mobile advance identified. Correct the two obsolete reply spellings before publishing notes.
6. **High, affected routes.** [056341 #2199](tech-topics.html#topic:8) open. One indentation tab displaced 44 valid siblings in the earlier matrix. Isolate the invalid entry and verify selection and fallback. [Page memory](tech-topics.html#topic:9) needs a scope decision on Personal fallback. Same-account Tailscale admission remains unchanged.
7. **Follow up after hands-on use.** Recheck the pre-existing duplicate provider-thread loser before resuming affected Sessions (`sqlite/sessions.rs:2689`, `single_writer_run_session_steer_move.sql:434–438`). Check false arrivals, Mobile Latest and Find, dormant labels and settings visibility. Do not require a new state model to ship.

**Desktop.** Open work includes server budgets fb4007 #2197, navigation fce914 #2200, Terminal/Chat 8f9690 #2201 and checkpoint feedback 19ea41 #2202. Outliner df86a9 was running Desktop QA without a linked PR. Prior offscreen results missed server limits on spawns and opens. Keep <16 ms interactions, <16.7 ms scroll/filter/palette, <100 ms cached tree and ≤1% quiet / ≤5% writing CPU visible. See [all 15 draws](../../scripts/benchmarks/desktop-performance/README.md#protocol-35-release-baseline) and topic 11.

## Short review from this HEAD to the integrated candidate

- [ ] Pin RC SHA and package digests. Check ancestry and `git diff --stat b185b55efd "$RC"`. Match actual commits to each open fix and recheck changed contracts, CLI help, schema and both Swift clients.
- [ ] On disposable copies rerun the 158 and 165 starting ledgers, state and history, migration row comparisons, provider claims, query plans, held boots, interrupted upgrade and paired restore. Verify exact signed DMG, CLI, Mobile and failed Sparkle adoption. Recheck the separate v0.16.1 upgrade path.
- [ ] Reconcile all 18 journeys and four failure cases in the readiness matrix. Prioritize lost admission, racing replies, ancestor moves and offline spend. Compare all three Hub channels through another edit and idle round. Exercise first sync, duplicate receipts, tracker refusals, rental inventory and the 45-Skill routing matrix.
- [ ] Compare release builds against b185b55efd on identical stores, local and delayed routes, six streams, all draws and server budgets. Try foreground/background, handoff, reading position, drafts, selection, checkpoint winner and Undo on devices. Record missing evidence and regressions separately.
- [ ] Return the delta and rehearsal results for explicit review. No switch, live election, rollback, Step 6 approval or contract retirement here.

**Evidence limits.** The [frozen Packages job](https://github.com/loopflowstudio/loopflow/actions/runs/49625606744) succeeded after 3e7d7a #2186. This pass compiled review HTML only. No product builds, tests, private-store access, device trials, service changes, installation or publication. Earlier observations come from 591524 scratch `5e/{review.html,rehearsal.md,tasks/}` and LOO-1270 scratch `readiness/{plan.md,scenarios.md,desktop/plan.md}`. [Four independent reads](tech-review/) informed the ranking. Unreproduced risks remain hypotheses.
