# LOO-1145 Work memory

"dont worry about old data" and "we just have this machine and my mac mini and the mini can just follow us" (Jack, 2026-12-01).

Record memory in the Machine's SQLite planning store. Every repository carries its Wave registrations, Task issue links and memory through `refs/loopflow/plan/<machine>` and the configured hub. Trackerless repositories also carry their Projects, Tasks and comments. A follower adopts the sender's Wave ID and address. Renames keep the ID. The mini follows this Machine.

## Capped: compress to the feature, not the transport

"is this particulae feature being dramatically overegineeted" / "with way too complex a distributeed ysts approach" / "the 99% cass is you have a laptop and an always on shed and some occasional temporary machinea" (Jack, 2026-12-02).

The implement/concept-review loop stopped at pass 21; pass 22 is an unfinished WIP commit. No more passes. `compress` cuts the branch to:

- `work_memories` storage, `lf memory` commands, context inheritance, skills writing through `lf memory`, the Desktop Memory panel.
- Memory records ride the existing plan exchange exactly as other planning records do. Revert transport additions from passes 5-18 and pass 22: per-destination retry windows and cursors, saved hub schedules, fetch-URL pinning, destination rechecks under locks, launch-time bounded exchanges, live watch polling, promotion-destination plumbing. Keep at most one sync on save and one on launch.
- Remove any remaining Wave match/pending/legacy registration code.
- Target: the feature (~2.5k product lines) plus a few hundred lines of carrier change. A hub-centred exchange is separate work.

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

- Pass 14 `1be76c90f8` retries queued hub publication on the Machine clock, including the first send and retirements after Memory closes.

- Pass 15 `5bf6e8f70b` gives served commands and idle maintenance the same due check for queued Git sends, including a checkout with no carrier row yet.

- Pass 16 `292a90c232` resolves the current Git destination before filtering idle checkouts and persists both retry windows across processes.

- Pass 17 `24bc20dc77` pins Git plan reads and writes to `origin`'s effective fetch URL and shares the saved hub publication schedule across processes.

- Pass 18 `bf2729c631` rechecks Git and hub destinations and scope under every transport lock, leaves skipped records queued in SQLite, and releases a waiting Session to read current status.

- Pass 19 `26d5a895da` makes `lf context` resolve Work once and share the hook's local snapshot for notes, Wave goals and incoming notices. An authored-only Wave reports repository scope. Unknown Waves return an error.

- Pass 20 `782104b286` inspects Tasks before checkout, identifies the checkout used for goals, and rejects Task and Wave selectors from another repository.

- Pass 21 `5b65f1d666`: ambient memory and context follow the bound Session in its checkout, and prompt and website guidance point to `lf memory`.

## Ship review

- Review saving an unqualified note to the bound Task from `main` (pass 20 concept review, option 1a). The branch CLI replay bound the Session, saved the note, and read it on a fresh follower clone under the Task. Context read the goal from `main`. A separate replay saw an open list adopt the bound scope in 0.20 seconds. Pass 21 passed 23 focused Rust checks, formatting and architecture validation. The Session lookup used the primary key at 10,000 Sessions and took 10.4 ms median for 10,000 in-memory reads.
- Review showing an unplaced Task's notes and the current checkout's available goals (pass 19 concept review, option 1a). The two-clone CLI replay returned cached Task, Wave and repository notes with the saved outage warning in 201 ms. Git trace showed no fetch, push or remote listing. After sync, the report showed the revised note and cleared the warning. The follower did not create a checkout.
- Pass 20 passed 11 focused Rust checks, formatting and architecture validation. At 10,000 Tasks across 50 repositories, SQLite used indexes for identifier, ID, prefix range and checkout reads. In-memory SQLite took 1.22 ms median for 200 selections and checkout lookups.
- Review returning context inspection immediately with known sharing status (pass 18 concept review, option 1a).
- Two private clones returned identical notes and goals by Wave name and ID. After an incoming failure, the follower returned its cached notes and notice in 0.20 seconds. Git trace showed no fetch, push or remote listing. The same replay checked authored-only and unknown selectors. All 11 focused Rust checks, formatting and architecture validation passed. Desktop and the physical mini remain for ship review.
- Review keeping a waiting note here when its destination is removed (pass 17 concept review, option 1a).
- The pass 18 CLI replay held the Git lock, removed `origin` after the save resolved it, then released the lock. The old ref and cursor held steady, the note was readable locally, and a fresh clone read both notes after explicit sync to the mirror promoted to `origin`. A second Git test changed the URL after the fresh-store fetch and confirmed the old records stayed out of the store. The hub replay held its lock through replacement, then delivered both notes on sync to the replacement store. All 43 focused Rust checks, formatting and architecture validation passed. An explicit Git exchange now makes one extra local URL lookup under the lock.
- Pass 17's private clones delivered through the fetch endpoint with split URLs and Git rewrites. Removing `origin` left the code mirror empty. A fresh clone read the retirement after the URL changed. A fresh CLI received from the hub during the saved send delay, and a fresh server delivered the retirement on its next tick (62 seconds total). The checkout's own fetch and push URLs resolved to the same address. All 49 focused Rust checks and architecture validation passed with the shallow checkout's first-parent migration order.

