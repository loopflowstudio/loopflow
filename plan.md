# Plan: Run pooled Tasks from the base revision, release failed launches, and allow several Tasks per machine

## Outcome & demo

1. **Base-revision graph & config resolution.** A Task without a materialized checkout resolves explicit graphs, default graph config, skills, and `auto: on` settings from the Task's target Git revision (`origin/<base>` after fetch, `origin/<parent.branch>` when stacked, or `origin/<task.branch>` / `refs/heads/<task.branch>` when its branch exists), never from whatever stale commit the Machine's default checkout holds. Existing materialized checkouts continue to read from their own working tree.
2. **Release failed launches before a Graph starts.** When `lf task run` places a Task onto a pool or rented Machine and the remote launch fails before any Graph starts, Loopflow verifies via the remote server that no Graph started and releases the claim (restoring unowned or prior local ownership and syncing the release) so the Machine immediately accepts new work. When a Graph started or the remote is unreachable, the claim stays.
3. **Multi-Task pool machine slots.** Every owned pool machine has a `slots` capacity (default `1`, `>= 1`), configurable via `lf machine add <dest> --pool <pool> --slots <N>` and `lf machine pool slots <machine> <N>` (alias `lf pool slots`). The pool hands out work to the least-loaded unexpired machine with free slots until full, using one immediate SQLite transaction for admission.

### Headless acceptance check

End-to-end Rust integration test in `rust/loopflow/tests/machine_commands.rs` exercising a local machine, a shared bare origin, and a remote machine `mini` with `lf server` running:

1. `mini`'s default clone sits at an old commit whose `.lf/graphs/coverage.yaml` uses retired `loop: <step>`, while `origin/main` has a valid `.lf/graphs/coverage.yaml` and a valid `.lf/config.yaml` default graph.
2. `lf machine pool add minis && lf machine add mini --pool minis --slots 2` succeeds; `lf machine pool list --json` reports `slots: 2`.
3. `lf task run <T1> nonexistent --pool minis` fails before a Graph starts -> `lf machine pool list` shows `mini` with `0/2` held (claim released) and `lf task status <T1>` shows unowned.
4. `lf task run <T1> coverage --pool minis` succeeds against `origin/main`'s graph despite `mini`'s stale default checkout; `mini` holds `1/2`.
5. `lf task run <T2> coverage --pool minis` also lands on `mini`; `mini` holds `2/2`.
6. `lf task run <T3> coverage --pool minis` fails with `pool minis has no free machine: mini ...` (or falls back to `--rent`).
7. `lf machine pool slots mini 3` raises capacity without SSH and allows `<T3>` onto `mini`.

Run narrowly with:
`env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test machine_commands pooled_tasks_run_from_base_release_failed_launches_and_honor_slots < /dev/null`

## Source of truth & affected surfaces

### 1. Graph & config definitions for a Task run
- **Canonical source:**
  - Materialized checkout (`task.worktree` exists on disk with `.git`): read directly from `task.worktree`.
  - Unmaterialized checkout (new placement in `prepare_new_checkout`, or recorded `task.worktree` absent on disk before `restore_task_checkout`): read-only Git tree extraction from the Task's target revision in `main_repo`:
    1. `refs/heads/<branch>` if present locally,
    2. else `refs/remotes/origin/<branch>` if present,
    3. else `placement.plan.base_ref` (which `prepare_placement` resolves from `origin/<parent.branch>` when stacked, or `origin/<base>` after `fetch_task_refs`), or `task.base_commit` for restoration.
  - Extracted pathspecs (read-only `git ls-tree -r -z <rev> -- ...` + `git cat-file --batch` into a `TempDir`): `.lf/config.yaml`, `.lf/graphs`, `.lf/skills`, `.lf/wave`, `.claude/skills`, `.claude/commands`, `.codex/skills`, `.codex/prompts`, `.agents/skills`.
  - `CapturedGraph::rebase_sources(temp_root, target_worktree)` rewrites every `SkillOrigin.path` under `temp_root` to the Task's real worktree path before persisting `task_graphs`, so native skill invocation (`skills/invocation.rs`) finds real checkout paths and no temporary path is stored.
  - Default graph and `auto: on` config use `config::resolved_for_task(def_root, main_repo, Some(task.id))` so checked-in `.lf/config.yaml` / `.lf/wave` come from the target revision while personal/SQLite/Wave settings still resolve against `main_repo`.
