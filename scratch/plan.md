# LOO-1145 Work memory

"dont worry about old data" and "we just have this machine and my mac mini and the mini can just follow us" (Jack, 2026-12-01).

Record memory in the Machine's SQLite planning store. Every repository carries its Wave registrations, Task issue links and memory through `refs/loopflow/plan/<machine>` and the configured hub. Trackerless repositories also carry their Projects, Tasks and comments. A follower adopts the sender's Wave ID and address. Renames keep the ID. The mini follows this Machine.

## Built

- Pass 1 `069105f7ad`: store, Git/hub exchange, nested Wave registrations, sibling worktrees, child-Task context, start hook, Wave removal, Task issue linkage.
- Pass 2 `1269630c50`: two Linear clones converge after offline adds, competing edits, promotion and retirement; carrier status; Wave removal preview.
- Pass 3 `09385f8c15`: Claude and Codex hook with 10,000-byte limit, complete manifests, immutable receipts (inline or referenced); Wave and Task skills curate through `lf memory`.
- Pass 4 `dd7f9bb124`: Desktop Memory panel on the shared live list and add/edit/promote/retire; served save advances the Git plan ref. Indexed memory queries: 19 ms median at 10,000 Tasks with one note each.

- Pass 5 `ab84ad29aa`, `15f2ade91e`: refresh follows bound Work IDs through Wave rename and reuse, shows repository memory gaps, and retries unsent Git records after the last note retires.
- Pass 6 `917b801fac`: saves recover missed Git edits before clearing the stale notice. CLI and served Memory reads discover the first note after an empty sync through the minute poll's window.

## Next: pass 7 — starting a Session looks for shared memory

Concept review (refreshed against `e403e08f38`) found one in-scope gap. Replay: sync an empty follower clone, publish the first repository note from the sender, start a Session on the follower with its Machine server running. The first start hook emitted authored repository context, omitted the note, and showed no stale notice. Opening Memory first (`lf memory list`) brought the note in under the same ID and the next start hook included it.

- At Session launch, when `has_active_plan` excludes the checkout, run the same bounded exchange Memory reads use (`before_memory_read` / `read_plan` in `rust/loopflow-execution/src/ops/plan_carriers.rs`, sharing the `plan-unowned:<repo>` throttle) before resolving Work and composing the first context block, so a Wave and its notes arrive together. Hooks and compaction keep reading SQLite only; no Git at provider boundaries.
- If the launch check times out, fails, or is suppressed by a recent failed attempt, the first context names the notes as the local copy (reuse the stale notice). On a fresh Machine with no store, the launch passes that result to the hook. `WorkContext.exchange_failed` (`rust/loopflow-execution/src/context_block.rs:354`) is where it lands.
- Session context should reflect a known partial import (fetch succeeded, some records unapplied), as Desktop already does.
- Test through the normal launch entry: empty follower, published note, then remote unavailable. It must fail if only the Memory panel gets the note.
- **Choice for ship review (review option 1a, taken):** the launch waits up to five seconds for the check, then starts with local context and the notice. Passed over 1b (start immediately, check in the background): the first turn would usually miss the note even when Git answers fast.

## Ship review

- Review the launch wait (pass 7, option 1a above).
- Review the offline-mini notice in the Session and in Desktop Memory, and the catch-up-on-save choice (option 1a in [the concept review](concept-review.html); 1b would leave catch-up to the next sync, keeping the notice visible longer).
- The 10,000-Task SQLite fixture read repository-wide waiting counts in 4 ms median using the covering memory index and indexed owner lookups. The periodic retry used the Git carrier's scoped change index.
- In the isolated CLI replay, the text list reported one unsent retirement while Git was offline and cleared it after exchange. Pass 6 passed 37 focused Rust tests and the architecture check. The stalled-transport replay returned in 5.11 seconds, then 83 ms on the next list with one Git transport launch across both. The eligibility query took 1.09 ms median with 10,000 completed Tasks and 10,000 retired notes in the selected repository, and 0.003 ms for an empty repository beside it.
- Live Desktop and the physical mini replay remain for ship review. The served subscription and two-clone hook replay passed headlessly.

## Publication

The Git plan ref stays the publication path for the mini. Retirement stops future prompt inclusion after exchange; it cannot recall a revision already in Git history, on a peer, or in a Session receipt.

## Deferred findings

- **Read delivered memory from Session history.** `lf session usage --context` should read hook receipts. Needs: which recorded boundary the command describes (start vs compaction vs refresh), a receipt link per boundary (identical blocks share a receipt today), and separating inline, referenced and actually-read text. Counting `lf memory show`'s newest text would credit an earlier launch with later edits. Separate Task.
