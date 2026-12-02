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
- Pass 8 `8ccdfb455b`: the Git turn owns the retry stamp and inbound settlement. Session launch shares the five-second budget with a running check and reports pending, failed, or partial context from local state.

- Pass 9 `2a8782df05`: the Git turn settles incoming records before publishing. Session startup uses that settlement and the existing retry window. Memory and explicit sync report outgoing failures.

- Pass 10 `c9bd93da23` gives Memory and the Session hook one incoming status. A refused push backs off Git publication while the mini keeps receiving. Explicit sync retries both directions.

## Next pass (11): one state per current destination

From the pass 10 concept review (through `5d34c5ada0`). Observed with the branch CLI in temporary repositories and homes:

- After the only remote failed and was then removed, `lf memory list` showed "Plan: this Machine." followed by "Local notes may be stale."
- After replacing a working remote within the same minute, Memory showed the replacement with zero unsent records and no incoming notice while it held zero plan refs. `lf memory sync` then published there.

Cause: exchange resets the carrier row on a new peer or scope, but a recent repository-wide attempt skips that selection; `IncomingPlan` reads every saved row for the repository; the carrier display gets the current name apart from the saved cursor.

Build:

1. Resolve each carrier's current destination (peer and carried scope) once and use it for scheduling, incoming status and the send cursor. Reuse the existing carrier row, its reset, the transport lock and settle-before-push. Tie the automatic Git attempt window to the selection so a new destination gets its first check inside the old one's window, including a different URL under the same Git remote name. A removed destination drops out of Memory and hook context; SQLite keeps the notes. Config lookup failure reads as unavailable. Same destination keeps its backoff.
2. A configured destination with no matching check reads as "checking", not as caught up and not as the full local queue (review option 1a, recommended). Passed over 1b (show every local change as waiting until the remote answers): its count can drop once the replacement turns out to hold shared records. Reversible; marked for ship-review.
3. `lf memory search` and `lf memory show` (and their served readings) carry the same incoming status as list from the same local read, so an empty search or missing ID reads in context.

Replays: remove the only remote after a failure (no stale notice), replace a remote within the minute (first check runs, then sends), same-name URL swap, reconnect of the same remote (backoff kept, cleared on success), empty search while the remote is down and again after the note arrives. Check the destination-matched status reads with `EXPLAIN QUERY PLAN`.

## Ship review

- The long-lived two-clone replay advanced the poll clock by 60 seconds and applied the next note while the refused push waited to retry. The served Memory reading and the CLI showed the send error and unsent records with no stale notice. Restoring push access and running `lf memory sync` cleared the send. Incoming failure, interruption and unapplied records can appear together. A hub failure still warns, and a partial first hub read reports unapplied records.
- The incoming status read and both carrier writes use the primary key. The in-memory probe took 11.9 ms median for 10,000 status reads across 20,000 carrier rows.
- Pass 10 passed 72 focused Rust tests, the Desktop Memory protocol fixture, migration validation and the architecture check.
- Review keeping the mini's incoming checks on their usual cadence while its own push is refused (option 1a in the pass 9 concept review).
- The refused-push replay put both notes in the first hook block without a stale notice. Memory listed two unsent records and the push error, and explicit sync failed while the remote refused it. The held-push replay opened the Session before the receive hook was released. A successful push still left a broken peer ref visible to the context reading. Pass 9 passed 42 focused Rust checks, the architecture check and migration validation. The carrier read and settlement used the primary key. On 20,000 synthetic carrier rows, 10,000 status reads took 11.1 ms median.
- Review starting a Session once incoming notes are applied while the mini's own push continues (option 1a in the pass 9 concept review). Passed over 1b (wait for sending too within five seconds): the agent gets the same notes either way, and 1b only buys the push more time.

- Review the five-second launch check (option 1a). A gated `lf memory list` fetch delivered the note to the first Session, and failed and interrupted fetches produced the stale notice. A longer `lf memory sync` produced the pending notice, then the next Session saw the note. Each overlap used one fetch. Pass 8 passed 25 focused Rust checks and the architecture check. SQLite used point lookups for carrier and retry state, with a median of 24.7 ms for 10,000 pairs of in-memory reads.
- The pass 7 replay across two follower clones covered shared Wave and repository notes, an unavailable remote, a suppressed retry, and a fresh Machine. A 25-second stalled Git helper returned local context and the stale notice in 7.92 seconds including CLI and provider startup.
- Pass 7 passed 29 focused Rust tests and the architecture check. In-memory SQLite used the carrier primary key and read 10,000 repository statuses in 4 ms across 20,000 carrier rows.
- Review the offline-mini notice in the Session and in Desktop Memory, and the catch-up-on-save choice (option 1a in [the concept review](concept-review.html); 1b would leave catch-up to the next sync, keeping the notice visible longer).
- The 10,000-Task SQLite fixture read repository-wide waiting counts in 4 ms median using the covering memory index and indexed owner lookups. The periodic retry used the Git carrier's scoped change index.
- In the isolated CLI replay, the text list reported one unsent retirement while Git was offline and cleared it after exchange. Pass 6 passed 37 focused Rust tests and the architecture check. The stalled-transport replay returned in 5.11 seconds, then 83 ms on the next list with one Git transport launch across both. The eligibility query took 1.09 ms median with 10,000 completed Tasks and 10,000 retired notes in the selected repository, and 0.003 ms for an empty repository beside it.
- Live Desktop and the physical mini replay remain for ship review. The served subscription and two-clone hook replay passed headlessly.

## Publication

The Git plan ref stays the publication path for the mini. Retirement stops future prompt inclusion after exchange; it cannot recall a revision already in Git history, on a peer, or in a Session receipt.

## Deferred findings

- **Read delivered memory from Session history.** (Finding 3 of the pass 10 review repeats it.) `lf session usage --context` should read hook receipts. Needs: which recorded boundary the command describes (start vs compaction vs refresh), a receipt link per boundary (identical blocks share a receipt today), and separating inline, referenced and actually-read text. Counting `lf memory show`'s newest text would credit an earlier launch with later edits. Separate Task.
