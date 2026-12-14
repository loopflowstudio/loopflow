# Plan: Offline Store Verification & No-Auto-Start Install (`a7874d`)

## Outcome & Demo

**Outcome:** A migrated Loopflow store can be opened and verified through an explicit offline server mode (`lf server run --offline`) with zero recovery, retention, tracker sends, Hub exchange, `history.db` upgrade, `machines.public_name` overwrite, terminal adoption, or peer SSH effects. `lf install` supports `--no-start` (across `lf self install`, `lf install promote`, and `release/install.sh`) and never starts a server on a stopped Machine even if a stale socket file exists. The exact install/verification runbook, day-of SQLite count queries, and post-start recovery behavior live in [docs/dev/cutover-verification.md](docs/dev/cutover-verification.md).

**Headless acceptance demo:**
1. On a temp `LF_HOME` holding a migrated `loopflow.db` (seeded with open `agent_sessions`, `held_terminals`, dead-carrier `runs`, pending `tracker_actions`, `machines.public_name`, and a registered remote peer) plus a `history.db` at `PRAGMA user_version = 6`:
   - Start the server with `ServerMode::Offline` (`lf server run --offline`).
   - Query `Status`, `Read::WorkList`, `Read::MachinesState`, and `Read::MachineStateGet` over the local Unix socket — all succeed on protocol 35, with the registered peer reported `Unreachable { reason: "offline verification mode" }` (zero SSH attempts).
   - Send a write (`Operation::Write`), a peer connection (`ClientMessage::PeerRead`), a `Subscribe`, a `ServerOperation::PlanSync`, and a `Read::HarnessCatalog` — all are refused with `ErrorCode::Unavailable`.
   - Wait past startup tick intervals and shut down cleanly via `SIGTERM`/`SIGINT`: `loopflow.db` `PRAGMA data_version`/table contents (including `agent_sessions`, `held_terminals`, `runs`, `tracker_actions`, `usage_daily_rollups`, `plan_changes`, `machines.public_name`) and `history.db` (`PRAGMA user_version = 6`, file hash) are byte-for-byte unchanged, and `server.sock` is unlinked.
2. Focused Rust tests pass under the disk-budgeted env:
   ```bash
   env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
     CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 \
     cargo test -p loopflow --lib server::service::tests::offline \
     -- --nocapture < /dev/null
   env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
     CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 \
     cargo test -p loopflow --lib lf::commands::install:: < /dev/null
   ```

## Directions & Coordination Boundaries

Recorded from Task `a7874d` and review direction:
- **Zero external or recovery effects during offline verification:** no recovery, retention, tracker sends, Hub sync, terminal adoption, `machines.public_name` write, `history.db` upgrade, loopback bind, Tailscale remote bind, or peer SSH dialing.
- **Explicit supported offline verification path + tests:** `lf server run --offline` (preferred over relying on unguarded CLI fallbacks or external sandboxes).
- **Runbook location:** `docs/dev/cutover-verification.md` documenting the exact install/runbook sequence and day-of counts.
- **Sibling Task boundaries (do not cross):**
  - Keep store compatibility / fail-closed older-build gate & old-writer exclusion checklist in **Task `ed2bc9`**.
  - Keep durable pre-migration rollback snapshots (`loopflow.db` + `history.db` paired backup, sidecar cleanup, restore rehearsal) in **Task `7dddca`**.
- **Safety & workspace rules:**
  - Step 5E evidence is read-only at `/Users/jack/.lf/workspaces/loopflow-306e2db2/591524-step-5e-deep/.lf/scratch/5e/` (never modify shared scratch).
  - Never run a real install, promotion, deployment, live migration, or cutover, and never copy private logs into docs or repo files.
  - Do not run other Tasks or merge; publish for review with auto off.
  - Shared disk constraints: always pass `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2` on local builds/focused tests, unset `LF_*` on `cargo test` with `< /dev/null`, and run focused tests only (no full suites).

## Source of Truth & Affected Surfaces

### 1. Offline Server Mode (`lf server run --offline`)
Canonical server startup lives in `rust/loopflow/src/server/mod.rs` and `rust/loopflow/src/server/service.rs`.

**CLI & dispatch:**
- `rust/loopflow/src/lf/mod.rs`: change `ServerCommand::Run` to `ServerCommand::Run { #[arg(long)] offline: bool }`.
- `rust/loopflow/src/bin/lf.rs:1876`: match `ServerCommand::Run { .. }` so the server handles signals itself.
- `rust/loopflow/src/lf/commands/server.rs:119`: forward `ServerCommand::Run { offline }` to `crate::server::run(if *offline { ServerMode::Offline } else { ServerMode::Normal })`.

