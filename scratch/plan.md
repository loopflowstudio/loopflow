# LOO-1145 Work memory

"dont worry about old data" and "we just have this machine and my mac mini and the mini can just follow us" (Jack, 2026-12-01).

"is this particulae feature being dramatically overegineeted" / "with way too complex a distributeed ysts approach" / "the 99% cass is you have a laptop and an always on shed and some occasional temporary machinea" (Jack, 2026-12-02).

Record memory in the Machine's SQLite planning store. Every repository carries its Wave registrations, Task issue links and memory through `refs/loopflow/plan/<machine>` and the configured hub, as other planning records travel. Trackerless repositories also carry their Projects, Tasks and comments. A follower adopts the sender's Wave ID. Renames keep the ID. The mini follows this Machine.

## Built (compressed)

The branch is the pass 4 feature on the existing plan exchange: `work_memories` storage and migration, `lf memory` (add, list, show, search, edit, retire, promote, sync), context inheritance into launches and the start hook, Wave and Task skills writing through `lf memory`, the Desktop Memory panel, Task issue links, and the carrier scope that lets tracker-connected repositories carry Loopflow-only records. One send follows a save; the existing poll and hooks do the rest.

Passes 5-22 were reverted in the compress: per-destination retry windows and cursors, saved hub schedules, fetch-URL pinning, destination rechecks under locks, launch-time bounded exchanges, live watch polling, Session-bound ambient scope (pass 21), context inspection by selected Work (passes 19-20), Work-ID context refresh (pass 5) and promotion destinations (pass 22). Notes whose Wave or Task has not reached this Machine stay out of reads until it arrives; nothing counts them.

Focused checks after the compress: storage `work_memories`, `loopflow --lib memory` (4, including the served watch and memory DTO schema), and `integration context_block memory` (9) passed. Build needs `LOOPFLOW_MIGRATION_ORDER` in this shallow checkout.

Simplify pass (from the two concept reviews): deleted `task_issue_links` (both trackers already give a Task the same ID everywhere), `waves.retired_into` (removed Waves resolve through `parent_wave_id`), the note title, the `hook-context-*.json` receipts, `--to-*` promote flags and the `MemoryList`/`relation`/`owners` reading shape; entries now carry `owner_name`, so launch prompts name owners. A leftover Wave `MEMORY.md` is an ordinary document again. Focused checks passed: storage `work_memories`, execution `context_block`/`ops::tracker`, loopflow `--lib memory` and `server::schema`, integration `context_launch_tests::terminal_context`, `context_*`, `wave_lifecycle::`, `documented_commands::`, `served_reads::server_operations_match_their_lf_commands`, `global_commands::context_targets`, `golden_prompt`, Swift `ServerProtocolTests|PendingChangesTests`.

## Ship review

- Desktop Memory panel and a physical mini replay remain unreviewed.
- Promote without a destination moves one step up. A lost reply followed by a retry can move the note twice (pass 21 replay). Pass 22 would require an explicit destination; dropped with the cap.

## Separate work

- A hub-centred exchange (one always-on Machine everyone syncs with).
- `lf session usage --context` reading hook receipts: needs which boundary is counted (start, compaction, refresh) and a receipt per boundary.