- Review pausing Git sharing when `origin` is removed (pass 16 concept review, option 1a).

- Review copying the plan to a replaced remote on the next background check (pass 15 concept review, option 1a).
- The clock replay sent the only retired note after replacing origin's URL and kept the caught-up origin quiet. Separate CLI processes shared a refused save's schedule and made exactly one push after it expired. The focused rerun passed all 14 checks. The broader served-read suite reproduced LOO-1177's Session-binding process revision failure, including on a serial rerun.
- At 10,000 completed Tasks over 50 repositories, in-memory SQLite took 0.90 ms median for selection and scoped cursor checks. The selector and queue checks used their respective range indexes, and carrier reads and writes used the primary key. The 100 local Git URL lookups took 1.24 s median on the Machine during the build, so this pass uses Git's config resolution directly.
- Review the Graph picker choice from the pass 14 concept review (`scratch/concept-review.html`, option 1a). Opening another view leaves automatic Git receives to Memory, Session launch and the Work polls. The served turn can still relay due changes from the hub.
- In the private Machine replay, Memory recorded one refused push. With the incoming check due, a served Graph list made no fetch or push. In a second checkout with no carrier row, the Machine clock published the sole retired entry in 60.4 seconds. A fresh clone read the retirement through `lf memory show`.
- Pass 15 passed 47 focused Rust checks, formatting, and the architecture check. The macOS served parity check required a resolved `TMPDIR`. At 10,000 completed Tasks over 50 selected checkouts, the minute selector used indexed plan change ranges and took 0.64 ms median in memory.

- Review the closed-Memory retry (pass 13 concept review, option 1a). The two-Machine CLI replay retired the only note while the hub was unreachable, closed the watch, and let a fresh sender server publish on its first tick. The hub's active list lost the note in 65.6 seconds including setup. The clock fixture covered refusal, incoming reads during backoff, a lost acknowledgement, and clearing the hub.
- Pass 14 used indexed repository and scoped cursor ranges at 10,000 Tasks. The in-memory probe took 20.1 ms median for 1,000 eligibility passes over 50 repositories. Architecture and formatting passed. The combined Rust run passed 48 of 49 checks. The served Session binding fixture saw the process revision advance from 0 to 1 and passed alone under network isolation. LOO-1177 tracks the fixture's overlap with Session recovery.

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

## Next: pass 22 — promotion names its destination; replies name their Work

From the pass 21 concept review (`scratch/concept-review.html`). Pass 21 delivered what it planned (bound-Session scope, `5b65f1d666`, replay `7a7fe1a670`).

1. **Promotion requires the receiving Work (review option 1a, headless choice; marked for ship-review).** Replay: after a promotion's reply was lost (CLI stopped after local commit, push refused), repeating bare `lf memory promote <id>` moved the note again, Billing → repository; a repeated `--to-wave billing` failed with "Promotion must move memory to an ancestor." Change:
   - CLI: one of `--to-task`, `--to-wave`, `--to-repository` is required (`rust/loopflow/src/lf/commands/memory.rs`); `promote_memory` takes a `&MemoryOwner`, not `Option` (`rust/loopflow-storage/src/sqlite/work_memories.rs`).
   - Store: if the destination already owns the active note, return the current result with no new edit; if the note has moved past the destination (destination is a descendant of the current owner), report the current owner without writing; else apply the move if the destination is an ancestor. Retired notes stay retired.
   - Desktop/served `memory.promote`: each promotable row carries its owner's next ancestor from `WorkAncestry`; the action is labelled "Promote to <parent>" and sends that owner. Inherited rows on a Task panel use the note owner's parent, not the panel's.
   - Docs: `docs/work.md` (~776), `docs/agent-api.md` (~198), `docs/surfaces.md` (~161) drop the bare shortcut.
   - Tests: normal promotion; repeat at destination is a no-op success; repeat after a further move reports current owner and leaves it; retired note; Desktop row destination for an inherited note.
   - Passed over 1b (keep the parent shortcut, check owner before retrying): a relative command stays open to the double move after any lost reply.
2. **Replies name their Work.** Replay: `lf memory list --wave billing` and `--repository` returned identical empty JSON; a save returned only `id`. Add the resolved selection (owner) to `MemoryReading` even when empty, and the effective owner to `MemorySaved`; update DTO fixtures under `rust/loopflow-execution/tests/fixtures/dto/server/` and the Swift/Rust fixture tests. Desktop's panel heading reads the same label.

The pass teaches whether one explicit destination removes the retry ambiguity without making Desktop's one-click promote worse.

## Publication

The Git plan ref stays the publication path for the mini. Retirement stops future prompt inclusion after exchange; it cannot recall a revision already in Git history, on a peer, or in a Session receipt.

## Deferred findings

- **Read delivered memory from Session history.** (Pass 10 finding 3, pass 17 finding 2, pass 18 finding 2 and pass 20 finding 3 repeat it.) `lf session usage --context` should read hook receipts. Needs: which recorded boundary the command describes (start vs compaction vs refresh), a receipt link per boundary (identical blocks share a receipt today), and separating inline, referenced and actually-read text. Counting `lf memory show`'s newest text would credit an earlier launch with later edits. Separate Task.
