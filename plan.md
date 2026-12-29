# LOO-1302 Plan: Route CLI tracker sync through the Machine server and clear `tracker_actions.error` on advance

## Outcome & demo

On a hub Machine, explicit CLI tracker sync (`lf work link sync <WORK>`, aliases `lf task sync` / `lf work sync`, including spoke SSH forwards) and post-create admitted sync (`lf work create --run`) execute tracker I/O inside the local Machine server rather than opening a second tracker client in the CLI process. `ops/task.rs` no longer owns `task_sync` or `sync_admitted`. Every forward advance of a `tracker_actions` row clears stale `error` text (including successful lost-reply looks and multi-request rebases), and existing `confirmed` rows carrying stale errors are cleaned up on upgrade.

**Headless acceptance check (demo):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test machine_credentials headless_linear_credentials_publish_and_recover_without_keychain < /dev/null
```

With a `MachineServer` running for the test home (carrying `LF_TEST_MACHINE_LINEAR_URL`) and the CLI process invoked **without** `LF_TEST_MACHINE_LINEAR_URL`, `lf work link sync <id>` publishes both Tasks through the Machine server (proving the CLI never dials the tracker directly), refuses with `"only the Machine server syncs with the tracker"` when the server is stopped, and leaves zero non-null `error` values on `confirmed` `tracker_actions` rows after key recovery.

## Noun inventory

| Noun | Disposition | Reason / target |
| --- | --- | --- |
| `ops/task.rs::task_sync` (+ `sync_tracked_task`, `synced`) | **deleted** (moved to `ops/tracker.rs::sync_work`) | Removes explicit tracker-sync client orchestration from `ops/task.rs`; executed only inside the Machine server (and unit tests). |
| `ops/task.rs::sync_admitted` | **deleted** (moved to `ops/tracker.rs::sync_admitted`) | Removes post-create tracker client from `ops/task.rs`; server executes `ops::tracker::sync_admitted`, CLI forwards via `ServerOperation::TrackerSync`. |
| `ServerOperation::TrackerSync` (`kind: "tracker.sync"`) + `TrackerSyncTarget` (`Work` \| `Admitted`) | **survives** (new, `Callers::LOCAL`, `Audience::Internal`) | Local-socket-only RPC letting CLI `lf work link sync` (which may target an unimported tracker key in an unregistered checkout) and CLI `lf work create --run` delegate tracker I/O to the Machine server without widening public `Write::WorkLinkSync`. |
| `Write::WorkLinkSync` (`kind: "work.link.sync"`) | **survives** | Public Desktop/Mobile/peer write taking a canonical `WorkId`; calls server-side sync directly without self-dialing the local socket. |
| `ServerOperation::PlanSync` (`kind: "plan.sync"`) | **survives** | Distinct job: hub-spoke carrier exchange (`plan.apply` / `plan.changes`). Keeping `tracker.sync` separate avoids mixing carrier exchange with tracker I/O. |
| `ops/linear.rs::planning_refresh_lock` | **survives** | **Probe result:** cannot be dropped. It serializes single-use OAuth refresh-token rotation across concurrent server tasks (`watch_trackers`, `watch_owned_work`, `boundary::turn_end`, `after_reply`, `tracker.sync`) AND remaining cross-process callers (`machine/credentials.rs::renewed_planning_token`, `lf repo tracker connect`, CLI `sync_after_save`, Graph `watch_owned_work`). |
| `tracker_actions.error` transitions (`attempt_tracker_action`, `resolve_in`, `look_tracker_action`, `rebase_tracker_action`) | **survives** (tightened) | **Probe result:** `attempt_tracker_action` and `resolve_in(Confirmed)` already set `error=NULL`, and `tracker_action_error` already guards `phase IN ('queued','sent')`. `look_tracker_action` (on successful look) and `rebase_tracker_action` did NOT clear `error`; both now clear `error=NULL` when advancing. |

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
    - Served `Write::WorkCreate` runs under `journal::request::answer_first`, so `after_reply` runs `ops::tracker::sync_admitted` directly inside the Machine server after replying.
    - CLI `lf work create --run` (`creation.rs` -> `task_create.rs::after.run()`) sends `ServerOperation::TrackerSync { directory, target: TrackerSyncTarget::Admitted { work_id } }` over `socket_path()` (best-effort; logs warning if the server is unavailable and runs only the local Git default-branch fetch, leaving the durable queued `tracker_actions` rows for the server to drain when started).
  - **Sibling trackers (Linear vs Asana):** Both traverse the exact same `tracker.sync` → `ops::tracker::sync_work` / `ops::tracker::sync_admitted` → `tracker/drain.rs` pipeline. Linear fetches unknown issues via `fetch_from_tracker` and asserts the Linear viewer assignee on `sync_admitted`; Asana requires locally saved Tasks and skips viewer lookup. Both share `tracker_actions.error` clearing (`rebase_tracker_action` is Linear-only for `ActionKind::Order`).
  - **Chat vs Work session launches:** `lf work create --run` (Work session launch) routes its `sync_admitted` through `tracker.sync`. Plain chat sessions (Taskless conversations) never call `admit_task` / `sync_admitted`; their provider-exit `planning_sync::check_directory` is out of scope (see Exclusions).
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
  - `TrackerSyncTarget::Admitted` preserves the 5-second `save_deadline()` budget for `sync_claim` + best-effort default-branch Git fetch; if the server is down or exits mid-call, the Task and its queued `tracker_actions` rows are already committed in SQLite.
  - `look_tracker_action` only clears `error=NULL` when the look succeeded (`Ok`), avoiding double `store_revisions` bumps on repeated identical look failures.
- **Security review:** Not required for a separate `lf security-review` pass — no auth mechanism, secret storage, credential forwarding, or remote/Tailscale auth surface changes; `tracker.sync` stays strictly same-user local socket (`Callers::LOCAL`).

## What goes

**Deleted / moved in this change:**
- `ops/task.rs::task_sync`, `ops/task.rs::sync_tracked_task`, `ops/task.rs::synced` → moved into `ops/tracker.rs` (`sync_work`) and removed from `ops/task.rs`.
- `ops/task.rs::sync_admitted` → moved into `ops/tracker.rs` (`sync_admitted`) and removed from `ops/task.rs`.
- Direct CLI in-process `task::task_sync(...)` call in `rust/loopflow/src/lf/commands/tracker.rs`.
- Direct CLI in-process `task::sync_admitted(...)` execution from `engine/creation.rs`'s `After` closure.

**Exclusions (deliberately out of scope for LOO-1302):**
- Short planning saves (`ops/planning_sync.rs::sync_after_save` in `work create` without `--run`, `work update`, `complete`, `abandon`, `reopen`, `claim`, `unassign`, `steer`), admission `fetch_from_tracker` (`admit_task_run`, `prepare_task`, `resolve_saved_task`), `lf repo tracker connect`, `lf machine auth login`, `check_directory`, and Graph `watch_owned_work`. These are separate callers and keep `planning_refresh_lock` required.
- Removing `planning_refresh_lock` (kept because concurrent server tasks and remaining cross-process OAuth callers still need single-flight refresh-token rotation).
- Removing `Write::WorkLinkSync` (stays for Desktop/Mobile clients).

## Passes

### Pass 1 — Wire `tracker.sync`, move sync execution out of `ops/task.rs`, and route CLI syncs through the Machine server

- Add `ServerOperation::TrackerSync { directory, target: TrackerSyncTarget }` (`Work { selector }` | `Admitted { work_id }`) in `rust/loopflow-execution/src/machine/wire.rs`; bump `REVISION`/`MIN_REVISION` 54 → 55 in Rust and `swift/Loopflow/Services/ServerProtocol.swift`.
- Register `tracker.sync` (`Callers::LOCAL`, `Audience::Internal`, `Replay::Body`) in `rust/loopflow/src/server/catalog.rs`, add DTO fixtures (`tracker_sync.json`, `tracker_sync_admitted.json` + responses) in `rust/loopflow-execution/tests/fixtures/dto/server/`, update `rust/loopflow/src/server/schema.rs`, and regenerate `tests/fixtures/dto/server_schema.json`.
- Move `task_sync` (+ `sync_tracked_task`, `synced`) and `sync_admitted` from `rust/loopflow-execution/src/ops/task.rs` into `rust/loopflow-execution/src/ops/tracker.rs` (`sync_work`, `sync_admitted`), and add local-socket client helpers (`request_sync_work`, `request_sync_admitted`) using `Connection::open_at(&socket_path()?)`.
- Wire `Operation::Server(ServerOperation::TrackerSync { .. })` in `rust/loopflow/src/server/service.rs` on `spawn_blocking`.
- Split `rust/loopflow/src/lf/commands/tracker.rs` into CLI dispatch (`sync_task`: fresh-home/corrupt-store check → spoke SSH → no-tracker local check → `request_sync_work` over local socket) and served dispatch (`sync_task_served` for `Write::WorkLinkSync`: spoke SSH → direct `ops::tracker::sync_work` inside the server).
- Update `rust/loopflow-execution/src/engine/creation.rs::start_conversation` so `after_reply` runs `ops::tracker::sync_admitted` directly inside the server while the CLI `After` closure calls `ops::tracker::request_sync_admitted` (falling back to Git-only default-branch fetch if the server is stopped).
- Update `ops/linear/*_tests.rs` calls from `ops::task::task_sync` to `ops::tracker::sync_work`; update `rust/loopflow/tests/machine_credentials.rs::headless_linear_credentials_publish_and_recover_without_keychain` to start a `MachineServer` with `LF_TEST_MACHINE_LINEAR_URL` (keeping the CLI env without that URL to prove tracker I/O runs only in the server), and add a test asserting `lf work link sync` refuses with `"only the Machine server syncs with the tracker"` when the server is stopped and routes `lf work create --run` post-create sync through the server.

### Pass 2 — Clear `tracker_actions.error` on advance and clean historical confirmed rows

- Update `SqliteStore::look_tracker_action` (`rust/loopflow-storage/src/sqlite/tracker_actions.rs`) to accept `clear_error: bool` and set `error=NULL` when `clear_error` is true; update `Drain::look` (`rust/loopflow-execution/src/ops/tracker/drain.rs`) to pass `observed.is_ok()` so a successful look clears any prior stale error while a repeated failure does not churn `store_revisions`.
- Update `SqliteStore::rebase_tracker_action` to set `error=NULL` alongside `base_json=?2`.
- Create one additive migration via `uv run python scripts/new_migration.py clear_confirmed_tracker_action_errors`:
  ```sql
  UPDATE tracker_actions SET error=NULL WHERE phase='confirmed' AND error IS NOT NULL;
  ```
- Add tests:
  - In `rust/loopflow-storage/src/sqlite/tracker_actions.rs`: confirm `attempt_tracker_action`, `resolve_tracker_action(Confirmed)`, `look_tracker_action(..., true)`, and `rebase_tracker_action` all clear prior errors; confirm `look_tracker_action(..., false)` preserves the error; confirm `tracker_action_error` cannot write onto a `confirmed` row.
  - In `rust/loopflow-execution/src/ops/tracker/drain.rs`: lost-reply `sent` action with a prior `"Could not read the credential"` error clears `error` on a successful `look` that holds (`Decision::Hold`), and a lost-reply edit followed by a second edit to the same field reconciles to the newer value with `error = None`.
  - In `rust/loopflow-storage/src/migration_runner.rs`: migration clears `error` on `confirmed` rows while leaving `queued`, `sent`, and `retired` errors untouched.

### Pass 3 — Docs & verification

- Update `docs/security.md` (add `tracker.sync` to the `Callers::LOCAL` list), `docs/dev/planning.md`, and `docs/work.md` (note that `lf work link sync` on a hub routes through the local Machine server).
- Run `cargo fmt`, `uv run python scripts/check_architecture.py`, `uv run python scripts/check_migrations.py`, `uv run python scripts/check_repo_rules.py`, and focused test suites (`loopflow-storage` `tracker_actions` + `migration_runner`, `loopflow-execution` `ops::tracker` + `ops::linear`, `loopflow` `server::catalog` + `server::schema` + `machine_credentials` + `machine_commands` tracker tests + `work/local_planning` fresh-home tests).
