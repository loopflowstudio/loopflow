# LOO-1145 choices

- "dont worry about old data" (Jack, 2026-12-01).
- "we just have this machine and my mac mini and the mini can just follow us" (Jack, 2026-12-01).
- Shared Wave registration stays in LOO-1145. The mini receives the Wave by ID.
- Task notes need no linkage: Linear takes Loopflow's UUID as the issue `id` and Asana as `external.gid`, so `TaskId::from_issue` gives the same TaskId on every Machine (simplify pass; `ops::tracker::tests::a_created_task_imports_under_its_own_id`).
- A removed Wave's active entries follow its surviving parent, or the repository, by `parent_wave_id`; no separate destination column.
- Search defaults to the repository. Scope flags select the same local and inherited entries as list.
- A note has no separate title; its first line reads as the heading (simplify pass).
- Connected Task and Wave sync report carrier failures alongside the tracker result.
- Promotion takes the ordinary scope flags `--task/--wave/--repository`; bare promote moves one step up (simplify pass).
- Complete entries live in the context manifest; the write-only hook receipts are gone (simplify pass).
- Root-level `MEMORY.md` remains an authored repository document, and a leftover Wave `MEMORY.md` is an ordinary Wave document. Wave launch context reads its memory from SQLite.
- The Desktop toolbar and Portfolio Wave detail open the same live panel. Search filters the active reading. Carrier status describes the repository's shared plan.
- Compress (2026-12-02): notes whose owner has not arrived are omitted from reads rather than counted as `unresolved`. Reversible; the rows stay stored.
- Compress: reverted to the pass 4 code rather than trimming HEAD, so passes 5 and 19-21 (Work-ID refresh, context inspection, Session-bound ambient scope) are gone with the transport work. Unqualified `lf memory add` resolves from the checkout and the launch's Work.

## Ship review (2026-12-02)

After looking at the Desktop Memory panel in a Dev build: "yeah its fine for now. lets file a task in for a comprehensive UI redesign after we figure out the ne wmodel, and make sure this is onthere" (filed as LOO-1206). Then: "otherwise i approve your suggestions and we can proceed to shipping."