**Boot-time gating in `server/service.rs:run` (`ServerMode::Offline`):**
| Boot subsystem | Normal | Offline (`--offline`) | What it prevents |
|---|---|---|---|
| `authorize_server_start` | runs | runs | Still respects active switch fences |
| `transcript::watch::watch` | runs | skipped | Zero outside FS watches |
| `MachineEnvironment::snapshot` | runs (`$SHELL -lc`) | skipped | Zero external login-shell exec |
| `UnixListener::bind(&path)` (`0o600`) | runs | runs | Local protocol-35 verification socket |
| `Loopback::bind(&path)` | runs | skipped (`None`, `Err("offline verification mode")`) | Zero loopback TCP bind |
| `maintenance::start()` | runs | skipped | Zero `store::retention::prune`, `file_retention::prune`, `PRAGMA optimize` |
| `store::copy_public_name()` | runs | skipped | Zero overwrite of `machines.public_name` |
| `ops::tracker_events::watch_owned_work(None)` | runs | skipped | Zero Linear/Asana polls, zero `tracker_actions` drain, zero `planning_scope_checks.attempted_at` writes |
| `Registry::open(...)` | runs | skipped (`terminals = None`) | Zero `held.sock` bind, zero held-terminal adoption/settlement |
| `recovery::start(...)` | runs | skipped | Zero `reap_agent_processes`, `restart_runs`, `restart_waiting_runs`, `recover_conversations`, `rental::recovery::check`, `wake::Watcher`, `idle_shutdown::Watcher` |
| `plan_sync::start(...)` | runs | skipped (`plan = None`) | Zero Hub SSH exchange, zero `watch_trackers`, zero `refresh_local_usage_rollups` (which wrote `usage_daily_rollups`/`plan_changes`/`plan_unsent` and upgraded `history.db` 6→7) |
| `server.identity.read_until_known(...)` | `local_machine()` (rw open) | read-only open via `store::read_existing_registry()` + `store::machines::local_machine` | Zero read-write SQLite opens |
| `remote::manage(...)` | runs Tailscale listener | `std::future::pending()` (or disabled) | Zero Tailscale/HTTPS binds or `mobile.json` writes |
| Shutdown signals | `SIGTERM` | `SIGTERM` + `SIGINT` | Clean Ctrl-C stop unlinks `server.sock` |

**Request-time enforcement when `Server::offline == true`:**
- `Status` and `Hello` answer normally over the local Unix socket (wire DTOs unchanged; protocol 35 verified).
- In `admit(...)` (and `session(...)` before dispatch):
  - Reject any `Origin::Peer(_)` / `listed.machine` connection with `ErrorCode::Unavailable`.
  - Reject `ClientMessage::Subscribe` / `PeerSubscribe` with `ErrorCode::Unavailable` (prevents background store/peer subscription watchers).
  - Reject any operation where `spec.effect == Effect::Write` with `ErrorCode::Unavailable`.
  - Reject `Operation::Read(Read::HarnessCatalog { .. })` (spawns external harness CLI probes) with `ErrorCode::Unavailable`.
  - Reject `ServerOperation` variants that touch terminals, uploads, loopback, mobile, or plan sync (`SessionAttach`, `WorkspaceShellAttach`, `PageUrl`, `RequestUpload`, `MobileConfigure`, `PlanChanges`, `PlanTracker`, `PlanWatch`).
  - Allow local `Operation::Read` (and `MeasuredOperation::Read`), `ServerOperation::ServerDiagnostics`, `ServerOperation::MobileStatus` (answers disabled/offline without reading/writing Tailscale), `ServerOperation::SteerPreview` (local only), and `ServerOperation::SessionSteers` (local only).
- **Zero peer SSH dialing on reads:**
  - Add `super::machines::read_local_only(status.as_deref())` in `rust/loopflow/src/server/machines.rs`: reads `ops::machine_state::machine()` locally and marks every peer in `roster.peers` as `unreachable(machine, "offline verification mode".into())` without touching `PeerPool` or SSH.
  - In `service.rs:served` for `Operation::Read` when `offline`: dispatch `Read::MachinesState` to `machines::read_local_only`, and pass a `query` closure to `read_with` that returns `Err(anyhow!("offline verification mode: remote Machine reads are disabled"))` instead of calling `peers.query(...)`.
  - In `place_server_operation` when `offline`: never return `Placement::Peer` (return `Err(Error::new(ErrorCode::Unavailable, "offline verification mode: remote Machine operations are disabled"))` if a peer route would be needed).

### 2. Install Without Automatic Server Start (`--no-start` + Listening Check)
Canonical install code lives in `rust/loopflow/src/lf/commands/install.rs`, `rust/loopflow/src/lf/commands/install/published.rs`, and `release/install.sh`.

