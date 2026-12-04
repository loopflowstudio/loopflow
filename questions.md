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

3. **Replay retention (open, not reversible for expired runs; blocks Pass 2 only)**
   - Today `$LF_HOME/runs/` is never pruned, so `lf history replay` works for any run. Under the plan prompts live in `history.db::session_history` with 90-day retention.
   - (a) 90 days is right, replay is for recent debugging; also dates removal of the legacy `runs/` reader. (b) Keep prompts in a non-expiring table.
   - Recommendation (concept review): (a).

5. **Environment per door (taken: a, for ship-review)**
   - (a) Terminal opens carry the shell's env, other doors use the Machine server's (today's behavior). (b) Always the Machine's: drops `env` from the wire. (c) Remember the first open's env: secrets at rest, passed over.

6. **One PR or three (open, for ship-review)**
   - Brief's "Done when" names direct launch, SQLite captures and the `process/` merge together. Both concept reviews (the second after Pass 1 stopped on a design gap) recommend this Task ship the direct launch and stack the other two as separate Tasks. Plan keeps one Task and cuts passes so a split is a branch cut.

4. **Offline `scripts/context_ablation.py`**
   - **Chosen:** Exclude from LOO-1259 scope (continues working on historical `$LF_HOME/runs/` directories).
   - **Reversible:** Easy follow-up to read `history.db::session_history` directly if still actively used.

7. **Provider launch handoff**
   - Keep argv and environment as OS strings in the launch value so the local path can preserve non-UTF-8 shell values.
   - Claude's first message uses a mode-0600 temporary file under `$LF_HOME/tmp/` in the CLI runner. Opening its descriptor lets the runner unlink it immediately. The holder pass will place its file beside the terminal's receipts.

8. **Holder descriptor setup.** Reuse `ProviderLaunch::into_command` to open the prepared paths in the holder before fork. Only the child clears close-on-exec for the FIFO writer. The holder drops its copy as soon as spawn returns.

9. **Antigravity wake on pre-upgrade terminals (concept review 3, Q1) — taken (a), for ship-review.** Rev ≤4 holders have only atomic `Cycle`; with `lf` gone from the PTY nothing can claim the replacement's authority between reap and exec. (a) steer waits for next turn, reopen restores wake; (b) close+reopen in a new terminal; (c) keep the in-PTY launcher for old terminals. (a) matches the recorded "no old-peer support" direction and is transient. Revises a plan "must survive" line that came from the kickoff, not from the brief.

10. **Item 7 reversed:** `ProviderLaunch` env becomes strings (one launch type on the holder wire); bare chat loses non-UTF-8 env passthrough.
