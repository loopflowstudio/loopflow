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

- Pass 11 `ba1a771eeb` binds retry windows, incoming checks and delivery cursors to the current carrier destination. List, search, show and the Session hook read matching status.

- Pass 12 `4e83194d10`: served memory saves share the CLI deadline. Hub reads settle before publication, and refusals stay queued for the next sync.

- Pass 13 `403ba8f421` keeps served and stdio Memory watches polling until the last one closes, bounds each automatic Git turn, and joins the hub's incoming check at launch.

## Next: pass 14, hub retries on the Machine clock

Pass 13 delivered what it planned (live watches, bounded Git turns, hub join at launch). The pass 13 concept review found one in-scope gap: a hub change refused or unsent while Memory is open gets no automatic retry once the panel closes, unless a local Task claim or another command triggers an exchange. Git already retries from its cursor lag on the maintenance tick (`server/maintenance.rs` → `plan_git::exchange_unowned`, selecting through `active_plan_repository_paths`, which looks past the Git cursor even after the last note retires). The hub has no counterpart.

Decision for ship-review: a saved hub change retries on the maintenance tick with Memory closed (review option 1a). Passed over 1b (retry only when Memory reopens or `lf memory sync` runs): it leaves a retired note in the other Machine's future Sessions until someone returns to the checkout.

Build:
- Select repositories with a configured hub destination and changes past its scoped `sent_seq`, or no cursor yet for that destination (a server stopped during the first send). Repositories with nothing queued stay idle, so historical checkouts make no hub traffic.
- On the existing maintenance tick, run the bounded hub exchange for each (`plan_hub::exchange_to` under the carrier lock), rechecking destination and cursor under the lock. Reuse the hub's publication backoff so a refusing hub doesn't stall other repositories or incoming checks.
- Acknowledgement advances the cursor and drops the repository from the next selection; a lost reply resends and applies idempotently. Clearing the destination stops its checks and keeps the note.
- Test: retire the last note in a hub-only checkout while the hub refuses, drop every watch, restore the hub, advance the maintenance tick, and assert the receiver's active list loses the note with no Memory open or sync on the sender. Check the selector with `EXPLAIN QUERY PLAN` at 10,000 Tasks.

Teaches: whether the saved queue alone keeps both carriers converging, which is the last automatic path the review names.

## Ship review

- Pass 13 delivered the first published note to an already-open served watch at the next minute check. The stdio replay took 58 seconds from publication. Both began with empty follower clones. A held Git transport timed out and the same maintenance pass checked the second repository. The first recovered after its retry window. A held hub read yielded a pending launch on timeout and delivered its note to a waiting launch while its own publication was still held. Native Desktop and the physical mini remain for review.
- Pass 13 passed 21 focused Rust checks and the architecture check. Nextest flagged the served search/show fixture for leaked handles in the batch, then passed it in isolation without that flag. The carrier lookup, attempt and settlement SQL used the repository/carrier primary key. The in-memory probe took 56.4 ms median for 10,000 hub lookups and 20,000 writes across 20,000 carrier rows.

- Pass 12 held Git push and the automatic fetch until they reached their deadlines. Both served saves returned local IDs, and explicit retry delivered both notes to a follower clone. The hub fixture read new notes while publication was refused and delivered the queued note on explicit retry. Review the background save and independent hub results on Desktop and the physical mini.
- Pass 12 passed 58 focused Rust checks. One test runner marked a Desktop encoding check leaky; the isolated check passed without that flag. Architecture and migration validation passed. SQLite used the carrier primary key for all three check and publication writes. An in-memory probe took 44.2 ms median for 10,000 write triplets across 20,000 rows.

- Branch CLI replays removed a failed remote, checked a replacement inside the old minute, checked a same-name URL swap and published to both empty replacements. The same remote retained its retry window through an outage, then recovery delivered the note and cleared the notice. Empty search and missing show carried list's notice during the outage. The removal replay kept the local note and cleared the notice from the hook.
- Review showing a new destination as checking until it has its own reading (option 1a in the pass 10 concept review). Desktop renders that status with the nullable unsent count.
- Pass 11 passed 74 focused Rust checks across two runs and 28 Desktop protocol tests. SQLite used the carrier primary key for destination lookup and attempt update. In-memory lookups took 16.0 ms median for 10,000 reads across 20,000 carrier rows.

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
