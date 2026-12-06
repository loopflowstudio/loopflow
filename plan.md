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
  - Unmaterialized checkout (new placement in `prepare_new_checkout`, or recorded `task.worktree` absent on disk before `restore_task_checkout`): read-only Git tree extraction from **the commit the checkout will hold**, in `main_repo`. That commit has one owner: the placement. Add `TaskPlacement::checkout_rev()` beside `prepare_placement` (`ops/workspace.rs`) returning what `apply_placement_plan` will check out — `plan.base_ref` for `PlacementStrategy::Create` (already the resolved commit: `origin/<parent.branch>` when stacked, else the fetched upstream base), the branch ref `prepare_placement` already picks (`refs/heads/<branch>`, else `refs/remotes/origin/<branch>`) for `CheckoutExisting` — and have `apply_placement_plan`'s caller and `DefinitionRoot` both read it. Do not re-derive a ref ladder inside `DefinitionRoot`; a second copy can disagree with the checkout that is then created. Restoration uses the same commit `restore_task_checkout` restores.
  - This applies on every Machine, the laptop included: a new Task's Graph comes from the commit, so uncommitted or unpushed graph edits in the default checkout no longer drive a new Task's run (the checkout created from the base never contained them). Recorded in `questions.md` #4.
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
  - `rental::place` and `rental::place_by_default` return `PlacementOutcome::{Done, Placed(PlacedTask), Unplaced}` where `PlacedTask` carries `repo`, `task`, `machine` and `sent: TaskOwnershipEntry`. No `restore_local` flag travels: the log entry before `sent` already says who held the Task.
  - When `work_route::dispatch` (CLI `--pool` / `--rent` / default capacity) or `rental::place_here` (hub `--rent`) fails after `Placed(placed)`, `rental::release_if_unstarted(&placed)` runs before returning the error (and before `recovery::settle` for rentals):
    - Queries `owner_detail` on `placed.machine`.
    - "The owner started this Task" is one predicate, written once and used by both this release and `place`'s existing owner-elsewhere branch (`rental.rs`, which today spells its own `lifecycle terminal || !graph_processes.is_empty()`): started = `detail.graph.is_some()` (`TaskOverview.graph` is "`None` until its first `lf task run`") `|| !detail.graph_processes.is_empty() ||` lifecycle terminal. A Graph that was taken up and then stopped or failed **is started**; do not test `position.running`, which would release a Task whose Graph ran on the machine and failed there, leaving its checkout and commits unowned.
    - Releases **only** when the owner answers and says not started, OR answers `ErrorCode::NotFound` (the Task or repository is not present there).
    - Keeps the claim when started, or when the answer is `Unobserved` / `Unavailable` / a transport error (preserving `a_placed_task_retries_on_its_owner_after_the_launch_connection_breaks`).
  - The release write is the existing take-back, not a new one. `hand_back_prepared` (`sqlite/task_ownership.rs`) already takes back "the move claim this Machine wrote", guarded by `log.last().id == sent.id`, and is the one write allowed to skip `require_writer_in` (after `sent`, the writer is the destination; `unassign_task_prepared` refuses here with "ownership is written on Machine mini"). Extend it instead of adding `release_placement_prepared`: read the owner as of the entry before `sent`; when that was this Machine, append the `Claim` back as today; when the Task was unowned, append `Unassign` and clear `planning_assignee`. Update its doc comment: the take-back is allowed while the claim has not been received **or the target answered that it started nothing**. `store::ownership::hand_back` keeps its name and gains the placement caller; `ops::task_ownership` runs `sync_after_save` after it (and `drain_rental` for rentals).
- **Consumers:** `rust/loopflow/src/bin/lf.rs`, `rust/loopflow/src/lf/commands/rental.rs`, `rust/loopflow/src/lf/commands/work_route.rs`, `rust/loopflow-execution/src/ops/task_ownership.rs`, `rust/loopflow-execution/src/store/ownership.rs`, `rust/loopflow-storage/src/sqlite/task_ownership.rs`.

### 3. Pool machine capacity (`slots`)
- **Canonical source:** `pool_machines.slots INTEGER NOT NULL DEFAULT 1 CHECK (slots >= 1)` in SQLite, surfaced in `loopflow_storage::rental::Ownership { pool, cost_usd, expires_at, slots }`.
  - `pool_machines` is already outside Work projections (`revisions.rs:123`), so no `store_revision_*` trigger is needed.
  - No Swift wire mirror exists for `PoolListing` / `PoolMachine` / `Ownership`.
