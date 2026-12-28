# Headless Assumptions

Kickoff assumptions 1 and 4 were replaced by the concept review; 2 and 3 stand.

1. **Checkpoint page is derived at read time, not copied onto the checkpoint row** (concept review, replaces the kickoff choice to copy at `park_in`):
   - A checkpoint reads its producer step's `run_steps.page_path` through `json_extract(stop_payload, '$.cursor.producer')` against the `UNIQUE` `lf_process_id`. One owner of the fact, `park_in` untouched, and no recreation of `restore_reopened_work_execution` (it already restores `stop_payload`). Reversible: a copy can be added later with no wire effect.
2. **Recording `page_path` inside `lf page show` via local `SqliteStore` vs adding step metadata to `ServerOperation::PageUrl`:**
   - Chose direct local `SqliteStore` write (best-effort with `tracing::warn!` on DB error) inside `lf page show` when `LF_AGENT_CALLER` or `LF_EXECUTION_ID` identifies an open `run_steps` row. Keeps `PageUrl` wire shape untouched and matches how `graph.rs` already writes `run_steps`.
3. **Strict Workspace containment and compiled HTML filter on write:**
   - Only compiled HTML paths (`scratch::is_compiled_page`, `.html` and not `.page.html`) strictly inside the Run's canonicalized Workspace root (or repo root when `runs.workspace_id` is NULL) are recorded on `run_steps.page_path`. Out-of-workspace or non-HTML files still open normally via `lf page show` without recording a broken checkpoint pointer.
4. **No `Checkpoint.workspace_id`, no protocol bump** (concept review, replaces the kickoff 52 → 53 bump):
   - The Task brief says to "send the checkpoint Workspace alongside page_path". The Machine already sends it: `Workspace.primary_run_id` in `machine.state` and `Run.workspace_id` in `run.get`, both from `runs.workspace_id`. Clients join `workspace.primaryRunId == checkpoint.runId`. The wire schema stays as it is. Reversible: the field can be added later; adding it now and removing it later would cost two protocol bumps.
   - Consequence accepted: a pre-change Desktop or Mobile build keeps fanning a page out across every live Workspace of a multi-Workspace Work until it updates.

5. For standalone Flows, use the checkout root that `graph.rs` saves as `run_attempts.cwd`. This keeps a caller in another checkout from changing what counts as inside the Run. The private Machine demo lives alongside the existing Run admission and waiting helpers in `step4_single_writer_e2e.rs`. Caller isolation is in `page_tests.rs`.

- CI repair uses a shallow checkout of the tested commit followed by a full fetch of main. The canceled checkout fetched every branch and tag, while the migration checker reads only main history.

- Swift CI uses Cargo offline for an exact Rust cache hit. The failed job restored the exact cache and then failed resolving index.crates.io during the CLI build. Cold caches still fetch the locked dependencies.
