# Plan: Isolate shared state in parallel `server::plan_sync::reconcile_repository` tests

## Outcome & demo

Running `server::plan_sync::` unit tests in parallel (under both default macOS `ulimit -n 256` and higher limits) passes deterministically with zero cross-test environment leakage and zero FD exhaustion. Store-bound tracker lookups (`upload_tracker`, `replica_tracker`, `tracker_here`, `local_tracker`) read their own `store.home_dir()` instead of process-global `LF_HOME`, matching the existing `placement::global_settings_at(&store.home_dir()?)` invariant.

**Acceptance check (headless demo):**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --lib server::plan_sync:: < /dev/null
```
All 34+ tests in `server::plan_sync::` (including all 7 `reconcile_repository::*` tests, `bind_back_preserves_local_closes_and_lost_reply_newer_edit`, and all 13 `linked_upload::*` tests) pass under default parallel threads AND under `--test-threads=1` without raising `ulimit -n`.

## Root causes proved by probes

1. **Process-global `LF_HOME` leak into store-bound tracker reads (primary failure):**
   - `server::plan_sync::upload_tracker(store, repo, scope)` ([plan_sync.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/5de1b3-isolate-shared-state/rust/loopflow/src/server/plan_sync.rs#L1025-L1047)) receives `store: &SqliteStore`, yet calls `tracker::configured_tracker(Path::new(repo))` → `config::load_planning_transport(repo)` → `settings::outside()` → `store::lf_home_dir()` (process-global `LF_HOME`). Right next to it, `plan_hub::carries_tracker(store, repo)` already reads `store.home_dir()?`.
   - When `linked_upload::*` tests run concurrently, `with_planning_task` holds `test_env_lock()` and sets `LF_HOME` to a temp directory containing a live `loopflow.db` (and malformed `config.yaml` in `malformed_global_tracker_then_lost_replies` / `only_the_effective_tracker_must_be_valid`).
   - All 7 `reconcile_repository::*` tests and `bind_back_preserves_local_closes_and_lost_reply_newer_edit` do not hold `test_env_lock()` and use nonexistent synthetic repo paths (`"/repo"`, `"/previous"`). Alone, `#[ctor::ctor]` points `LF_HOME` at an empty temp dir where `loopflow.db` is absent, so `WorkContextWalk::load` short-circuits before calling `repository::discover`. In parallel with `linked_upload::*`, `WorkContextWalk::load` sees `linked_upload`'s `loopflow.db`, calls `repository::discover("/repo")` → `ENOENT`, and `upload_tracker` fails with `the hub could not read tracker settings for repository ...` (reproduced: 8/8 failures under both default `ulimit` and `ulimit -n 4096`).
   - Even with real repo paths, concurrent `malformed_global_tracker_then_lost_replies` / `only_the_effective_tracker_must_be_valid` writes to `$LF_HOME/config.yaml` and `launch_policy_tests` writes to `LF_SETTINGS` / `LF_USER_NAME` still race with `apply_here` / `replica_here` / `tracker_here` / `exchange` whenever `journal::request::active()` is `false`.
   - Same `LF_HOME` bypass exists in `plan_sync::replica_tracker`, `commands::tracker::{local_tracker_reading, saved_tracker_reading}`, `ops::tracker::local_tracker`, and `ops::tracker::require_project_tracker`.
   - Once `upload_tracker` reads `store.home_dir()`, `reconcile_repository::Pair` (which creates `dir/hub/loopflow.db`, so `hub.home_dir()/loopflow.db` exists) must register a real temp directory (`dir/repo`) instead of nonexistent `work_shadow::REPO` (`"/repo"`).

2. **Dead temp-DB FD retention in the process SQLite pool (secondary failure under macOS `ulimit -n 256`):**
   - `loopflow-storage/src/pool.rs` retains up to `MAX_TOTAL_IDLE = 48` idle connections across all DBs (~5–6 FDs each for main DB + WAL + SHM + history DB + WAL + SHM ≈ 240–288 FDs).
   - When a test drops `SqliteStore` before `TempDir`, `PoolLease::drop` pools the connection while the file still exists; `TempDir::drop` then unlinks the files while `POOL.idle` keeps the descriptors open.
   - Under macOS default `ulimit -n 256`, running all 34 `server::plan_sync::` tests — even with `--test-threads=1` — exhausts FDs around test #27 and fails with `Too many open files (os error 24)` / SQLite `CannotOpen (14)` (reproduced; passes with `ulimit -n 4096`).