- **Consumers:**
  - Migration (`uv run python scripts/new_migration.py pool_machine_slots`) + `rust/loopflow-storage/SCHEMA.md`
  - `rust/loopflow-storage/src/rental.rs`: `Ownership.slots`, `free_machine` picks the least-loaded unexpired machine with `tasks.len() < ownership.slots as usize` (tie-break by existing `machine_id` order); `PoolRefusal::Busy` keeps `"{label} holds {tasks}"` when `slots == 1` and formats `"{label} holds {tasks} ({len}/{slots})"` when `slots > 1`.
  - `rust/loopflow-storage/src/sqlite/rentals.rs`: `ownership_in`, `set_machine_ownership_prepared` (rejects `slots == 0`), `set_machine_slots_prepared` (updates `slots` on an existing owned machine without overwriting `pool`/`cost_usd`/`expires_at`; rejects `slots == 0`, unknown machine, or rented machine), and atomic `place_in_pool_prepared` (immediate transaction: checks pool machines + `held_in` against `slots`, runs `free_machine`, executes `move_in` + `complete_primary_session_in`, returns `(MachineId, TaskOwnershipEntry)`; same `OwnershipFacts` prepare-and-retry shape as `move_claim_prepared`). It is atomic within this Machine's store only: pools live in the placer's SQLite, so a second placer is not excluded.
  - `rust/loopflow-execution/src/store/rentals.rs` & `rust/loopflow-execution/src/store/machines.rs`: wrappers for `set_machine_slots` and `place_in_pool`.
  - `rust/loopflow/src/lf/mod.rs`, `machine.rs`, `rental.rs`:
    - `lf machine add <target> [--pool <pool>] [--cost-usd <usd>] [--expires-at <ts>] [--slots <N>]` (rejects `--slots 0`). Today a re-add **replaces** all ownership fields (`cost_usd.unwrap_or_default()`, so `lf machine add mini --cost-usd 5` drops the pool); change the whole upsert to merge: each of `pool`, `cost_usd`, `expires_at`, `slots` is written only when its flag is given. One rule for all four, not a special case for `slots`.
    - A slot counts what `held_in` counts: a Task the machine owns that is not completed or abandoned — running, paused at an interactive step, or waiting on review alike. Help text and `docs/ops.md` say "unfinished Tasks this machine holds at once", never "runs at once".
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
  - `hand_back_prepared` compares `log.last().id == sent.id`, so a later claim or move this Machine has seen is never clobbered.
  - Unreachable remotes keep their claim rather than risking double-execution (`a_placed_task_retries_on_its_owner_after_the_launch_connection_breaks`).
- **Security and privacy:**
  - Extracting files from a Git revision into a `TempDir` parses `ls-tree -z` entries strictly: reject absolute paths, `..` components, or symlinks whose resolved target escapes the `TempDir`; read only committed blobs/links (no hooks, no command execution).
  - No changes to Modal/Daytona credential forwarding, telemetry/outbound data, mobile/Tailscale server auth, or install/release publishing. `lf security-review` is not required beyond the standard diff review.

## What goes

- Remove the `task.worktree.as_deref().filter(|path| path.join(".git").is_file()).unwrap_or(main)` fallback in `rust/loopflow-execution/src/ops/run/legacy.rs` and `rust/loopflow-execution/src/ops/run/admission.rs` (replaced by `DefinitionRoot` + `.exists()`).
- Remove `place`'s private spelling of "the owner started it" (`lifecycle terminal || !graph_processes.is_empty()` in `rental.rs`) in favor of the shared predicate.
- Remove the non-atomic `free_pool_machine` + `hand_off` two-step pool claim in `rust/loopflow/src/lf/commands/rental.rs` (keep `free_pool_machine` read-only for `--quote`, use atomic `place_in_pool` for actual placement).
- **Exclusions:** Do not auto-fast-forward a remote's default checkout (`~/src/<repo>`), do not add a waiting queue to pools, and do not change rented sandbox single-Task semantics.

## Passes