- **`--no-start` flag on install entrypoints:**
  - `SelfCommand::Install { dev, preview, stable, no_start, cmd }` (`lf/mod.rs`, `bin/lf.rs`, `install.rs`, `published.rs`).
  - `InstallCommand::Promote { ..., #[arg(long)] no_start: bool }` (`lf/mod.rs`, `install.rs`).
  - `release/install.sh`: accept `--no-start` (and `LF_INSTALL_NO_START=1`); pass `--no-start` to `"$src" install promote ...` and skip `lf install schedule` when set.
  - In `published::install` / `promote_build` / `run_release_installer`: propagate `no_start` via `--no-start` / `LF_INSTALL_NO_START=1`, and skip `schedule_after_install(...)` when `no_start` is true.
  - In `install.rs`:
    - `finish_switch` takes `start_services: bool` (false when `no_start` is true): when false, skips both `start(receipt)` (`start_fenced_server`) and `resume_switch_app(receipt)`.
    - `promote` skips `refresh_after_promotion()` when `no_start` is true and prints a clear next-step line (`lf server run --offline`, then `lf install server`).
- **Fix stale-socket auto-start in `refresh_after_promotion()` (`install.rs:3164`):**
  - Replace bare `if !socket.exists() { return Ok(()); }` with checking whether a server is actually listening:
    `if !loopflow_execution::machine::client::status_at(&socket)?.listening { return Ok(()); }`
  - Extract a testable helper `should_refresh_after_promotion(socket: &Path) -> Result<bool>` so unit tests pin that a missing socket AND a dead/stale socket file both return `false`, while an actively listening socket returns `true`.
  - This guarantees that even on an unfenced upgrade without `--no-start` (such as invoking an older `0.16.1+a9c2ac935` `lf install` on an already-quiesced Machine), promotion does not start a server that was stopped.
- **Note on `a_same_epoch_update_does_not_fence_the_server`:** keep existing epoch-fence semantics untouched; add tests pinning `--no-start` on both fenced and unfenced promotion paths, `refresh_after_promotion` on stale vs listening sockets, CLI parsing, and `release/install.sh --no-start`.

### 3. Cutover Verification Runbook (`docs/dev/cutover-verification.md`)
- New doc `docs/dev/cutover-verification.md` (linked from `docs/dev/reference-cutover.md` without touching `docs/dev/index.md` / `index.html`):
  1. Scope & cross-references (`ed2bc9` for old-writer exclusion & compatibility gate; `7dddca` for paired `loopflow.db` + `history.db` rollback snapshot and restore).
  2. Pre-cutover checks: `machines.public_name` vs `~/.lf/config.yaml` (`machine.public`), plus exact read-only SQLite queries for day-of counts (live primary Runs, Runs naming a carrier PID, waiting checkpoints, open recorded Sessions, held terminals, pending `tracker_actions`, `plan_unsent`, `history.db` `user_version`), accompanied by the 2026-12-14 Step 5E rehearsal counts for laptop and mini-heart.
  3. Exact install sequence without automatic server start (`install.sh --no-start` / candidate `install promote --no-start`, verifying `lf server status` stays `ready: false`).
  4. Offline verification pass (C.2.2): starting `lf server run --offline`, running `PRAGMA integrity_check`, `PRAGMA foreign_key_check`, ledger frontier check, current-table anti-join & edge queries (`task_creation_intents`, `task_changes`, `project_changes`, `task_state_deliveries`, `task_comment_deliveries`), protocol-35 read checks (`lf server status`, `lf machine doctor --json`, `lf work ls --json`, `lf machine state --json`, `lf ready --json`, `lf session ls --json`, `lf worktree ls --json`, `lf config show --json`), verifying double-reopen zero-mutation, and stopping cleanly.
  5. Exact code-grounded description of what first normal `lf install server` boot will do to live/stopped Runs, waiting checkpoints, Sessions, held terminals, `tracker_actions`, `usage_daily_rollups`, `history.db`, and `machines.public_name`, marking the point where DB-file rollback ends.
  6. Go-live steps (`lf install server`, `lf install schedule`, Desktop launch, live smoke checks).

## Boundaries & Security

- **Zero wire DTO changes:** `Status`, `Welcome`, `ServerDiagnostics`, and all `Read`/`Write` payloads stay identical on protocol 35 (no Swift mirror or `tests/fixtures/dto/` churn).
- **Local socket permissions unchanged:** `lf server run --offline` binds the same `0o600` per-`LF_HOME` Unix socket; no TCP/loopback/Tailscale ports open.
- **No `lf security-review` required:** no changes to auth, secrets, Modal/Daytona forwarding, Tailscale mobile auth, telemetry, or release publishing credentials; `--offline` strictly reduces the server's attack surface and outbound I/O to zero.
- **Read-only store guarantee:** `server::service::run` in `Offline` mode opens `loopflow.db` only via `open_read_only_validated` (never `open_sqlite` / `open_existing_store` / `open_for_promotion`) and attaches existing `history.db` read-only (`mode=ro`).