- **Consumers:**
  - `rust/loopflow-execution/src/ops/run/legacy.rs` (`continue_run` — `lf task run`, `lf task auto on`, remote SSH `task run`, `Write::TaskRun`)
  - `rust/loopflow-execution/src/ops/run/admission.rs` (`admit` — `lf work admit`, `Write::RunAdmit`)
  - `rust/loopflow-execution/src/ops/task.rs` (`select_task_run_at`, `task_graph_default`, `prepare_task`)
  - `rust/loopflow-execution/src/ops/task/auto.rs` (`configured_mark`)
  - Chat session launches (`lf resume`, `lf new`, `lf skill`) do not take up a Task Graph and stay unchanged.
- **Absent / error states:**
  - Missing pathspecs in `<rev>` yield an empty extraction (builtin graphs/skills and `~/.lf/` still apply).
  - Unresolvable `<rev>` or corrupted git object fails closed before `admit_workspace_and_run` with zero DB or worktree writes.

### 2. Placement handoff & release on failed launch
- **Canonical source:** `task_ownership` log in SQLite (with Linear/hub delivery via `sync_after_save`), queried against the target Machine's server (`owner_detail` -> `Read::TaskStatus`).
- **Mechanism:**
  - `rental::place` and `rental::place_by_default` return `PlacementOutcome::{Done, Placed(PlacedTask), Unplaced}` where `PlacedTask` carries `repo`, `task`, `machine`, `sent: TaskOwnershipEntry`, and `restore_local: bool` (whether `local` owned the Task before placement).
  - When `work_route::dispatch` (CLI `--pool` / `--rent` / default capacity) or `rental::place_here` (hub `--rent`) fails after `Placed(placed)`, `rental::release_if_unstarted(&placed)` runs before returning the error (and before `recovery::settle` for rentals):
    - Queries `owner_detail` on `placed.machine`.
    - Releases **only** when the remote definitively confirms no Graph started:
      - `Ok(detail)` with `detail.reading != TaskReading::Unobserved`, `detail.graph_processes.is_empty()`, `detail.graph.as_ref().is_none_or(|g| !g.position.running)`, and `!detail.evidence.lifecycle.is_some_and(|s| s.is_terminal())`, OR
      - `Err(err)` whose `engine::Error` has `ErrorCode::NotFound` (remote server answered that the Task or repository checkout is not present there).
    - Keeps the claim when a Graph started (`!graph_processes.is_empty()`, running, or terminal) OR when `owner_detail` fails with `Unavailable` / `Unobserved` (preserving `a_placed_task_retries_on_its_owner_after_the_launch_connection_breaks`).
  - `SqliteStore::release_placement_prepared(task, sent, restore_local, me)` runs in an immediate transaction: verifies `log.last().id == sent.id` (never clobbering a later claim/move), then appends `OwnershipKind::Claim` for `local` if `restore_local`, or `OwnershipKind::Unassign` + clears `planning_assignee` if previously unowned. `ops::task_ownership::release_placement` then runs `sync_after_save` (and `drain_rental` for rentals).
- **Consumers:** `rust/loopflow/src/bin/lf.rs`, `rust/loopflow/src/lf/commands/rental.rs`, `rust/loopflow/src/lf/commands/work_route.rs`, `rust/loopflow-execution/src/ops/task_ownership.rs`, `rust/loopflow-execution/src/store/ownership.rs`, `rust/loopflow-storage/src/sqlite/task_ownership.rs`.

