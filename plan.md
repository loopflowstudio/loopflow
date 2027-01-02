# Plan: Isolate shared state in parallel `server::plan_sync::reconcile_repository` tests

## Outcome & demo

Running `server::plan_sync::` unit tests in parallel passes deterministically with no cross-test `LF_HOME` leakage. A tracker lookup that has a store in hand (`upload_tracker`, `replica_tracker`, `local_tracker`, `require_project_tracker`, `local_tracker_reading`, `saved_tracker_reading`) reads that store's `home_dir()` instead of process-global `LF_HOME`, matching the existing `placement::global_settings_at(&store.home_dir()?)` invariant.

**Acceptance check (headless demo):**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --lib server::plan_sync:: < /dev/null
```
All `server::plan_sync::` tests (including all 7 `reconcile_repository::*` tests, `bind_back_preserves_local_closes_and_lost_reply_newer_edit`, and all 13 `linked_upload::*` tests) pass under default parallel threads and under `--test-threads=1`. Descriptor exhaustion at `ulimit -n 256` is outside this outcome (see Deferred findings); `lf`-launched shells run at a far higher limit.

## Root causes proved by probes

1. **Process-global `LF_HOME` leak into store-bound tracker reads (primary failure):**
   - `server::plan_sync::upload_tracker(store, repo, scope)` ([plan_sync.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/5de1b3-isolate-shared-state/rust/loopflow/src/server/plan_sync.rs#L1025-L1047)) receives `store: &SqliteStore`, yet calls `tracker::configured_tracker(Path::new(repo))` → `config::load_planning_transport(repo)` → `settings::outside()` → `store::lf_home_dir()` (process-global `LF_HOME`). Right next to it, `plan_hub::carries_tracker(store, repo)` already reads `store.home_dir()?`.
   - When `linked_upload::*` tests run concurrently, `with_planning_task` holds `test_env_lock()` and sets `LF_HOME` to a temp directory containing a live `loopflow.db` (and malformed `config.yaml` in `malformed_global_tracker_then_lost_replies` / `only_the_effective_tracker_must_be_valid`).
   - All 7 `reconcile_repository::*` tests and `bind_back_preserves_local_closes_and_lost_reply_newer_edit` do not hold `test_env_lock()` and use nonexistent synthetic repo paths (`"/repo"`, `"/previous"`). Alone, `#[ctor::ctor]` points `LF_HOME` at an empty temp dir where `loopflow.db` is absent, so `WorkContextWalk::load` short-circuits before calling `repository::discover`. In parallel with `linked_upload::*`, `WorkContextWalk::load` sees `linked_upload`'s `loopflow.db`, calls `repository::discover("/repo")` → `ENOENT`, and `upload_tracker` fails with `the hub could not read tracker settings for repository ...` (reproduced: 8/8 failures under both default `ulimit` and `ulimit -n 4096`).
   - Even with real repo paths, concurrent `malformed_global_tracker_then_lost_replies` / `only_the_effective_tracker_must_be_valid` writes to `$LF_HOME/config.yaml` and `launch_policy_tests` writes to `LF_SETTINGS` / `LF_USER_NAME` still race with `apply_here` / `replica_here` / `tracker_here` / `exchange` whenever `journal::request::active()` is `false`. The `config.yaml` half goes away with the store-home read; the `LF_SETTINGS` / `LF_USER_NAME` half was argued, not reproduced (Deferred finding 2).
   - Same `LF_HOME` bypass exists in `plan_sync::replica_tracker`, `commands::tracker::{local_tracker_reading, saved_tracker_reading}`, `ops::tracker::local_tracker`, and `ops::tracker::require_project_tracker`.
   - Once `upload_tracker` reads `store.home_dir()`, `reconcile_repository::Pair` (which creates `dir/hub/loopflow.db`, so `hub.home_dir()/loopflow.db` exists) must register a real temp directory (`dir/repo`) instead of nonexistent `work_shadow::REPO` (`"/repo"`).

**Passed-over alternative:** Acquiring `test_env_lock()` in `reconcile_repository` (and `bind_back`) would mask the race by serializing tests, leave the `store.home_dir()` vs `LF_HOME` split in `upload_tracker` / `replica_tracker` / `local_tracker`, and regress on every new `plan_sync` test that omits the lock.

## Noun inventory

