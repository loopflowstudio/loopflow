# Headless Kickoff Assumptions

1. **Copying `page_path` onto checkpoint rows at `park_in` (and `restore_reopened_work_execution`) vs joining at read time via `json_extract(stop_payload, '$.cursor.producer')`:**
   - Chose copying `page_path` onto the checkpoint row at `park_in` and `restore_reopened_work_execution` so `waiting_checkpoints_in` and `run_in` stay single-row reads with no read-time JSON extraction or self-join, and finished-then-reopened checkpoints retain their page cleanly.
2. **Recording `page_path` inside `lf page show` via local `SqliteStore` vs adding step metadata to `ServerOperation::PageUrl`:**
   - Chose direct local `SqliteStore` write (best-effort with `tracing::warn!` on DB error) inside `lf page show` when `LF_AGENT_CALLER` or `LF_EXECUTION_ID` identifies an open `run_steps` row. Keeps `PageUrl` wire shape untouched and matches how `graph.rs` already writes `run_steps`.
3. **Strict Workspace containment and compiled HTML filter on write:**
   - Only compiled HTML paths (`scratch::is_compiled_page`, `.html` and not `.page.html`) strictly inside the Run's canonicalized Workspace root (or repo root when `runs.workspace_id` is NULL) are recorded on `run_steps.page_path`. Out-of-workspace or non-HTML files still open normally via `lf page show` without recording a broken checkpoint pointer.
4. **Protocol bump 52 → 53 (`REVISION` and `MIN_REVISION`):**
   - `Checkpoint` uses `#[serde(deny_unknown_fields)]` in Rust and strict unknown-field / required-nullable decoding in Swift, matching recent wire additions (`#2348`, `#2359`) that bump both `REVISION` and `MIN_REVISION` together.
