# LOO-1145 Work memory

"dont worry about old data" and "we just have this machine and my mac mini and the mini can just follow us" (Jack, 2026-12-01).

Record memory in the Machine's SQLite planning store. Every repository carries its Wave registrations, Task issue links and memory through `refs/loopflow/plan/<machine>` and the configured hub. Trackerless repositories also carry their Projects, Tasks and comments. A follower adopts the sender's Wave ID and address. Renames keep the ID. The mini follows this Machine.

## Built

- Pass 1 `069105f7ad`: store, Git/hub exchange, nested Wave registrations, sibling worktrees, child-Task context, start hook, Wave removal, Task issue linkage.
- Pass 2 `1269630c50`: two Linear clones converge after offline adds, competing edits, promotion and retirement; carrier status; Wave removal preview.
- Pass 3 `09385f8c15`: Claude and Codex hook with 10,000-byte limit, complete manifests, immutable receipts (inline or referenced); Wave and Task skills curate through `lf memory`.
- Pass 4 `dd7f9bb124`: Desktop Memory panel on the shared live list and add/edit/promote/retire; served save advances the Git plan ref. Indexed memory queries: 19 ms median at 10,000 Tasks with one note each.

## Pass 5 (next): context follows Work IDs; gaps are visible

From `scratch/concept-review.html` (reviewed at `4574830f6d`). Each finding below was reproduced by replay against a build of that commit.

1. **Context delivery selects by Work ID, not name.** Today `ContextDelivery` rereads Wave memory by the saved slug and Task memory by the displayed issue identifier; Wave documents come from the saved slug. Replay: rename `billing`→`payments`, compact → only the repository note; create a new `billing`, compact → the new Wave's note and goal. Fix: carry the Task/Wave ID selected at launch in `WorkBinding`; a managed Session refresh reads its current binding, a bare launch keeps its IDs. At the hook, derive the Task and Wave chain from the bound IDs in one local reading and use those Waves' current addresses for authored goal files. Names stay display-only. A missing authored goal on a mini whose checkout lags the carried rename is reported unavailable. Store failure leaves the turn usable with repository context and a missing-Work indication. Test: start→rename→compact→reuse name, asserting the original note survives and the new `billing` never appears.
2. **Unsent retirement stays eligible for periodic exchange.** Replay: retiring the only note in a repository with no open Tasks or Waves left one unsent record; the maintenance query dropped the repository, and the follower kept the note until `lf memory sync` ran by hand. Fix: the periodic selector also includes repositories with unsent `plan_changes` past the carrier cursor. No memory-specific retry queue; don't poll every repository that ever had a note. Test: one failed send to a local remote, then periodic exchange delivers the retirement.
3. **One completeness meaning across readers.** Three states: available here; known notes waiting for Work (unresolved owners); memory unavailable (read failed). Text `lf memory list` adds carrier status that JSON and Desktop already show. The hook keeps unresolved counts and renders a read failure as a short notice, not a silent null. Repository-wide gaps are labelled repository-wide. The hook stays local (no network). Carrier "unsent 0" means accepted for transport, not applied by the mini; say that.
   - **For review (open question 1, reversible):** an offline mini whose last exchange failed shows the gap **in the Session and in Memory** (1a): the hook appends a one-line staleness notice with the saved notes. Passed over 1b (Memory and the receipt only) because the agent acting on possibly stale notes is the one who needs to know.

Pass 5 teaches whether the binding carries cleanly through bare launches and Desktop-opened Sessions, and whether the notice fits within the hook byte limit.

## Publication

The Git plan ref stays the publication path for the mini. Retirement stops future prompt inclusion after exchange; it cannot recall a revision already in Git history, on a peer, or in a Session receipt.

## Deferred findings

- **Read delivered memory from Session history.** `lf session usage --context` should read hook receipts. Needs: which recorded boundary the command describes (start vs compaction vs refresh), a receipt link per boundary (identical blocks share a receipt today), and separating inline, referenced and actually-read text. Counting `lf memory show`'s newest text would credit an earlier launch with later edits. Separate Task.
