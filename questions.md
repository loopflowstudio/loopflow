# Open Questions & Assumptions (LOO-1259)

Reversible choices made during headless kickoff (marked for review in `.lf/scratch/plan.md`):

1. **Direct provider spawn from `terminal_holder` vs thin `lf` launcher inside PTY** (reaffirmed by concept review 2: the launch becomes a `ProviderLaunch` value with stdin/stderr/lifeline paths)
   - **Chosen:** Direct provider spawn from `terminal_holder` rev 5 (adding optional `stderr_path` and `lifeline_path` to `Launch`), removing `lf` from inside the held PTY altogether.
   - **Assumption:** Codex's existing FIFO lifeline (`attachment.lifeline`) opened by `terminal_holder` in `pre_exec` keeps `codex app-server` alive across Machine server restarts, and holding the server's Session lock across `holder.start()` → `record_agent_process_identity()` avoids any `reap`/hook race.
   - **Reversible:** If a platform quirk surfaces during Pass 1 (e.g., an unexpected provider needing runtime Rust post-fork setup), a minimal single-purpose `lf holder exec` helper can be introduced without bringing back `lf resume` argv re-exec.

2. **Deleting `ServerOperation::SessionStart` and extending `ServerOperation::SessionContinue`**
   - **Chosen:** Delete `session.start` (arbitrary `argv`) and add nullable `env` + `placement` to `session.continue`, updating `swift/Loopflow/Services/ServerProtocol.swift` (passing `nil` for both).
   - **Assumption:** No external client depends on `session.start` (verified: Swift only sends `session.continue`; Desktop shells use `task.shell.start`; only `transport.rs` and `transport_tests.rs` sent `session.start`).
   - **Reversible:** Keeping a separate narrow `session.start` without `argv` is straightforward if `SessionContinue` should stay untouched in Swift.

3. **Replay retention — decided (a) on 2026-12-04 (moved to LOO-1264)**
   - Both prompts (`manifest.process`) and context breakdowns (`--context`/`--instructions`) share `history.db::session_history`'s 90-day retention window while `turns` stay permanent, dating removal of the legacy `runs/` reader.