## What Goes (Deletions & Exclusions)

- **Deletions:** None. This change adds explicit offline verification and `--no-start` gating and tightens `refresh_after_promotion`'s listener check without retiring existing paths.
- **Explicit exclusions:**
  - No changes to store forward-compatibility / `pending_migrations` / `validate_applied_schema` (owned by `ed2bc9`).
  - No changes to pre-migration backup retention or `history.db` automatic snapshots (owned by `7dddca`).
  - No live install, promotion, migration, or server start on this Machine or `mini-heart`.
  - No edits to `docs/dev/index.md` / `docs/dev/index.html` or `/Users/jack/.lf/workspaces/loopflow-306e2db2/591524-step-5e-deep/.lf/scratch/`.

## Passes

### Pass 1: Explicit offline server verification mode (`lf server run --offline`) & zero-effect proof test
- Add `ServerMode::{Normal, Offline}` in `rust/loopflow/src/server/mod.rs` and `ServerCommand::Run { #[arg(long)] offline: bool }` in `rust/loopflow/src/lf/mod.rs`, wiring `bin/lf.rs` and `lf/commands/server.rs`.
- Gate all boot-time background workers, `copy_public_name`, `Registry::open`, `Loopback`, `remote::manage`, `transcript::watch`, `MachineEnvironment::snapshot`, and read-write identity lookup in `server/service.rs`.
- Enforce read-only local-only admission in `service.rs` (`admit`, `session`, `served`, `place_server_operation`) and add `machines::read_local_only` in `server/machines.rs`.
- Add focused tests in `server/service.rs` proving:
  - Offline server starts cleanly on a migrated store seeded with open Sessions, held terminals, a dead-carrier Run, pending `tracker_actions`, `machines.public_name`, a registered remote peer, and a v6 `history.db`.
  - `Status`, `WorkList`, `MachineStateGet`, and `MachinesState` succeed (peer reported `Unreachable: offline verification mode`, zero SSH).
  - Writes, `Subscribe`, `PeerRead`, `PlanSync`, and `HarnessCatalog` are refused with `ErrorCode::Unavailable`.
  - After startup + reads + clean shutdown, `loopflow.db` rows/counts/`machines.public_name` and `history.db` (`user_version = 6` + file bytes) are completely untouched, and the socket is removed.
- **Verify:** run focused `cargo test -p loopflow --lib server::service::tests::offline` and `lf::tests` with disk-budget env vars and `LF_*` unset.

### Pass 2: Install `--no-start` & `refresh_after_promotion` listener gate
- Add `--no-start` to `SelfCommand::Install`, `InstallCommand::Promote`, `published.rs`, `install.rs` (`promote`, `finish_switch`), and `release/install.sh` (including `LF_INSTALL_NO_START=1`).
- Tighten `refresh_after_promotion()` via `should_refresh_after_promotion(socket)` checking `status_at(socket)?.listening`.
- Add focused tests in `rust/loopflow/src/lf/mod.rs`, `rust/loopflow/src/lf/commands/install.rs`, `rust/loopflow/src/lf/commands/install/epoch_fence_tests.rs`, and `rust/loopflow/src/lf/commands/install/published.rs` pinning:
  - CLI parsing of `lf self install --no-start` and `lf self install promote --no-start`.
  - `finish_switch` with `start_services = false` invokes neither server start nor app resume even on a fenced switch where the server/app was running.
  - `should_refresh_after_promotion` returns `false` for missing and stale (non-listening) sockets, and `true` only for a live listening socket.
  - `release/install.sh --no-start` passes `--no-start` to `install promote` and skips `install schedule` (using a stubbed temp dir, never touching real home/install).
- **Verify:** run focused `cargo test -p loopflow --lib lf::commands::install::` and `lf::tests::install_` with disk-budget env vars and `LF_*` unset.

### Pass 3: Cutover verification runbook & repo gates
- Write `docs/dev/cutover-verification.md` with the exact install/runbook sequence, day-of SQLite count queries + Step 5E 2026-12-14 baseline figures, C.2.2 offline verification commands, and code-grounded post-start recovery behavior.
- Add a concise pointer link from `docs/dev/reference-cutover.md` to `docs/dev/cutover-verification.md`.
- Run `cargo fmt --check`, `uv run python scripts/check_repo_rules.py`, and `uv run python scripts/check_architecture.py` (without running full suites).
