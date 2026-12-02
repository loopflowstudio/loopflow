# LOO-1145 choices

- "dont worry about old data" (Jack, 2026-12-01).
- "we just have this machine and my mac mini and the mini can just follow us" (Jack, 2026-12-01).
- Shared Wave registration stays in LOO-1145. The mini receives the Wave by ID.
- Task notes keep their original owner ID through provider linkage. A carried Task issue link resolves the owner on the follower.
- A removed Wave's active entries follow its surviving parent, or the repository.
- Search defaults to the repository. Scope flags select the same local and inherited entries as list.
- Editing without a title keeps the current title. An empty title clears it.
- Connected Task and Wave sync report carrier failures alongside the tracker result.
- Promotion targets use `--to-task`, `--to-wave` and `--to-repository`; bare promote moves one step up.
- Keep complete entries in the manifest and hook receipt. Reuse a receipt when the hook emits the same block with the same entries again.
- Root-level `MEMORY.md` remains an authored repository document. Wave launch context reads its memory from SQLite.
- The Desktop toolbar and Portfolio Wave detail open the same live panel. Search filters the active reading. Carrier status describes the repository's shared plan.
- Compress (2026-12-02): notes whose owner has not arrived are omitted from reads rather than counted as `unresolved`. Reversible; the rows stay stored.
- Compress: reverted to the pass 4 code rather than trimming HEAD, so passes 5 and 19-21 (Work-ID refresh, context inspection, Session-bound ambient scope) are gone with the transport work. Unqualified `lf memory add` resolves from the checkout and the launch's Work.