### 3. Pool machine capacity (`slots`)
- **Canonical source:** `pool_machines.slots INTEGER NOT NULL DEFAULT 1 CHECK (slots >= 1)` in SQLite, surfaced in `loopflow_storage::rental::Ownership { pool, cost_usd, expires_at, slots }`.
  - `pool_machines` is already outside Work projections (`revisions.rs:123`), so no `store_revision_*` trigger is needed.
  - No Swift wire mirror exists for `PoolListing` / `PoolMachine` / `Ownership`.
- **Consumers:**
  - Migration (`uv run python scripts/new_migration.py pool_machine_slots`) + `rust/loopflow-storage/SCHEMA.md`
  - `rust/loopflow-storage/src/rental.rs`: `Ownership.slots`, `free_machine` picks the least-loaded unexpired machine with `tasks.len() < ownership.slots as usize` (tie-break by existing `machine_id` order); `PoolRefusal::Busy` keeps `"{label} holds {tasks}"` when `slots == 1` and formats `"{label} holds {tasks} ({len}/{slots})"` when `slots > 1`.
  - `rust/loopflow-storage/src/sqlite/rentals.rs`: `ownership_in`, `set_machine_ownership_prepared` (rejects `slots == 0`), `set_machine_slots_prepared` (updates `slots` on an existing owned machine without overwriting `pool`/`cost_usd`/`expires_at`; rejects `slots == 0`, unknown machine, or rented machine), and atomic `place_in_pool_prepared` (immediate transaction: checks pool machines + `held_in` against `slots`, runs `free_machine`, executes `move_in` + `complete_primary_session_in`, returns `(MachineId, TaskOwnershipEntry, bool)`).
  - `rust/loopflow-execution/src/store/rentals.rs` & `rust/loopflow-execution/src/store/machines.rs`: wrappers for `set_machine_slots` and `place_in_pool`.
  - `rust/loopflow/src/lf/mod.rs`, `machine.rs`, `rental.rs`:
    - `lf machine add <target> [--pool <pool>] [--cost-usd <usd>] [--expires-at <ts>] [--slots <N>]` (rejects `--slots 0`; preserves existing ownership fields when updating an already-added machine).
    - `lf machine pool slots <machine> <N>` (alias `lf pool slots <machine> <N>`, marked mutating in `lf/mod.rs`).
    - `lf machine pool list` (text shows `0/2 slots · free` or `1/2 slots · holds ...` when `slots > 1`, keeps existing compact text when `slots == 1`; `--json` includes `ownership.slots`).
    - Docs: `docs/ops.md`, `docs/dev/reference.md`.
- **Absent / error states:**
  - `slots == 0` rejected at CLI and store boundaries (`--slots must be at least 1`).
  - `lf machine pool slots` on a rented or unknown machine fails with a clear error.
  - Existing `pool_machines` rows default to `slots = 1` on migration.

## Boundaries & security

- **Latency / scale:** Revision extraction runs two local git commands (`git ls-tree -r -z` + one `git cat-file --batch` over the narrow 9-pathspec allowlist, skipping `.lf/evals` and source files), taking ~5–20 ms with zero network I/O beyond the fetch `prepare_new_checkout` already performs.
- **Recovery & concurrency:**
  - `place_in_pool_prepared` uses `TransactionBehavior::Immediate`, preventing concurrent `lf task run --pool` invocations from oversubscribing a machine's `slots`.
  - `release_placement_prepared` compares `log.last().id == sent.id`, so a concurrent claim/move is never clobbered.
  - Unreachable remotes keep their claim rather than risking double-execution (`a_placed_task_retries_on_its_owner_after_the_launch_connection_breaks`).
- **Security and privacy:**
  - Extracting files from a Git revision into a `TempDir` parses `ls-tree -z` entries strictly: reject absolute paths, `..` components, or symlinks whose resolved target escapes the `TempDir`; read only committed blobs/links (no hooks, no command execution).
  - No changes to Modal/Daytona credential forwarding, telemetry/outbound data, mobile/Tailscale server auth, or install/release publishing. `lf security-review` is not required beyond the standard diff review.

