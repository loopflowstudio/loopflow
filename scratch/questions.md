# LOO-1145 choices

- "dont worry about old data" (Jack, 2026-12-01).
- "we just have this machine and my mac mini and the mini can just follow us" (Jack, 2026-12-01).
- Shared Wave registration stays in LOO-1145. The mini receives the Wave by ID.
- Task notes keep their original owner ID through provider linkage. A carried Task issue link resolves the owner on the follower.
- A removed Wave's active entries follow its surviving parent, or the repository.
- Search defaults to the repository. Scope flags select the same local and inherited entries as list.
- Editing without a title keeps the current title. An empty title clears it.
- Connected Task and Wave sync report carrier failures alongside the tracker result.
- Promotion targets use `--to-task`, `--to-wave` and `--to-repository`.
- Pass 1 puts complete entries in the context manifest. Pass 3 can link to entry IDs once `lf memory show` exists.
- Root-level `MEMORY.md` remains an authored repository document. Wave launch context reads its memory from SQLite.
