# 8511c3 — Carry `workspace_id` on `SessionStatus` so `MachineState` owns Workspace membership

Indivisible change, one PR: move `workspace_id` onto `SessionStatus`, derive it in SQL via `workspaces_live_path` point seeks, bump server protocol revision `58 → 59`, and delete Desktop's first-reading probe logic from #2422.

## Outcome & demo

`MachineState` reports which live Workspace (if any) each Session belongs to on `SessionStatus.workspace_id`. A Desktop Workspace page shows only Sessions in that Workspace from the first frame (preferring the Work's primary Session), watches only mounted panes (`observeSession` opens = 1 on mount instead of N), shows no sibling feed errors or revisit focus races, and reports exact `liveSessions(for: .workspace)`.

**Headless acceptance check (demo):**
1. CLI / MachineState proof:
   ```bash
   lf machine state --json | jq '.machines[].reading.value? // empty | (.works[].sessions[], .unbound_sessions[]) | {id, workspace_id}'
   ```
   Every Session whose `cwd` is inside a live Workspace checkout reports that `WorkspaceId`; a Session outside every live Workspace reports `null`.
2. Desktop proof (headless `swift test`):
   Mount `WorkPage` for a Workspace whose Work has a mounted Session in this Workspace plus sibling Sessions in another Workspace and outside any Workspace:
   - `projection.chatSessions(for: .workspace)` and `projection.liveSessions(for: .workspace)` return only the Workspace's own Sessions (with the Work's primary Session first when present in that Workspace, and own-Work Sessions ahead of cross-bound/unbound Sessions).
   - `fixture.sessionFeedOpens` records exactly `1` `observeSession` open on mount (the mounted pane) and `0` opens for siblings.
   - Moving the mounted Session's `workspace_id` via a `MachineState` push removes its pane and closes its feed.

## Passes

1–4. Built in `208b75b008` with docs in `5df3fbb1ab`. Both query arms seek by path, and Desktop selects a primary only among the Workspace’s Session addresses even when a peer sorts first.

## Verification

- The measured query plan chose `workspaces_live (ended_at=?)` with an ordinary JOIN. CROSS JOIN from ancestors with INDEXED BY workspaces_live_path restores both point seeks. The Rust contract, schema, projection, relocation and query plan checks passed.
- In a temporary LF_HOME, `target/debug/lf machine state --json` distinguished checkout/src from checkout-2. The same subscription reported a Session move and then cleared both IDs on Workspace retirement. The test server and subscription exited. Reproduce with `uv run --no-project python .lf/scratch/subscribe.py`.
- Focused Desktop tests passed for first mount, Retry, move, retained focus, explicit nulls, cached state and two Machines. The iOS Simulator test for opening paused chat and the shared design controls and baseline checks passed. Full suites deferred to gate/CI.
- Inspected the Workspace page in Loopflow Dark, Loopflow Light and Terracotta. All three show the Wake and reconnect conversation beside the resume-after-sleep Workspace Brief, without sibling notices. See `.lf/scratch/screenshots/manifest.json`. The existing live snapshot opens a Work, so `.lf/scratch/render.py` temporarily selected its Workspace and limited capture to that scene, then restored the harness.

## Deferred findings

- **Desktop `checkouts(for:)` & `WorkSessionPane` unbound-Workspace / cross-bound-Session routing (`WorkCompanionStore.swift`, `WorkSessionDeckView.swift`, separate outcome, low cost):** `WorkTreeProjection.checkouts(for: .session)` and `WorkSessionPane.chatActions` (`work.flatMap(checkoutFiles)`) still gate Files, Shell dock, `@file` completion, and page links on `workID(for:)` rather than `SessionStatus.workspaceId`, leaving them unavailable for unbound Sessions/Workspaces that already have a live `checkout`. On a bound Workspace page showing a cross-bound or unbound Session, `WorkSessionPane.forkTurn` also passes the Workspace's `work` instead of `key.task` (`projection.work(for: address)`). Pre-existing behavior; clean follow-up now unlocked by `SessionStatus.workspaceId`.
- **Legacy CLI Session → Workspace resolver (`ops/session/workspace.rs`, separate outcome, medium cost):** `lf session ls` and `lf session show` (CLI `SessionCard`) still compute `SessionWorkspace { machine_id, worktree, task_id, unavailable }` via `git::worktree_root` and `task_checkout_paths()` rather than `WorkspaceId`. Kept out of scope for 8511c3 because CLI output also distinguishes missing-on-disk directories and primary checkouts without a `workspaces` row.
- **Note — Pre-existing uncanonicalized Session rows:** an already-open Session recorded before this PR via a macOS symlink (e.g. `/var/...` while its Workspace is `/private/var/...`) will report `workspace_id: null` until restarted or relocated. Managed checkouts under `~/.lf/workspaces` are unaffected; no migration unless seen in real use.
- **Note — Unregistered nested git repositories:** a `cwd` inside a nested git repo beneath a live Workspace now maps to the enclosing Workspace rather than `null`, matching how submodules or scratch repos inside a Task checkout belong to that Workspace.
- **Note — Cached Machine primary ordering:** while a Machine is disconnected (`cachedAt != nil`), `primarySession(for:among:)` returns `nil`, so a cached Workspace page preserves own-Work-first ordering without promoting the Work's primary to index 0 (matching `.work` pages).
