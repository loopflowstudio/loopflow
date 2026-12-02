# LOO-1145 Work memory

"dont worry about old data" and "we just have this machine and my mac mini and the mini can just follow us" (Jack, 2026-12-01).

Record memory in the Machine's SQLite planning store. Every repository carries its Wave registrations, Task issue links and memory through `refs/loopflow/plan/<machine>` and the configured hub. Trackerless repositories also carry their Projects, Tasks and comments. A follower adopts the sender's Wave ID and address. Renames keep the ID. The mini follows this Machine.

## Built

- Pass 1 `069105f7ad`: store, Git/hub exchange, nested Wave registrations, sibling worktrees, child-Task context, start hook, Wave removal, Task issue linkage.
- Pass 2 `1269630c50`: two Linear clones converge after offline adds, competing edits, promotion and retirement; carrier status; Wave removal preview.
- Pass 3 `09385f8c15`: Claude and Codex hook with 10,000-byte limit, complete manifests, immutable receipts (inline or referenced); Wave and Task skills curate through `lf memory`.
- Pass 4 `dd7f9bb124`: Desktop Memory panel on the shared live list and add/edit/promote/retire; served save advances the Git plan ref. Indexed memory queries: 19 ms median at 10,000 Tasks with one note each.

- Pass 5 `ab84ad29aa`, `15f2ade91e`: refresh follows bound Work IDs through Wave rename and reuse, shows repository memory gaps, and retries unsent Git records after the last note retires.

## Ship review

- Review the offline-mini notice in the Session and in Desktop Memory (option 1a in [the concept review](concept-review.html)).
- The 10,000-Task SQLite fixture read repository-wide waiting counts in 4 ms median using the covering memory index and indexed owner lookups. The periodic retry used the Git carrier's scoped change index.
- Focused verification passed 33 Rust tests, 27 headless Desktop protocol tests, and the OpenCode and Pi hook checks. In the isolated CLI replay, the text list reported one unsent retirement while Git was offline and cleared it after exchange. The live Desktop and offline-mini replay remains for ship review.

## Publication

The Git plan ref stays the publication path for the mini. Retirement stops future prompt inclusion after exchange; it cannot recall a revision already in Git history, on a peer, or in a Session receipt.

## Deferred findings

- **Read delivered memory from Session history.** `lf session usage --context` should read hook receipts. Needs: which recorded boundary the command describes (start vs compaction vs refresh), a receipt link per boundary (identical blocks share a receipt today), and separating inline, referenced and actually-read text. Counting `lf memory show`'s newest text would credit an earlier launch with later edits. Separate Task.
