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
- Keep complete entries in the manifest and hook receipt. A later `lf memory show` can return edited text. Reuse a receipt when the hook emits the same block with the same entries again.
- Root-level `MEMORY.md` remains an authored repository document. Wave launch context reads its memory from SQLite.
- `lf session usage --context` still reads assembled system and task assets. Folding in hook receipts needs a definition of which boundary to count when a launch compacts or refreshes its context.
- The Desktop toolbar and Portfolio Wave detail open the same live panel. Search filters the active reading. Promote moves the selected note one step up from its owner. Carrier status describes the repository's shared plan.
- Offline mini with a failed last exchange: show the gap in the Session and in Memory (review option 1a). Passed over 1b (Memory and receipt only). Reversible; marked for ship-review in the plan.
- Context delivery binds Work by ID at launch; names are display-only. A missing authored goal file on a lagging checkout reads as unavailable.
- An authored-only Wave keeps its checkout address for that launch. Registered Work refreshes from its bound IDs.
- Catch-up after a failed exchange: the next save runs a full exchange within the save deadline (review option 1a). Passed over 1b (leave it to the next sync). Reversible; marked for ship-review.
- A Memory read of a repository the periodic selector skips triggers the bounded exchange, sharing its throttle. Passed over polling every historical checkout.
