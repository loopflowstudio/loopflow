# LOO-1302 Plan: Route CLI tracker sync through the Machine server and clear `tracker_actions.error` on advance

## Outcome & demo

On a hub Machine, explicit CLI tracker sync (`lf work link sync <WORK>`, aliases `lf task sync` / `lf work sync`, including spoke SSH forwards) and post-create admitted sync (`lf work create --run`) execute tracker I/O inside the local Machine server rather than opening a second tracker client in the CLI process. `ops/task.rs` no longer owns `task_sync` or `sync_admitted`. Existing `confirmed` rows carrying stale errors are cleaned up on upgrade (the fix for the 4,266 rows on `mini-heart`), and the two remaining advances that kept old `error` text (a successful lost-reply look, a multi-request rebase) clear it.

This does **not** make the server the hub's only tracker client: short saves (`sync_after_save`) and `lf work claim` still make their bounded attempt from the CLI process. Docs and the PR say so; see `## Deferred findings`.

**Headless acceptance check (demo):** Cargo rejected the standalone `machine_credentials` target because `autotests = false`. The same test lives in `tests/integration.rs` and fresh-home tests in `--lib local_planning::fresh_home_sync`.

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test integration machine_credentials::headless_linear_credentials_publish_and_recover_without_keychain < /dev/null
```

With a `MachineServer` running for the test home (carrying `LF_TEST_MACHINE_LINEAR_URL`) and the CLI process invoked **without** `LF_TEST_MACHINE_LINEAR_URL`, `lf work link sync <id>` publishes both Tasks through the Machine server (proving the CLI never dials the tracker directly), and refuses with `"only the Machine server syncs with the tracker"` when the server is stopped. The error half is proved by the Pass 2 storage, drain and migration tests; a zero-errors-on-`confirmed` assertion here already passes at the base commit and proves nothing.

## Noun inventory

| Noun | Disposition | Reason / target |
| --- | --- | --- |
| `ops/task.rs::task_sync` (+ `sync_tracked_task`, `synced`) | **deleted** (moved to `ops/tracker.rs::sync_work`) | Removes explicit tracker-sync client orchestration from `ops/task.rs`; executed only inside the Machine server (and unit tests). |
| `ops/task.rs::sync_admitted` | **deleted** (no successor function) | It was `task_ownership::sync_claim` plus a default-branch Git fetch. The fetch is local Git, not tracker I/O, and stays with the caller in `engine/creation.rs` on both paths. The tracker half is `sync_claim`, which already exists: the served path calls it in `after_reply`; the CLI asks the server for it with `TrackerSyncTarget::Claim`. |
| `ServerOperation::TrackerSync` (`kind: "tracker.sync"`) + `TrackerSyncTarget` (`Work` \| `Claim`) | **survives** (new, `Callers::LOCAL`, `Audience::Internal`) | Local-socket-only RPC letting CLI `lf work link sync` (which may target an unimported tracker key in an unregistered checkout) and CLI `lf work create --run` delegate tracker I/O to the Machine server without widening public `Write::WorkLinkSync`. The two targets are two jobs, named for the job and not the caller: `Work { selector }` is the unbounded explicit exchange that reports what is still pending; `Claim { work_id }` is `sync_claim` (assert the Linear assignee, drain that Task first, 5 s). `Admitted` was tested and collapsed into `Claim`: it named one caller's lifecycle moment for a job `lf work claim` also runs. |
| `Write::WorkLinkSync` (`kind: "work.link.sync"`) | **survives** | Public Desktop/Mobile/peer write taking a canonical `WorkId`; calls server-side sync directly without self-dialing the local socket. |
| `ServerOperation::PlanSync` (`kind: "plan.sync"`) | **survives** | Distinct job: hub-spoke carrier exchange (`plan.apply` / `plan.changes`). Keeping `tracker.sync` separate avoids mixing carrier exchange with tracker I/O. |
| `ops/linear.rs::planning_refresh_lock` | **survives** | **Probe result:** cannot be dropped. It serializes single-use OAuth refresh-token rotation across concurrent server tasks (`watch_trackers`, `watch_owned_work`, `boundary::turn_end`, `after_reply`, `tracker.sync`) AND remaining cross-process callers (`machine/credentials.rs::renewed_planning_token`, `lf repo tracker connect`, CLI `sync_after_save`, Graph `watch_owned_work`). |
| `tracker_actions.error` transitions (`attempt_tracker_action`, `resolve_in`, `look_tracker_action`, `rebase_tracker_action`) | **survives** (tightened) | **Probe result:** `attempt_tracker_action` and `resolve_in(Confirmed)` already set `error=NULL`, and `tracker_action_error` already guards `phase IN ('queued','sent')`. `look_tracker_action` (on successful look) and `rebase_tracker_action` did NOT clear `error`; both now do. **These two gaps did not produce the `mini-heart` rows** (read-only query of its store, 2026-12-28): all 4,266 are `kind='comment'`, share one `sent_at` (2026-12-04 03:50:44), have `looked_at` and `confirmed_revision` NULL, and none of the 2,243 actions confirmed since carries an error. One batch event wrote them; no statement or migration in the tree at the base commit does. The migration is the fix; the look/rebase change is tidiness the brief asks for. |

**Migration-only pieces:**
- One additive data-cleanup migration `clear_confirmed_tracker_action_errors.sql` (`UPDATE tracker_actions SET error=NULL WHERE phase='confirmed' AND error IS NOT NULL;`). Zero schema changes, zero `-- leaving:` marks, safe for running older readers.

## Source of truth & affected surfaces

- **Canonical tracker client on a hub:** The Machine server process (`lf server`), executing `watch_trackers`, `watch_owned_work`, `boundary::turn_end`, served `Write::WorkLinkSync`, served `Write::WorkCreate` (`after_reply`), and local-socket `ServerOperation::TrackerSync`.
- **Canonical outbound queue:** `tracker_actions` in SQLite (`rust/loopflow-storage/src/sqlite/tracker_actions.rs`).
- **Consumers and absent/error states:**
  - **CLI `lf work link sync <ISSUE>` (and `lf task sync` / `lf work sync`) on a hub:**
    1. `read_existing_registry()` returns `Ok(None)` (fresh Machine, no `loopflow.db`): inspect `.lf/config.yaml` via `configured_tracker`; return `missing_credential(provider)` if configured or `Task "{issue}" not found` if unconfigured. Never creates `loopflow.db` and does not require a running server (preserves PR #2259).
    2. `read_existing_registry()` returns `Err(e)` (corrupt/unreadable store): fail immediately without touching the file or dialing the server.
    3. `remote_hub(&store)` is `Some(hub)` (spoke): run `plan_hub::sync` → SSH `lf work link sync <selector>` on hub (which forwards to the **hub's Machine server** via `tracker.sync`) → `plan_hub::sync`.
    4. Hub with no local tracker (`tracker::local_tracker(&store.sqlite, &path).is_none()`): check local SQLite and return `"{identifier}: nothing unsent"` or `Task "{issue}" not found` without requiring a running server (preserves offline / single-Machine operation).
    5. Hub with a local tracker (Linear or Asana): dial `socket_path()` and send `ServerOperation::TrackerSync { directory, target: TrackerSyncTarget::Work { selector } }`. If the server is not running, fail with `"only the Machine server syncs with the tracker; run \`lf server status\` or \`lf server start\`"` (matching `plan_hub::sync`). No in-process CLI fallback.
  - **Served `Write::WorkLinkSync { work_id }`:** Already inside the Machine server; on a hub calls `ops::tracker::sync_work` directly (never self-dials `socket_path()`), on a spoke uses the spoke exchange path.
  - **Post-create `sync_admitted` (`lf work create --run` vs served `work.create`):**
    - Served `Write::WorkCreate` runs under `journal::request::answer_first`, so `after_reply` runs `task_ownership::sync_claim` and then the default-branch fetch inside the Machine server after replying.
    - CLI `lf work create --run` (`creation.rs` -> `task_create.rs::after.run()`) sends `ServerOperation::TrackerSync { directory, target: TrackerSyncTarget::Claim { work_id } }` over `socket_path()` (best-effort; logs a warning if the server is unavailable, leaving the durable queued `tracker_actions` rows for the server's 15-second pass to drain once it runs), then always runs the default-branch fetch itself. The fetch has one owner per path and is never a fallback.
  - **Sibling trackers (Linear vs Asana):** Both traverse the exact same `tracker.sync` → `ops::tracker::sync_work` / `task_ownership::sync_claim` → `tracker/drain.rs` pipeline. Linear fetches unknown issues via `fetch_from_tracker` and asserts the Linear viewer assignee in `sync_claim`; Asana requires locally saved Tasks and skips viewer lookup. Both share `tracker_actions.error` clearing (`rebase_tracker_action` is Linear-only for `ActionKind::Order`).
  - **Chat vs Work session launches:** `lf work create --run` (Work session launch) routes its post-create `sync_claim` through `tracker.sync`. Plain chat sessions (Taskless conversations) never call `admit_task`; their provider-exit `planning_sync::check_directory` is out of scope (see Exclusions).
  - **Lost reply + same-field edit before retry:** First edit stays `sent` with an error (e.g. `"request timed out"`); a second edit on the same field enqueues a new `queued` row behind it without retiring the `sent` row. On retry through the hub server (`tracker.sync` / `watch_trackers`), a successful `look` clears the stale error on the `sent` row and settles it, then the newer `queued` edit sends and confirms so both hub and spoke keep the newer value with `error = NULL`.
  - **Wire & Swift mirrors:**
    - `rust/loopflow-execution/src/machine/wire.rs`: bump `REVISION` and `MIN_REVISION` 54 → 55; add `ServerOperation::TrackerSync` and `TrackerSyncTarget`.
    - `rust/loopflow/src/server/catalog.rs`: register `change("tracker.sync").only(Callers::LOCAL).internal()`.
    - `rust/loopflow/src/server/schema.rs`: allow `"tracker.sync"` alongside `"plan.sync"` for `directory` (needed for unregistered fresh-checkout issue fetch), register fixtures, regenerate `tests/fixtures/dto/server_schema.json`.
    - `swift/Loopflow/Services/ServerProtocol.swift`: bump `revision` and `minRevision` 54 → 55 (no Swift UI changes).

## Boundaries & security

- **Access boundary:** `tracker.sync` is restricted to `Callers::LOCAL` (same-user Unix socket only) and `Audience::Internal`. Tailscale, Loopback, and SSH peer connections calling `tracker.sync` are refused with `invalid` by the server's catalog admission gate (tested in `catalog::tests::restricted_operations_name_their_callers`). Update `docs/security.md` to list `tracker.sync` beside `plan.sync`.
- **Timeouts & recovery:**
  - `TrackerSyncTarget::Work` preserves the explicit 15s per-request HTTP timeout and 20-attempt pass budget; `Connection::open_at` has no short read timeout, and spoke SSH keeps its 90s budget.
  - `TrackerSyncTarget::Claim` preserves `sync_claim`'s 5-second `save_deadline()` budget; if the server is down or exits mid-call, the Task and its queued `tracker_actions` rows are already committed in SQLite.
  - A look's one write carries its outcome: `look_tracker_action(id, at, error: Option<&str>)` sets `looked_at` and `error` together (`None` after a successful look), so a repeated identical failure is still one write and no `clear_error` flag exists.
- **Security review:** Not required for a separate `lf security-review` pass — no auth mechanism, secret storage, credential forwarding, or remote/Tailscale auth surface changes; `tracker.sync` stays strictly same-user local socket (`Callers::LOCAL`).

## What goes

**Deleted / moved in this change:**
- `ops/task.rs::task_sync`, `ops/task.rs::sync_tracked_task`, `ops/task.rs::synced` → moved into `ops/tracker.rs` (`sync_work`) and removed from `ops/task.rs`.
- `ops/task.rs::sync_admitted` → deleted outright; `engine/creation.rs` calls `sync_claim` (served) or requests `TrackerSyncTarget::Claim` (CLI), then fetches the default branch.
- Direct CLI in-process `task::task_sync(...)` call in `rust/loopflow/src/lf/commands/tracker.rs`.
- Direct CLI in-process `task::sync_admitted(...)` execution from `engine/creation.rs`'s `After` closure, and the 'Git-only fallback' branch an earlier draft gave it.

**Exclusions (deliberately out of scope for LOO-1302):**
- Short planning saves (`ops/planning_sync.rs::sync_after_save` in `work create` without `--run`, `work update`, `complete`, `abandon`, `reopen`, `unassign`, `steer`) and `lf work claim` (`task_ownership::change`, which runs the same `sync_claim` in the CLI), admission `fetch_from_tracker` (`admit_task_run`, `prepare_task`, `resolve_saved_task`), `lf repo tracker connect`, `lf machine auth login`, `check_directory`, and Graph `watch_owned_work`. These are separate callers and keep `planning_refresh_lock` required.
- Removing `planning_refresh_lock` (kept because concurrent server tasks and remaining cross-process OAuth callers still need single-flight refresh-token rotation).
- Removing `Write::WorkLinkSync` (stays for Desktop/Mobile clients).

## Passes

Pass 1 complete in `4195a5c3c` — local tracker.sync, explicit Work and admitted Claim, schema revision 55. Passed headless recovery/stopped-server, admitted publication + assignee, spoke tracker status, 26 catalog/schema/fresh-home tests, architecture and repo rules. Use `--test integration` for machine_credentials and machine_commands. Keep Git origin identity for Linear fixtures and disable HTTPS with Git config. Remaining verification includes focused Linear/Asana tests alongside Pass 2.

Passes 2 and 3 complete in `51c67a5da` — look outcomes recorded atomically, rebases clear errors, confirmed-only migration tested. Passed 15 storage/migration and 26 tracker/Linear/Asana tests, formatting, architecture, migration and repo checks. Docs match the existing server status diagnostic. No live upgrade performed.

## Deferred findings`.