**Passed-over alternative:** Acquiring `test_env_lock()` in `reconcile_repository` (and `bind_back`) would mask the race by serializing tests, leave the real `store.home_dir()` vs `LF_HOME` split-brain in `upload_tracker` / `replica_tracker` / `local_tracker`, regress on every new `plan_sync` test that omits the lock, and leave the macOS `ulimit -n 256` pool FD exhaustion broken.

## Noun inventory

| Noun | Disposition | Role / target |
| --- | --- | --- |
| `settings::Outside` | survives | Explicit non-file inputs to settings resolution; gains `outside_at(home: PathBuf)` so store-bound reads never touch `LF_HOME`. |
| `settings::outside()` | collapsed | Delegates to `outside_at(crate::store::lf_home_dir())`. |
| `placement::global_settings_at(home)` | survives | Uses `outside_at(home.to_owned())` instead of calling `outside()` and overwriting `outside.home`. |
| `config::load_planning_transport_at(repo, home)` | survives | Resolves repository tracker transport against an explicit Machine home (`store.home_dir()`), reusing `resolved_with` and `observe::Derived::Settings`. |
| `config::load_planning_transport(repo)` | collapsed | Delegates to `load_planning_transport_at(repo, &crate::store::lf_home_dir())` for bare CLI callers without a `SqliteStore`. |
| `tracker::configured_tracker_at(repo, home)` | survives | Store-home-scoped tracker lookup used by `upload_tracker`, `replica_tracker`, `local_tracker`, `require_project_tracker`, and `commands::tracker::*`. |
| `tracker::configured_tracker(repo)` | collapsed | Delegates to `configured_tracker_at(repo, &crate::store::lf_home_dir())`. |
| `reconcile_repository::Pair` | survives | Owns a real temp checkout directory (`dir/repo`) instead of borrowing nonexistent `work_shadow::REPO`. |
| `pool::PoolState` stale-DB pruning | survives | Evicts idle pooled connections whose canonical `(path, dev, ino)` no longer matches disk on `checkout`/`put` when idle holds other `DbId`s. |

No schema migrations, no wire DTO changes, no new CLI flags or config keys.

## Source of truth & affected surfaces

- **Canonical home for a store-bound read:** `store.home_dir()` (parent directory of the opened SQLite file), matching `plan_hub`, `store::machines`, `store::ownership`, `store::placement`, and `store::rentals`.
- **Canonical request isolation boundary:** `journal::request::isolate(...)` suppresses ambient CLI env vars (`LF_SETTINGS`, `LF_USER_NAME`, `LF_AGENT_OVERRIDE`, `LF_YOLO_OVERRIDE`, `LF_CHROME_OVERRIDE`, `LF_PERSONAL_PROFILE`) and thread-local `--setting` values inside served plan-sync handlers (`apply_here`, `replica_here`, `tracker_here`, `replica_tracker`) so direct callers (`drain_rental`, tests) behave identically to `server::service`.
- **Consumers updated:**
  - `rust/loopflow-execution/src/config/settings.rs` (`outside_at`, `outside`)
  - `rust/loopflow-execution/src/config/placement.rs` (`global_settings_at`)
  - `rust/loopflow-execution/src/config.rs` (`load_planning_transport_at`, `load_planning_transport`)
  - `rust/loopflow-execution/src/ops/tracker.rs` (`configured_tracker_at`, `configured_tracker`, `local_tracker`, `require_project_tracker`)
  - `rust/loopflow/src/lf/commands/tracker.rs` (`local_tracker_reading`, `saved_tracker_reading`)
  - `rust/loopflow/src/server/plan_sync.rs` (`apply_here`, `upload_tracker`, `replica_tracker`, `replica_here`, `tracker_here`, `bind_back_preserves_local_closes_and_lost_reply_newer_edit`)
  - `rust/loopflow/src/server/plan_sync/tests/reconcile_repository.rs` (`Pair` temp repo dir)
  - `rust/loopflow-storage/src/pool.rs` (prune dead `DbId`s on `checkout` / `put`)
