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
- Pass 7 `ffdbeb2ab6` runs the bounded exchange before new Sessions in unpolled checkouts, with the same cooldown as Memory. The first context includes new Wave and repository notes, and reports failed or partial exchanges.

## Next: pass 8, one catch-up when Memory and a Session open together

Review finding 1 (`scratch/concept-review.html`). The overlap replay: Memory held a gated Git fetch of the first published note; a Session in the same checkout returned in 0.71 s with authored context, no shared note and no stale notice. `poll_owned` (`rust/loopflow-execution/src/ops/plan_carriers.rs:110-137`) returns `ScopeCheck::Recent` as soon as `planning_scope_checks` holds a fresh `attempted_at`, which `begin` stamps before the exchange runs (`rust/loopflow-storage/src/sqlite/planning_scope_checks.rs:77-100`). Launch eligibility also reads `has_active_plan`, which says the repository is scheduled for polling, not that a poll finished.

- Record when an inbound check settles (fetch applied, or failed/partial), separate from the retry stamp. A push alone, including one with zero unsent records, never settles it.
- Launch reuses a settled check inside the retry window; with one in progress, it waits on the repository's Git turn lock (`plan_git::turn`, `plan_git.rs:434-457`) for what is left of the five-second budget instead of starting a second fetch.
- If the budget runs out, the Session opens on local notes with a pending notice ("a check for shared notes is still running"), distinct from the failed and partial notices in `context_block.rs:281-303`. Work selection still happens after the check.
- The provider hook stays local: no Git at compaction or other boundaries.
- Keep pass 6/7 behavior: save catch-up after failure, unsent vs. unfinished-inbound vs. held-for-missing-Work stay three different readings.
- Test (`rust/loopflow/tests/context_launch_tests.rs`): a fetch gate held by Memory; release once within the budget (first hook block includes the note) and once after it (first block has the pending notice, next Session has the note); plus a failed/interrupted overlap where the retry stamp must not read as a settled clean check.

Teaches whether one repository-exchange owner is enough, or whether the poll needs its own settled record too.

## Ship review

- Review the five-second launch check (option 1a), including waiting on a check Memory already started (pass 8, open question 1a in the review). The headless replay across two follower clones covered shared Wave and repository notes, an unavailable remote, a suppressed retry, and a fresh Machine. A 25-second stalled Git helper returned local context and the stale notice in 7.92 seconds including CLI and provider startup.
- Pass 7 passed 29 focused Rust tests and the architecture check. In-memory SQLite used the carrier primary key and read 10,000 repository statuses in 4 ms across 20,000 carrier rows.
- Review the offline-mini notice in the Session and in Desktop Memory, and the catch-up-on-save choice (option 1a in [the concept review](concept-review.html); 1b would leave catch-up to the next sync, keeping the notice visible longer).
- The 10,000-Task SQLite fixture read repository-wide waiting counts in 4 ms median using the covering memory index and indexed owner lookups. The periodic retry used the Git carrier's scoped change index.
- In the isolated CLI replay, the text list reported one unsent retirement while Git was offline and cleared it after exchange. Pass 6 passed 37 focused Rust tests and the architecture check. The stalled-transport replay returned in 5.11 seconds, then 83 ms on the next list with one Git transport launch across both. The eligibility query took 1.09 ms median with 10,000 completed Tasks and 10,000 retired notes in the selected repository, and 0.003 ms for an empty repository beside it.
- Live Desktop and the physical mini replay remain for ship review. The served subscription and two-clone hook replay passed headlessly.

## Publication

The Git plan ref stays the publication path for the mini. Retirement stops future prompt inclusion after exchange; it cannot recall a revision already in Git history, on a peer, or in a Session receipt.

## Deferred findings

- **Read delivered memory from Session history.** `lf session usage --context` should read hook receipts. Needs: which recorded boundary the command describes (start vs compaction vs refresh), a receipt link per boundary (identical blocks share a receipt today), and separating inline, referenced and actually-read text. Counting `lf memory show`'s newest text would credit an earlier launch with later edits. Separate Task.