**Headless acceptance check (demo):** Cargo rejected the standalone `machine_credentials` target because `autotests = false`. The same test lives in `tests/integration.rs` and fresh-home tests in `--lib local_planning::fresh_home_sync`.

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test integration machine_credentials::headless_linear_credentials_publish_and_recover_without_keychain < /dev/null
```

With a `MachineServer` running for the test home (carrying `LF_TEST_MACHINE_LINEAR_URL`) and the CLI process invoked **without** `LF_TEST_MACHINE_LINEAR_URL`, `lf work link sync <id>` publishes both Tasks through the Machine server (proving the CLI never dials the tracker directly), and refuses with `"only the Machine server syncs with the tracker"` when the server is stopped. The error half is proved by the Pass 2 storage, drain and migration tests; a zero-errors-on-`confirmed` assertion here already passes at the base commit and proves nothing.

## Noun inventory

| Noun | Disposition | Reason / target |
| --- | --- | --- |
| `ops/task.rs::task_sync` (+ `sync_tracked_task`, `synced`) | **deleted** (moved to `ops/tracker.rs::sync_work`) | Removes explicit tracker-sync client orchestration from `ops/task.rs`; executed only inside the Machine server (and unit tests). |
| `ops/task.rs::sync_admitted` | **deleted** (no successor function) | It was `task_ownership::sync_claim` plus a default-branch Git fetch. The fetch is local Git, not tracker I/O, and stays with the caller in `engine/creation.rs` on both paths. The tracker half is `sync_claim`, which already exists: the served path calls it in `after_reply`; the CLI asks the server for it with `TrackerSyncTarget::Claim`. |
| `ServerOperation::TrackerSync` (`kind: "tracker.sync"`) + `TrackerSyncTarget` (`Work` \| `Claim`) | **survives** (new, `Callers::LOCAL`, `Audience::Internal`) | Local-socket-only RPC letting CLI `lf work link sync` (which may target an unimported tracker key in an unregistered checkout) and CLI `lf work create --run` delegate tracker I/O to the Machine server without widening public `Write::WorkLinkSync`. The two targets are two jobs, named for the job and not the caller: `Work { selector }` is the unbounded explicit exchange that reports what is still pending; `Claim { work_id }` is `sync_claim` (assert the Linear assignee, drain that Task first, 5 s). `Admitted` was tested and collapsed into `Claim`: it named one caller's lifecycle moment for a job `lf work claim` also runs. |
| `Write::WorkLinkSync` (`kind: "work.link.sync"`) | **survives** | Public Desktop/Mobile/peer write taking a canonical `WorkId`; calls server-side sync directly without self-dialing the local socket. |
| `ServerOperation::PlanSync` (`kind: "plan.sync"`) | **survives** | Distinct job: hub-spoke carrier exchange (`plan.apply` / `plan.changes`). Keeping `tracker.sync` separate avoids mixing carrier exchange with tracker I/O. |
| `ops/linear.rs::planning_refresh_lock` | **survives** | **Probe result:** cannot be dropped. It serializes single-use OAuth refresh-token rotation across concurrent server tasks (`watch_trackers`, `watch_owned_work`, `boundary::turn_end`, `after_reply`, `tracker.sync`) AND remaining cross-process callers (`machine/credentials.rs::renewed_planning_token`, `lf repo tracker connect`, CLI `sync_after_save`, Graph `watch_owned_work`). |
| `tracker_actions.error` transitions (`attempt_tracker_action`, `resolve_in`, `look_tracker_action`, `rebase_tracker_action`) | **survives** (tightened) | **Probe result:** `attempt_tracker_action` and `resolve_in(Confirmed)` already set `error=NULL`, and `tracker_action_error` already guards `phase IN ('queued','sent')`. `look_tracker_action` (on successful look) and `rebase_tracker_action` did NOT clear `error`; both now do. **These two gaps did not produce the `mini-heart` rows** (read-only query of its store, 2026-12-28): all 4,266 are `kind='comment'`, share one `sent_at` (2026-12-04 03:50:44), have `looked_at` and `confirmed_revision` NULL, and none of the 2,243 actions confirmed since carries an error. One batch event wrote them; no statement or migration in the tree at the base commit does. The migration is the fix; the look/rebase change is tidiness the brief asks for. |

**Migration-only pieces:**
- One additive data-cleanup migration `clear_confirmed_tracker_action_errors.sql` (`UPDATE tracker_actions SET error=NULL WHERE phase='confirmed' AND error IS NOT NULL;`). Zero schema changes, zero `-- leaving:` marks, safe for running older readers.

## Source of truth & affected surfaces

- **Canonical tracker client on a hub:** The Machine server process (`lf server`), executing `watch_trackers`, `watch_owned_work`, `boundary::turn_end`, served `Write::WorkLinkSync`, served `Write::WorkCreate` (`after_reply`), and local-socket `ServerOperation::TrackerSync`.
- **Canonical outbound queue:** `tracker_actions` in SQLite (`rust/loopflow-storage/src/sqlite/tracker_actions.rs`).
- **Consumers and absent/error states:**
  - **CLI `lf work link sync <ISSUE>` (and `lf task sync` / `lf work sync`) on a hub:**
    1. `read_existing_registry()` returns `Ok(None)` (fresh Machine, no `loopflow.db`): inspect `.lf/config.yaml` via `configured_tracker`; return `missing_credential(provider)` if configured or `Task "{issue}" not found` if unconfigured. Never creates `loopflow.db` and does not require a running server (preserves PR #2259).
    2. `read_existing_registry()` returns `Err(e)` (corrupt/unreadable store): fail immediately without touching the file or dialing the server.
    3. `remote_hub(&store)` is `Some(hub)` (spoke): run `plan_hub::sync` → SSH `lf work link sync <selector>` on hub (which forwards to the **hub's Machine server** via `tracker.sync`) → `plan_hub::sync`.
    4. Hub with no local tracker (`tracker::local_tracker(&store.sqlite, &path).is_none()`): check local SQLite and return `"{identifier}: nothing unsent"` or `Task "{issue}" not found` without requiring a running server (preserves offline / single-Machine operation).
    5. Hub with a local tracker (Linear or Asana): dial `socket_path()` and send `ServerOperation::TrackerSync { directory, target: TrackerSyncTarget::Work { selector } }`. If the server is not running, fail with `"only the Machine server syncs with the tracker; run \`lf server status\` or \`lf server start\`"` (matching `plan_hub::sync`). No in-process CLI fallback.
  - **Served `Write::WorkLinkSync { work_id }`:** Already inside the Machine server; on a hub calls `ops::tracker::sync_work` directly (never self-dials `socket_path()`), on a spoke uses the spoke exchange path.
  - **Post-create `sync_admitted` (`lf work create --run` vs served `work.create`):**
    - Served `Write::WorkCreate` runs under `journal::request::answer_first`, so `after_reply` runs `task_ownership::sync_claim` and then the default-branch fetch inside the Machine server after replying.
    - CLI `lf work create --run` (`creation.rs` -> `task_create.rs::after.run()`) sends `ServerOperation::TrackerSync { directory, target: TrackerSyncTarget::Claim { work_id } }` over `socket_path()` (best-effort; logs a warning if the server is unavailable, leaving the durable queued `tracker_actions` rows for the server's 15-second pass to drain once it runs), then always runs the default-branch fetch itself. The fetch has one owner per path and is never a fallback.
  - **Sibling trackers (Linear vs Asana):** Both traverse the exact same `tracker.sync` → `ops::tracker::sync_work` / `task_ownership::sync_claim` → `tracker/drain.rs` pipeline. Linear fetches unknown issues via `fetch_from_tracker` and asserts the Linear viewer assignee in `sync_claim`; Asana requires locally saved Tasks and skips viewer lookup. Both share `tracker_actions.error` clearing (`rebase_tracker_action` is Linear-only for `ActionKind::Order`).
  - **Chat vs Work session launches:** `lf work create --run` (Work session launch) routes its post-create `sync_claim` through `tracker.sync`. Plain chat sessions (Taskless conversations) never call `admit_task`; their provider-exit `planning_sync::check_directory` is out of scope (see Exclusions).
  - **Lost reply + same-field edit before retry:** First edit stays `sent` with an error (e.g. `"request timed out"`); a second edit on the same field enqueues a new `queued` row behind it without retiring the `sent` row. On retry through the hub server (`tracker.sync` / `watch_trackers`), a successful `look` clears the stale error on the `sent` row and settles it, then the newer `queued` edit sends and confirms so both hub and spoke keep the newer value with `error = NULL`.
  - **Wire & Swift mirrors:**
    - `rust/loopflow-execution/src/machine/wire.rs`: bump `REVISION` and `MIN_REVISION` 54 → 55; add `ServerOperation::TrackerSync` and `TrackerSyncTarget`.
    - `rust/loopflow/src/server/catalog.rs`: register `change("tracker.sync").only(Callers::LOCAL).internal()`.
    - `rust/loopflow/src/server/schema.rs`: allow `"tracker.sync"` alongside `"plan.sync"` for `directory` (needed for unregistered fresh-checkout issue fetch), register fixtures, regenerate `tests/fixtures/dto/server_schema.json`.
    - `swift/Loopflow/Services/ServerProtocol.swift`: bump `revision` and `minRevision` 54 → 55 (no Swift UI changes).

## Boundaries & security

- **Access boundary:** `tracker.sync` is restricted to `Callers::LOCAL` (same-user Unix socket only) and `Audience::Internal`. Tailscale, Loopback, and SSH peer connections calling `tracker.sync` are refused with `invalid` by the server's catalog admission gate (tested in `catalog::tests::restricted_operations_name_their_callers`). Update `docs/security.md` to list `tracker.sync` beside `plan.sync`.
- **Timeouts & recovery:**
  - `TrackerSyncTarget::Work` preserves the explicit 15s per-request HTTP timeout and 20-attempt pass budget; `Connection::open_at` has no short read timeout, and spoke SSH keeps its 90s budget.
  - `TrackerSyncTarget::Claim` preserves `sync_claim`'s 5-second `save_deadline()` budget; if the server is down or exits mid-call, the Task and its queued `tracker_actions` rows are already committed in SQLite.
  - A look's one write carries its outcome: `look_tracker_action(id, at, error: Option<&str>)` sets `looked_at` and `error` together (`None` after a successful look), so a repeated identical failure is still one write and no `clear_error` flag exists.
- **Security review:** Not required for a separate `lf security-review` pass — no auth mechanism, secret storage, credential forwarding, or remote/Tailscale auth surface changes; `tracker.sync` stays strictly same-user local socket (`Callers::LOCAL`).

## What goes

**Deleted / moved in this change:**
- `ops/task.rs::task_sync`, `ops/task.rs::sync_tracked_task`, `ops/task.rs::synced` → moved into `ops/tracker.rs` (`sync_work`) and removed from `ops/task.rs`.
- `ops/task.rs::sync_admitted` → deleted outright; `engine/creation.rs` calls `sync_claim` (served) or requests `TrackerSyncTarget::Claim` (CLI), then fetches the default branch.
- Direct CLI in-process `task::task_sync(...)` call in `rust/loopflow/src/lf/commands/tracker.rs`.
- Direct CLI in-process `task::sync_admitted(...)` execution from `engine/creation.rs`'s `After` closure, and the 'Git-only fallback' branch an earlier draft gave it.

**Exclusions (deliberately out of scope for LOO-1302):**
- Short planning saves (`ops/planning_sync.rs::sync_after_save` in `work create` without `--run`, `work update`, `complete`, `abandon`, `reopen`, `unassign`, `steer`) and `lf work claim` (`task_ownership::change`, which runs the same `sync_claim` in the CLI), admission `fetch_from_tracker` (`admit_task_run`, `prepare_task`, `resolve_saved_task`), `lf repo tracker connect`, `lf machine auth login`, `check_directory`, and Graph `watch_owned_work`. These are separate callers and keep `planning_refresh_lock` required.
- Removing `planning_refresh_lock` (kept because concurrent server tasks and remaining cross-process OAuth callers still need single-flight refresh-token rotation).
- Removing `Write::WorkLinkSync` (stays for Desktop/Mobile clients).

## Passes

Pass 1 complete in `4195a5c3c` — local tracker.sync, explicit Work and admitted Claim, schema revision 55. Passed headless recovery/stopped-server, admitted publication + assignee, spoke tracker status, 26 catalog/schema/fresh-home tests, architecture and repo rules. Use `--test integration` for machine_credentials and machine_commands. Keep Git origin identity for Linear fixtures and disable HTTPS with Git config. Remaining verification includes focused Linear/Asana tests alongside Pass 2.

### Pass 2 — Clear `tracker_actions.error` on advance and clean historical confirmed rows

- Update `SqliteStore::look_tracker_action` (`rust/loopflow-storage/src/sqlite/tracker_actions.rs`) to take the look's `error: Option<&str>` and write `looked_at=?2, error=?3` in its one statement; `Drain::look` (`rust/loopflow-execution/src/ops/tracker/drain.rs`) passes the failure text for a `sent` action instead of following with `tracker_action_error` (a `queued` action's failed look keeps `tracker_action_error`).
- Update `SqliteStore::rebase_tracker_action` to set `error=NULL` alongside `base_json=?2`.
- Create one additive migration via `uv run python scripts/new_migration.py clear_confirmed_tracker_action_errors`:
  ```sql
  UPDATE tracker_actions SET error=NULL WHERE phase='confirmed' AND error IS NOT NULL;
  ```
- Add tests:
  - In `rust/loopflow-storage/src/sqlite/tracker_actions.rs`: confirm `attempt_tracker_action`, `resolve_tracker_action(Confirmed)`, `look_tracker_action(.., None)`, and `rebase_tracker_action` all clear prior errors; confirm `look_tracker_action(.., Some(e))` records `e`; confirm `tracker_action_error` cannot write onto a `confirmed` row.
  - In `rust/loopflow-execution/src/ops/tracker/drain.rs`: lost-reply `sent` action with a prior `"Could not read the credential"` error clears `error` on a successful `look` that holds (`Decision::Hold`), and a lost-reply edit followed by a second edit to the same field reconciles to the newer value with `error = None`.
  - In `rust/loopflow-storage/src/migration_runner.rs`: migration clears `error` on `confirmed` rows while leaving `queued`, `sent`, and `retired` errors untouched.

### Pass 3 — Docs & verification

- Edited docs (written first in `write-docs`):
  - `docs/security.md` (added `tracker.sync` to the `Callers::LOCAL` list beside `plan.sync`)
  - `docs/work.md` (documented Machine-server routing and stopped-server refusal for `lf work link sync`, server-routed post-create claim sync for `lf work create --run`, remaining CLI-process saves, and `tracker_actions.error` clearing on advance)
  - `docs/dev/planning.md` (documented `tracker.sync` (`Work` / `Claim`) routing, why `planning_refresh_lock` stays, and `tracker_actions.error` clearing + cleanup migration)
- **Open detail from `write-docs`:** `plan.md` above wrote the stopped-server error as `"only the Machine server syncs with the tracker; run \`lf server status\` or \`lf server start\`"`, but `lf server start` does not exist (`ServerCommand` has `status`, `restart`, `mobile`; starting/registering the server is `lf install server`). Meanwhile `plan_hub::sync` simply wraps `Connection::open_at(&socket)` with `.context("only the Machine server syncs with a hub")?`, which renders `"only the Machine server syncs with a hub: Loopflow server unavailable; check \`lf server status\` and the selected installation"`. `docs/work.md` currently shows the `plan_hub::sync`-matching form (`only the Machine server syncs with the tracker: Loopflow server unavailable; check \`lf server status\` and the selected installation`) and notes `lf server status` / `lf install server`. Implement Pass 1 with `.context("only the Machine server syncs with the tracker")?` (matching `plan_hub::sync`) — or, if the error itself should name `lf install server`, update the example in `docs/work.md` to match.
- Run `cargo fmt`, `uv run python scripts/check_architecture.py`, `uv run python scripts/check_migrations.py`, `uv run python scripts/check_repo_rules.py`, and focused test suites (`loopflow-storage` `tracker_actions` + `migration_runner`, `loopflow-execution` `ops::tracker` + `ops::linear`, `loopflow` `server::catalog` + `server::schema` + `machine_credentials` + `machine_commands` tracker tests + `work/local_planning` fresh-home tests).

