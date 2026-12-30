# Open choices & assumptions (headless kickoff)

1. **Keep `SessionWorkspace` wire shape unchanged (no `workspace_id` field added).**
   - *Assumption:* No CLI command or Swift client reads `workspace_id` off `SessionRecord.workspace` (Desktop/Mobile use `SessionStatus.workspace_id`, CLI `session show` prints `worktree` + `unavailable`, `ssh.rs` checks `machine_id`). Adding `workspace_id` to `SessionWorkspace` would force a breaking server protocol bump (60 -> 61), Swift mirror updates, and DTO fixture churn for zero consumers.
   - *Reversibility:* Straightforward to add `workspace_id: Option<WorkspaceId>` to `SessionWorkspace` later if a CLI JSON consumer needs it; `SessionSummaryWorkspace` already carries `id`.

2. **Missing directory inside a live Workspace sets `worktree = cwd` (not `ws.path`).**
   - *Assumption:* When `cwd` is a subdirectory `/a/ws/sub` that vanished on disk (even if `/a/ws` still exists), naming `cwd` in `ws: <path> (unavailable: Checkout is missing on disk)` reports the exact missing directory and preserves existing `missing()` behavior; when `cwd == ws.path` (the common case), both are identical.
   - *Reversibility:* One-line swap to `ws.path.clone()` if reporting the Workspace root is preferred over the missing `cwd`.

3. Join workspaces directly on the scalar membership query in the existing materialized page read. Keep this simpler shape if EXPLAIN shows one ancestor lookup and one primary key seek.