| Noun | Disposition | Role / target |
| --- | --- | --- |
| `settings::Outside` | survives | Explicit non-file inputs to settings resolution. |
| `settings::outside_at(home)` | new, the only new name | Builds `Outside` for a given Machine home. Justified by `global_settings_at`, which today builds the ambient one and overwrites `home`. |
| `settings::outside()` | survives | `outside_at(crate::store::lf_home_dir())`; about ten ambient callers. |
| `placement::global_settings_at(home)` | survives | Uses `outside_at(home.to_owned())`; the `outside.home = ...` mutation goes. |
| `config::load_planning_transport(repo, home)` | survives, gains `home` | One function. Two callers, both in `ops/tracker.rs`. No `_at` twin. |
| `tracker::configured_tracker(repo, home)` | survives, gains `home` | One function. Store-bound callers pass `store.home_dir()`. No `_at` twin. |
| `tracker::queued_tracker(repo)` / `transport(repo)` | survive | The ambient shorthands for callers with no store; the only places a bare lookup names `lf_home_dir()`. |
| `reconcile_repository::Pair` | survives | Owns a real temp checkout directory (`dir/repo`) instead of borrowing nonexistent `work_shadow::REPO`. |
| `request::isolate` inside plan-sync handlers | rejected | Isolation stays owned by `request::run` and the plan-sync thread. |
| `pool::PoolState` stale-DB pruning | deferred | A separate outcome; see Deferred findings. |

No schema migrations, no wire DTO changes, no new CLI flags or config keys.

## Source of truth & affected surfaces