- **Absent / error states preserved:**
  - Missing `home/loopflow.db` → `WorkContextWalk::load` returns `Ok(Self::default())` (preserves `work_shadow_*` fixtures whose stores are named `hub.db` / `peer.db`).
  - Missing checkout directory when `home/loopflow.db` exists, unreadable `.lf/config.yaml` / `.lf/config.local.yaml` / `home/config.yaml`, or invalid tracker selection → `upload_tracker` returns `ErrorCode::Unavailable("the hub could not read tracker settings for repository <id>")` without leaking paths or config contents.
  - `store.home_dir()` failure (e.g., in-memory store) → mapped to the same `unavailable("read tracker settings")` in `upload_tracker`, and `None` in `replica_tracker` / `local_tracker`.

## Boundaries & security

- **Production hot-path cost (`pool.rs`):** In a single-DB Machine server, all idle connections share the active `DbId`, so the "other `DbId`s in `idle`" list is empty — zero extra `stat` syscalls and zero allocations on `checkout`/`put`. All `stat` checks and `PooledConn` drops happen outside `POOL` mutex (preserving the WAL-checkpoint-outside-lock invariant).
- **Privacy / error redaction:** `upload_tracker` continues to strip paths and config text before returning `Unavailable` to spokes (already verified by `linked_upload::*`).
- **`lf security-review`:** Not needed (no auth, secrets, outbound data, or untrusted wire input changes).

## What goes

- `reconcile_repository.rs`: remove `REPO` import from `super` (was `work_shadow::REPO = "/repo"`).
- `placement::global_settings_at`: remove redundant `outside()` + `outside.home = ...` mutation in favor of `outside_at(home.to_owned())`.
- **Exclusions:** Do not rewrite `with_planning_task` (`linked_upload.rs` still tests global config + Linear fixture end-to-end under `test_env_lock()`). Do not change `work_shadow_spoke` / `work_shadow_replica` SQL fixtures (`hub.db`/`peer.db` with `REPO = "/repo"` remain isolated because `dir/loopflow.db` does not exist).

## Passes

### Pass 1: Store-home tracker resolution & plan-sync isolation (core fix)
1. Add `settings::outside_at`, wire `placement::global_settings_at`, add `config::load_planning_transport_at` and `tracker::configured_tracker_at`, and update `tracker::local_tracker`, `tracker::require_project_tracker`, `commands::tracker::{local_tracker_reading, saved_tracker_reading}`, and `server::plan_sync::{apply_here, upload_tracker, replica_tracker, replica_here, tracker_here}` to resolve against `store.home_dir()` inside `journal::request::isolate(...)` for served sync operations.
2. Update `reconcile_repository::Pair` and `bind_back_preserves_local_closes_and_lost_reply_newer_edit` to use real temp checkout directories inside their `TempDir`s.
3. Add a regression test proving `apply_here` resolves tracker settings from `hub.home_dir()` and succeeds even when process-global `LF_HOME` points at a directory with malformed `config.yaml`.
4. Verify: `ulimit -n 4096` parallel `cargo test -p loopflow --lib server::plan_sync::`, plus `cargo test -p loopflow-execution --lib ops::tracker::` and `cargo test -p loopflow-execution --lib config::placement::`.

### Pass 2: Evict dead DBs from the SQLite connection pool
1. In `rust/loopflow-storage/src/pool.rs`, prune idle connections whose `DbId` no longer exists or changed `(dev, ino)` on disk when `checkout` or `put` sees idle entries for another `DbId`, performing `stat` and dropping evicted connections outside the `POOL` lock.
2. Add a unit test in `pool.rs` confirming a deleted temp database's idle connection is evicted on the next store `checkout` / `put` rather than held until `MAX_TOTAL_IDLE`.
3. Verify the full headless demo under default macOS `ulimit -n 256`:
   - `cargo test -p loopflow-storage --lib pool::`
   - `cargo test -p loopflow --lib server::plan_sync::` (parallel AND `--test-threads=1`)
   - `cargo fmt --all -- --check`
