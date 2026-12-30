# 8511c3 open questions (headless assumptions)

1. **Wire location & protocol revision 59 (irreversible once shipped):**
   - **1a (chosen):** Move `workspace_id` from `Session` onto `SessionStatus` (one canonical place, `session.status.workspace_id`), delete top-level `Session.workspace_id`, and bump server protocol `REVISION` / `MIN_REVISION` `58 → 59` (with `release/unreleased/session-status-workspace-id.md`) so mixed-version laptop + peer Machine pairs fail cleanly at handshake with `incompatible` rather than mid-stream on JSON decode.
   - **1b (rejected):** Keep top-level `Session.workspace_id` duplicated beside `SessionStatus.workspace_id`. Adding `SessionStatus.workspace_id` still requires protocol rev 59 under strict `deny_unknown_fields` / `contractFields`, so duplication buys no compatibility while leaving two wire places for one fact.
2. **Membership rule & write-time path normalization:**
   - Replaced the brief's "persist or cache via `observe::derived`" with a pure SQL `WITH RECURSIVE` ancestor-seek (`session_workspace_sql`) over `agent_sessions.cwd` × live `workspaces.path` (`workspaces_live_path` point seeks, zero scans), shared by `machine_sessions` and `SessionSummary` (`read_summary`).
   - Normalize real `cwd` paths outside the SQLite lock via `canonicalize_with_missing_tail` (with trailing-slash strip fallback for synthetic test paths) at Session creation/relocation boundaries, and strip trailing slashes on `workspaces.path` writes. Pre-existing open Sessions written through macOS symlinks before this PR may read `workspace_id: null` until restarted or relocated (no backfill migration).
3. **Nested git repos:**
   - Accepted divergence from the old `git::worktree_root` rule: a `cwd` inside an unregistered nested git repository beneath a live Workspace maps to the outer Workspace (the old git rule returned `null`).
4. **Cross-bound Workspace Sessions & ordering in Desktop:**
   - `WorkTreeProjection` indexes all Sessions on a Machine by `workspaceId` (across both `work.sessions` and `unboundSessions`), so an unbound chat Session running inside a bound Workspace (or vice versa) appears on that Workspace's page rather than being filtered out by `workId`.
   - On a bound Workspace page, own-Work Sessions sort ahead of cross-bound/unbound Sessions, and `primarySession(for: workId)` promotes to index 0 when present in that Workspace so opening a Workspace mounts its primary conversation first.

5. When multiple Machines report primary Sessions for a Work, choose the first live primary among the page’s actual Session addresses. A peer that sorts first must not displace the local primary.

6. The Desktop index assumes a Machine lists a Session once, either unbound or under one Work. The store partitions rows that way. For duplicate addresses in a malformed frame, keep the first report. Use the existing SQLite WorkId decoder in machine_sessions. Malformed stored IDs still fail the read, with a SQLite conversion error instead of InvalidData.