- **Canonical home for a store-bound read:** `store.home_dir()` (parent directory of the opened SQLite file), matching `plan_hub`, `store::machines`, `store::ownership`, `store::placement`, and `store::rentals`.
- **Request isolation boundary, unchanged:** `journal::request::run` (service) and the plan-sync thread (`plan_sync::start`) install `request::isolate`. Handlers do not install their own; `drain_rental` on the CLI keeps the caller's `--setting` and environment.
- **Consumers updated:**
  - `rust/loopflow-execution/src/config/settings.rs` (`outside_at`, `outside`)
  - `rust/loopflow-execution/src/config/placement.rs` (`global_settings_at`)
  - `rust/loopflow-execution/src/config.rs` (`load_planning_transport` takes `home`)
  - `rust/loopflow-execution/src/ops/tracker.rs` (`configured_tracker` takes `home`; `transport`, `queued_tracker`, `fresh_home_error` pass `lf_home_dir()`; `local_tracker`, `require_project_tracker` pass the store's home)
  - `rust/loopflow/src/lf/commands/tracker.rs` (`local_tracker_reading`, `saved_tracker_reading`, and the `configured_tracker` call near line 269)
  - `rust/loopflow/src/server/plan_sync.rs` (`upload_tracker`; `replica_tracker` gains `store`; `bind_back_preserves_local_closes_and_lost_reply_newer_edit`)
  - `rust/loopflow/src/server/plan_sync/tests/linked_upload.rs` (three `configured_tracker(repo)` assertions pass the fixture's home)
  - `rust/loopflow/src/server/plan_sync/tests/reconcile_repository.rs` (`Pair` temp repo dir)
- **Absent / error states preserved:**
  - Missing `home/loopflow.db` → `WorkContextWalk::load` returns `Ok(Self::default())` (preserves `work_shadow_*` fixtures whose stores are named `hub.db` / `peer.db`).
  - Missing checkout directory when `home/loopflow.db` exists, unreadable `.lf/config.yaml` / `.lf/config.local.yaml` / `home/config.yaml`, or invalid tracker selection → `upload_tracker` returns `ErrorCode::Unavailable("the hub could not read tracker settings for repository <id>")` without leaking paths or config contents.
  - `store.home_dir()` failure (e.g., in-memory store) → mapped to the same `unavailable("read tracker settings")` in `upload_tracker`, and `None` in `replica_tracker` / `local_tracker`.

## Boundaries & security

- **Production behavior:** a running Machine has `LF_HOME` equal to its store's home, so served answers do not change. The change is visible only to a process holding more than one store.
- **Privacy / error redaction:** `upload_tracker` continues to strip paths and config text before returning `Unavailable` to spokes (already verified by `linked_upload::*`).
- **`lf security-review`:** Not needed (no auth, secrets, outbound data, or untrusted wire input changes).

## What goes

- `reconcile_repository.rs`: remove `REPO` import from `super` (was `work_shadow::REPO = "/repo"`).
- `placement::global_settings_at`: remove redundant `outside()` + `outside.home = ...` mutation in favor of `outside_at(home.to_owned())`.
- **Exclusions:** Do not rewrite `with_planning_task` (`linked_upload.rs` still tests global config + Linear fixture end-to-end under `test_env_lock()`). Do not change `work_shadow_spoke` / `work_shadow_replica` SQL fixtures (`hub.db`/`peer.db` with `REPO = "/repo"` remain isolated because `dir/loopflow.db` does not exist).

## Passes

### Pass 1: Store-home tracker resolution (the whole fix)
1. Add `settings::outside_at`, wire `placement::global_settings_at`, give `config::load_planning_transport` and `tracker::configured_tracker` a `home` parameter, and pass `store.home_dir()` from every caller that holds a store (list above). Callers without a store go through `queued_tracker` / `transport`.
2. Update `reconcile_repository::Pair` and `bind_back_preserves_local_closes_and_lost_reply_newer_edit` to use real temp checkout directories inside their `TempDir`s.
3. Add a regression test: `apply_here` resolves tracker settings from `hub.home_dir()` and succeeds while process-global `LF_HOME` points at a directory with a malformed `config.yaml`.
4. Verify: parallel and `--test-threads=1` `cargo test -p loopflow --lib server::plan_sync::`, plus `cargo test -p loopflow-execution --lib ops::tracker::` and `cargo test -p loopflow-execution --lib config::placement::`, then `cargo fmt --all -- --check`.

## Review targets

- No tracker lookup that receives a `SqliteStore` (or `Store`) reaches `lf_home_dir()`: `grep -n "configured_tracker\|load_planning_transport" rust` shows a home argument at every call, and it is the store's wherever a store is in scope.
- No `_at` twin of `configured_tracker` or `load_planning_transport` exists; `outside_at` is the only new name.
- `apply_here`, `replica_here`, `tracker_here` contain no `request::isolate` call.
- `rust/loopflow-storage/src/pool.rs` is untouched.
- The 7 `reconcile_repository::*` tests and `bind_back_*` pass in a default parallel run of `server::plan_sync::` without taking `test_env_lock()`.

## Deferred findings

For `ship-review`. Detail and code excerpts: `.lf/scratch/concept-review.html`.

1. **Idle pooled connections to deleted databases (separate outcome, about one pass).** `loopflow-storage/src/pool.rs` keeps up to `MAX_TOTAL_IDLE = 48` idle connections at 5–6 descriptors each. A test that drops its `SqliteStore` before its `TempDir` leaves the connection pooled after the files are unlinked. Probe from kickoff: under `ulimit -n 256`, the 34 `server::plan_sync::` tests fail around test #27 with `Too many open files (os error 24)` / SQLite `CannotOpen (14)` even with `--test-threads=1`; they pass at 4096. Not specific to this area: any test binary opening enough temp stores crosses 256. Two candidate fixes to weigh there: prune idle entries whose `(path, dev, ino)` no longer matches disk when `checkout`/`put` sees another `DbId` (stat and drop outside the `POOL` lock), or have test binaries raise their descriptor limit in `isolate_from_the_developers_machine()` as `server::raise_descriptor_limit` does. `lf`-launched shells report `ulimit -n` 1048576, so gate does not see it.
2. **`request::isolate` in handlers (rejected, recorded in case it returns).** The `LF_SETTINGS` / `LF_USER_NAME` race with `launch_policy_tests` was argued, not reproduced, and those values cannot change a tracker answer. If one is observed, isolate in the test's stand-in for the service (`TestHub`'s `PlanCarrierClient` impl), not in `apply_here` / `replica_here` / `tracker_here`.
3. **Settings find the store by file name (note, large separate outcome).** `WorkContextWalk::read` opens `home/loopflow.db` by convention even when the caller holds the store, and a store under another file name resolves without Work-declared settings. That is why the `work_shadow` fixtures (`hub.db`, `peer.db`) keep `"/repo"` while `Pair` needs a real directory.
4. **`transport(repo)` callers in `ops/tracker.rs` (lines ~556–608) were not traced.** If any holds a store, it should pass that store's home in the same pass; otherwise leave it ambient.