## Deferred findings

For `ship-review`. None blocks this Task.

1. **The CLI is still a tracker client on a hub.** `sync_after_save` (every `lf work update` / `complete` / `abandon` / `reopen` / `unassign` / `steer` and ownership placement) and `lf work claim` (`task_ownership::change` → `sync_claim`) still build a tracker in the CLI process, and `drain_repository` still writes a CLI-local failure ("Could not read the credential", "Could not open the planning store") onto every unconfirmed action in the repository. On `mini-heart` on 2026-12-28, 3,133 `queued` rows carry such text (1,090 "Could not open the planning store"). These commands run far more often than `lf work link sync`, so this is where the brief's symptom is produced today. *Separate outcome.* Cost after this Task: `lf work claim` is one call site (request `Claim` instead of calling `sync_claim` when not served); general saves need a third target for "drain this owner first, 5 s" or `Claim` generalized to an owner, and a decision on what a stopped server means for a save (today: attempt in-process; consistent choice: leave the rows for the server's 15-second pass and print the existing "Saved locally; pending" line). Only after that can `planning_refresh_lock` lose its cross-process half.
2. **Open-queue errors outlive their cause.** `tracker_action_error` writes are only ever replaced by the next attempt on that same action. A Home-wide failure stamped on thousands of rows stays on each until the queue reaches it. Deriving "the repository's tracker is unreachable: <reason>" as one repository-level fact (as `plan_carriers.error` does for the hub) would remove per-row copies. *Separate outcome, note.*
3. **What wrote the 4,266 rows is unidentified.** One batch at 2026-12-04 03:50:44 UTC, comments only. Nothing at the base commit reproduces it and nothing has recurred in ~5,700 later actions. *Note; no action unless it recurs after the cleanup migration.*
4. **`sync_task` / `sync_task_served` share the spoke branch.** If the split leaves two copies of the spoke SSH forward, fold them into one function taking the hub-local step. *This work, during implement, if it shows up.*