### Pass 1 — Resolve Task graphs and config from the target Git revision
- Add `DefinitionRoot` and read-only Git tree extraction (`git ls-tree -r -z` + `git cat-file --batch`, strict containment) in `loopflow-execution` (under `ops/workspace.rs` or a focused `ops/task/definitions.rs` submodule).
- Add `CapturedGraph::rebase_sources` in `rust/loopflow-execution/src/task_graph.rs`.
- Update `continue_run` (`ops/run/legacy.rs`), `admit` (`ops/run/admission.rs`), `select_task_run_at` & `task_graph_default` & `prepare_task` (`ops/task.rs`), and `configured_mark` (`ops/task/auto.rs`) to resolve definitions and `config::resolved_for_task` through `DefinitionRoot`.
- Add `TaskPlacement::checkout_rev()` and use it for both the checkout and the definitions.
- Add focused unit tests (the same commit compiles to the same Graph through extraction and through a materialized worktree of it, extraction, symlink/traversal rejection, `SkillOrigin` rebasing, stale-main vs `origin/main` explicit and default graph compilation, stacked parent base, existing worktree edits preserved) and verify existing `ops::task` + `work_admission_vertical_slice` + `task_create_tests` pass.

### Pass 2 — Release failed launches before a Graph starts
- Extend `SqliteStore::hand_back_prepared` (`rust/loopflow-storage/src/sqlite/task_ownership.rs`) to restore whichever owner preceded `sent` (local `Claim`, or `Unassign` when unowned); call it from a new `ops::task_ownership` release that syncs afterwards. No `release_placement_prepared`.
- Add the single "owner started this Task" predicate and use it in `place`'s owner-elsewhere branch and in `release_if_unstarted`.
- Change `rental::place` and `rental::place_by_default` to return `PlacementOutcome` with `PlacedTask` (recording the `sent` entry).
- Add `rental::release_if_unstarted` and call it on failed remote launch in `bin/lf.rs` / `work_route.rs` (before `recovery::settle`) and `rental::place_here`.
- Add unit tests for the extended `hand_back_prepared` (unowned -> `Unassign` + cleared assignee, local -> restored `Claim`, superseded log -> refused, the existing `lf task move` hand-back unchanged) and integration tests in `machine_commands.rs` (failed before graph -> released; Graph taken up and then failed on the machine -> kept; unreachable -> kept).

### Pass 3 — Pool machine capacity (`--slots N`) and atomic multi-Task placement
- Create SQLite migration via `uv run python scripts/new_migration.py pool_machine_slots` adding `slots INTEGER NOT NULL DEFAULT 1 CHECK (slots >= 1)` to `pool_machines`; update `rust/loopflow-storage/SCHEMA.md`.
- Add `slots: u32` to `Ownership`, least-loaded slot-aware `free_machine`, `set_machine_slots_prepared`, and atomic `place_in_pool_prepared`.
- Wire `--slots` on `lf machine add` (preserving existing ownership fields on re-add), `lf machine pool slots <machine> <N>` (`PoolCommand::Slots`), and updated `lf machine pool list` / `PoolRefusal::Busy` output; update `docs/ops.md` and `docs/dev/reference.md`.
- Add migration tests, `rental_tests` for multi-slot scheduling and refusal, `rentals_tests` for `slots` persistence and atomic placement, and the full headless acceptance test in `rust/loopflow/tests/machine_commands.rs` covering all three outcomes together.

## Review notes (concept review, plan pass)

Not targets; carried for `ship-review`.

- A symlink committed under one of the nine roots that points elsewhere in the repository (outside the roots) resolves in a real checkout and is rejected by extraction, so the same Task would compile after its checkout exists and fail before. No such link exists in loopflow or was seen in manabot; if one turns up, fail with a message naming the link rather than widening the extraction.
- Between the owner answering "not started" and the take-back, the owner's own automation could start the Task. Nothing on a pool machine starts an idle Task it was just handed today; closing this for good means the owner writes the release itself (the forwarded run carries the claim id), which is a wire change and a separate outcome.
- A slot stays held until `lf task complete` / abandon / unassign, so two Tasks waiting on review fill a two-slot mini that is doing nothing. Counting running Graphs instead needs the owner's execution state on the placer; separate outcome.
- `lf pool slots <machine> <N>` is the only `pool` verb that takes a machine rather than a pool; kept because it mirrors `lf ondemand max <name> <N>` and avoids the SSH probe of `lf machine add`.

## Docs updated (`write-docs`)

- `docs/ops.md`
- `docs/orchestration.md`
- `docs/dev/reference.md`
