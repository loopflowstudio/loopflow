# One simplification pass before landing

Two concept reviews (scratch/concept-review-neon.page.html, scratch/concept-review-fable.page.html) agree the core is right and name what can still go. Make exactly these cuts; add no behavior.

1. Delete `task_issue_links` end to end (table, triggers, `WorkValue::TaskIssueLink`, tracker write hooks, the `task-links/*.json` carrier file, the joins in ancestry). First confirm Linear and Asana Tasks get the same TaskId on both Machines; the reviewers disagree about locally created Asana Tasks. If Asana does differ, delete anyway and note it in the PR body.
2. Delete `waves.retired_into` and `WorkValue::WaveRetiredInto`; a removed Wave's notes are read by following `parent_wave_id` while `retired_at IS NOT NULL`.
3. Drop the separate note title: `work_memories.title`, `--title`, compound `MemoryText`, the omit-keeps/empty-clears rule, Desktop's title field. A note is its text; its first line is the heading.
4. Remove the write-only `hook-context-*.json` receipts (`record_hook_context`, `ContextDelivery.capture_key`, `ContextMemory`/`MemoryDelivery`, the tuple return of `Launcher::hook_reply`). Keep "memory" in the context manifest.
5. `promote` takes the same scope flags as every other verb (`--task/--wave/--repository`); remove `--to-*` and Swift's rewrite of them.
6. Stop skipping Wave `MEMORY.md` by name: a leftover file is an ordinary Wave document.
7. Slim `MemoryEntry`: no `relation` on `show`/unscoped `search`, drop `MemoryList`, resolve owner display names once so launch prompts show names not UUIDs.
8. Remove the stale `waiting_for` assertion (rust/loopflow/src/server/schema.rs) and stale doc lines.

Keep `lf memory sync` and `MemoryReading.plan`.

The migration is unmerged: edit it in place. Update fixtures under tests/fixtures/dto and docs to match. Build the touched crates and run their focused tests. Commit. Do not push, publish, or move the Task. Never pkill by pattern.
