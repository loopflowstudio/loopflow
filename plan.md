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
`env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test integration machine_commands::pooled_tasks_run_from_base_release_failed_launches_and_honor_slots < /dev/null`

## Source of truth & affected surfaces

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

- Remove the non-atomic `free_pool_machine` + `hand_off` two-step pool claim in `rust/loopflow/src/lf/commands/rental.rs` (keep `free_pool_machine` read-only for `--quote`, use atomic `place_in_pool` for actual placement).
- **Exclusions:** Do not auto-fast-forward a remote's default checkout (`~/src/<repo>`), do not add a waiting queue to pools, and do not change rented sandbox single-Task semantics.

## Passes

### Pass 1 — Complete in `d7fae0219`

Run and admit take up definitions from the commit passed to `restore_task_checkout`, not `apply_placement_plan`. Focused checkout/config/provenance tests, stale-clone CLI runs, receipt recovery, and Task Start across server restart passed. Keep the combined pool acceptance check for Pass 3.

### Pass 2 — Complete in `7efe57f5f9`

Owner-confirmed release restores the pre-placement claim on both Machines and preserves a started or unreadable owner's claim. Three ownership unit tests and four focused CLI tests passed, including the failed-step, broken-connection, ordinary move, and hub-rental cases.

### Pass 3 — Complete in `713905547e`

Atomic placement and slots passed the combined stale-clone CLI acceptance, concurrent two-slot admission, and focused rental and failed-launch regressions. SQLite uses the Machine/Task ownership index for slot reads.

## Review targets

Closed in `b5be59f3bb` and `d74dd31ace`. Pooled runs exchange with the hub before SSH, return the slot and prior local claim when the destination still sees the placer as owner, and require `slots` in wire JSON. Both new CLI regressions failed before the fix and passed after. The original stale-clone and slot demo, both started/unreachable claim regressions, the wire test, and architecture and repo-rule checks passed. Full suites remain with CI.

## Deferred findings

Carried for `ship-review` (not review targets):

- `scripts/check_repo_rules.py` does not scan `rust/loopflow-storage/src/rental.rs` under `WIRE_DTO_FILES` / `WIRE_DTO_DIRS`, which is why `#[serde(default = "default_slots")]` passed mechanical checks; separate follow-up to include rental wire DTOs.
- `lf task create --run` (`creation_record` in `ops/task.rs`, `engine/creation.rs`) still loads its Graph from the Machine's default checkout rather than `origin/<base>` because the conversation-first receipt commits before any fetch or checkout (`questions.md` #7). Separate outcome if needed on stale clones.
- Minor CLI copy polish: `release()` prints `task.id` rather than `task.identifier`, and `PoolCommand::Slots` prints `"1 unfinished Tasks"` when `slots == 1`.
- A symlink committed under one of the nine roots that points elsewhere in the repository (outside the roots) resolves in a real checkout and is rejected by extraction, so the same Task would compile after its checkout exists and fail before. No such link exists in loopflow or was seen in manabot; if one turns up, fail with a message naming the link rather than widening the extraction.
- Between the owner answering "not started" and the take-back, the owner's own automation could start the Task. Nothing on a pool machine starts an idle Task it was just handed today; closing this for good means the owner writes the release itself (the forwarded run carries the claim id), which is a wire change and a separate outcome.
- A slot stays held until `lf task complete` / abandon / unassign, so two Tasks waiting on review fill a two-slot mini that is doing nothing. Counting running Graphs instead needs the owner's execution state on the placer; separate outcome.
- `lf pool slots <machine> <N>` is the only `pool` verb that takes a machine rather than a pool; kept because it mirrors `lf ondemand max <name> <N>` and avoids the SSH probe of `lf machine add`.

## Docs updated (`write-docs`)

- `docs/ops.md`
- `docs/orchestration.md`
- `docs/dev/reference.md`

## QA

Passed on the branch debug CLI with two private Machine servers over real OpenSSH. A pre-slots store migrated to one slot. Three Tasks paused on mini from the intended commit while its clone stayed stale. Pre-Graph failures restored ownership, started failures and outages retained it, and two concurrent launchers could not take the same last slot. The retry after SSH came back needed no manual sync.

Fixed the outage hint to use the registered SSH destination for owned Machines rather than their display label. Rental routes remain private. The regression passed and the full live flow was re-walked. See `.lf/scratch/qa.html` and `.lf/qa/pooled-machines.md`. No live rental was purchased.