## What goes

- Remove the `task.worktree.as_deref().filter(|path| path.join(".git").is_file()).unwrap_or(main)` fallback in `rust/loopflow-execution/src/ops/run/legacy.rs` and `rust/loopflow-execution/src/ops/run/admission.rs` (replaced by `DefinitionRoot` + `.exists()`).
- Remove the non-atomic `free_pool_machine` + `hand_off` two-step pool claim in `rust/loopflow/src/lf/commands/rental.rs` (keep `free_pool_machine` read-only for `--quote`, use atomic `place_in_pool` for actual placement).
- **Exclusions:** Do not auto-fast-forward a remote's default checkout (`~/src/<repo>`), do not add a waiting queue to pools, and do not change rented sandbox single-Task semantics.

## Passes

### Pass 1 — Resolve Task graphs and config from the target Git revision
- Add `DefinitionRoot` and read-only Git tree extraction (`git ls-tree -r -z` + `git cat-file --batch`, strict containment) in `loopflow-execution` (under `ops/workspace.rs` or a focused `ops/task/definitions.rs` submodule).
- Add `CapturedGraph::rebase_sources` in `rust/loopflow-execution/src/task_graph.rs`.
- Update `continue_run` (`ops/run/legacy.rs`), `admit` (`ops/run/admission.rs`), `select_task_run_at` & `task_graph_default` & `prepare_task` (`ops/task.rs`), and `configured_mark` (`ops/task/auto.rs`) to resolve definitions and `config::resolved_for_task` through `DefinitionRoot`.
- Add focused unit tests (extraction, symlink/traversal rejection, `SkillOrigin` rebasing, stale-main vs `origin/main` explicit and default graph compilation, stacked parent base, existing worktree edits preserved) and verify existing `ops::task` + `work_admission_vertical_slice` + `task_create_tests` pass.

### Pass 2 — Release failed launches before a Graph starts
- Add `SqliteStore::release_placement_prepared` in `rust/loopflow-storage/src/sqlite/task_ownership.rs`, `store::ownership::release_placement`, and `ops::task_ownership::release_placement`.
- Change `rental::place` and `rental::place_by_default` to return `PlacementOutcome` with `PlacedTask` (recording `sent` entry and `restore_local`).
- Add `rental::release_if_unstarted` and call it on failed remote launch in `bin/lf.rs` / `work_route.rs` (before `recovery::settle`) and `rental::place_here`.
- Add unit tests for `release_placement_prepared` (unowned -> `Unassign` + cleared assignee, local -> restored `Claim`, superseded log -> no-op) and integration tests in `machine_commands.rs` (failed before graph -> released; failed after graph started -> kept; unreachable -> kept).

### Pass 3 — Pool machine capacity (`--slots N`) and atomic multi-Task placement
- Create SQLite migration via `uv run python scripts/new_migration.py pool_machine_slots` adding `slots INTEGER NOT NULL DEFAULT 1 CHECK (slots >= 1)` to `pool_machines`; update `rust/loopflow-storage/SCHEMA.md`.
- Add `slots: u32` to `Ownership`, least-loaded slot-aware `free_machine`, `set_machine_slots_prepared`, and atomic `place_in_pool_prepared`.
- Wire `--slots` on `lf machine add` (preserving existing ownership fields on re-add), `lf machine pool slots <machine> <N>` (`PoolCommand::Slots`), and updated `lf machine pool list` / `PoolRefusal::Busy` output; update `docs/ops.md` and `docs/dev/reference.md`.
- Add migration tests, `rental_tests` for multi-slot scheduling and refusal, `rentals_tests` for `slots` persistence and atomic placement, and the full headless acceptance test in `rust/loopflow/tests/machine_commands.rs` covering all three outcomes together.