5. **Environment per door — now taken (b), for ship-review (concept review 5, 2026-12-04).**
   - (a) shell opens carry the shell's env was taken at kickoff, but as built only the first start had a shell: wake, recovery, credential restart and a later Desktop open switched to the Machine's silently, and server-side lookups (Pi's `PI_CODING_AGENT_DIR`) used the server's. (b) Always the Machine's: drops `env` from the wire; shell-only variables stop reaching work sessions. (c) Remember the first open's env: secrets at rest, passed over.

6. **One PR or three — decided (b) on 2026-12-04**
   - LOO-1259 ships Pass 1 (direct launch + unified settlement + launch lock) and Pass 4 (shared framing, slim `Hosted`, scoped docs). Pass 2 (SQLite-only captures) filed as `LOO-1264`; Pass 3 (`process/` merge + `dispatch.rs`/`lifetime.rs`) filed as `LOO-1263`.

4. **Offline `scripts/context_ablation.py`**
   - **Chosen:** Exclude from LOO-1259 scope (continues working on historical `$LF_HOME/runs/` directories).
   - **Reversible:** Easy follow-up to read `history.db::session_history` directly if still actively used.

7. **Provider launch handoff**
   - Keep argv and environment as OS strings in the launch value so the local path can preserve non-UTF-8 shell values.
   - Claude's first message uses a mode-0600 temporary file under `$LF_HOME/tmp/` in the CLI runner. Opening its descriptor lets the runner unlink it immediately. The holder pass will place its file beside the terminal's receipts.

8. **Holder descriptor setup.** Reuse `ProviderLaunch::into_command` to open the prepared paths in the holder before fork. Only the child clears close-on-exec for the FIFO writer. The holder drops its copy as soon as spawn returns.

9. **Antigravity wake on pre-upgrade terminals (concept review 3, Q1) — taken (a), for ship-review.** Rev ≤4 holders have only atomic `Cycle`; with `lf` gone from the PTY nothing can claim the replacement's authority between reap and exec. (a) steer waits for next turn, reopen restores wake; (b) close+reopen in a new terminal; (c) keep the in-PTY launcher for old terminals. (a) matches the recorded "no old-peer support" direction and is transient. Revises a plan "must survive" line that came from the kickoff, not from the brief.

10. **Item 7 reversed:** `ProviderLaunch` env becomes strings (one launch type on the holder wire); bare chat loses non-UTF-8 env passthrough.

11. **Concept review 4 (2026-12-04) settled the two Pass 1 counterexamples** with no migration. The server mints an `LfProcessId` for each start and claims through `attach_in`, staying the holder until `Started`. `Started` then writes `attached_pid`/birth for all five harnesses, and writes the agent identity only when `Prepared.remote` is `None`. The stretch of the `LfProcessId` name is visible in the plan's step 2b.1.
12. **Resolved 2026-12-04:** item 3 → (a) 90-day retention for prompts and context breakdowns (carried to `LOO-1264`); item 6 → (b) split into three Tasks (`LOO-1259`, `LOO-1264`, `LOO-1263`). Unblocked to resume `build` at Pass 1 server cutover.

13. **Pass 1 sequencing.** Prove the minted claim and holder handoff against the real holder fixture before switching `session.continue`. Include the holder's PID and birth in the reaper's saved-image comparison because the attachment token stays the same during this handoff.

14. **Served start routing.** Route even a live CLI work Session through `session.continue`. SQLite binds a terminal while the provider is preparing, so a terminal ID alone cannot tell a second opener that the registry can serve its view. The server checks both under the launch lock.

15. **Start worker capacity.** Allow four concurrent served starts on the existing 12-thread blocking pool. Preparation may need another worker for checkout or a provider callback. The permit stays with the blocking start through cancellation.

16. **Keep the PTY through wake on the `End` connection.** Closing that connection releases an ended PTY if no replacement started. The holder keeps the previous exit in its inventory during the gap, and the server records which holder request owns the new exit receipt. A server that dies between preparation and spawn can leave a receipt for a child that never started.


17. **Progress delivery.** Keep a bounded queue per continue request and pass short, plain display text to all viewers. Desktop uses its existing status socket until the relay attaches. Remote Machine requests carry no terminal environment or placement even though SSH reaches the same Unix socket.

18. **Local launch lock.** Keep the one owned flock through prompt and provider admission on bare resume. The CLI passes the file directly and drops it at spawn. CLI options and provider configuration carry no lock.

19. **Legacy receipt cleanup.** LOO-1265 tracks removal of the compatibility reader after pre-direct-launch holders have drained.

20. **Rename `session.continue` → `session.open` (concept review 5, finding 3).** Taken headless; the wire has no stability promise and Rust and Swift ship together. Alternative: keep the name; passed over because this PR already edits the Swift case, fixture and schema for the operation.

10. **What a work session's environment holds (concept review 6, Q1) — taken (a), for ship-review.** The server starts at login without shell startup files: `HOME`, a repaired `PATH`, Loopflow's variables. Docs now say so. (b) have the server read the login shell's environment at startup (own Task; needs a deadline/fallback); (c) shell opens pass shell variables again (restart surprise returns). Affects shell-exported API keys, per-shell `CLAUDE_CONFIG_DIR`/`CODEX_HOME`, `nvm`/`mise`/`direnv`.

21. **Wake connection.** Send the replacement start over the connection that ended the previous child. The holder returns that connection to request mode before it sends the exit reply. Keeping it through startup preserves the PTY while avoiding a second socket.

22. **Large first-message fixture.** A sample during a slow open put the server in tiktoken’s large-piece merge for a 400,000-character word. The transport proof now sends 400,000 bytes of short lines between the markers and keeps the socket deadline and exact-message assertion.

23. **QA (2026-12-04): recovery starts Sessions whose open failed.** An open that failed with "'claude' is not installed" was started in the background by the server's recovery pass after `claude` appeared and the server restarted. That fits "died without being quit", but the person never saw it start. Left as is; for ship-review.
