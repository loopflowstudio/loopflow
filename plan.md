# Plan: A held Machine — verify a migrated store before effects start (`a7874d`)

## Outcome & Demo

**Outcome:** A Machine home can be **held**. While `<LF_HOME>/verification-hold` exists, every server start — launchd/systemd, `lf install server`, Desktop, an agent launch, another Machine's `lf server connect` — comes up as a held server: local reads on protocol 35, and zero recovery, retention, tracker sends, Hub exchange, `history.db` upgrade, `machines.public_name` overwrite, terminal adoption, loopback/Tailscale bind, or peer SSH. `lf install --hold` places the hold before the store advances; `lf server resume` removes it and replaces the held server with a normal one. The runbook, day-of count queries, and what the first normal boot does live in [docs/dev/cutover-verification.md](docs/dev/cutover-verification.md).

**Why a hold and not two flags (concept review, 2026-12-14):** the earlier plan had `lf install --no-start` plus `lf server run --offline`. Neither keeps a Machine stopped. `swift/LaunchAgents/com.loopflow.server.plist` is `RunAtLoad` + `KeepAlive`, and `installation::server::ensure()` is reached from `lf install server` (Desktop `ServerClient.swift:188`, every agent launch `harness/agent_process.rs:164`, `transport/connection.rs:344`), `lf server connect` (a peer's SSH dial, `server/connect.rs:17`), `connect_or_start` (`lf ready --subscribe`, `lf page`, transcripts) and mobile enable. Any of them, in the gap before the offline server binds or after it stops, starts a normal server on the unverified store. Mode therefore belongs to the Machine home, read where both `ensure()` and `service::run` already ask permission (`authorize_server_start`), not to one process's argv.

**Headless acceptance demo:**
1. On a temp `LF_HOME` holding a migrated `loopflow.db` (seeded with open `agent_sessions`, `held_terminals`, dead-carrier `runs`, pending `tracker_actions`, `machines.public_name`, and a registered remote peer) plus a `history.db` at `PRAGMA user_version = 6`:
   - `lf server hold`, then start the server the ordinary way (`lf install server`, i.e. `ensure()`; no special argv).
   - Every read the runbook lists (`Status`, `Read::WorkList`, `Read::MachinesState`, `Read::MachineStateGet`, `Read::MachineDoctor`, the `lf ready`, `lf session ls`, `lf worktree ls`, `lf config show` reads) succeeds over the local socket, with the registered peer reported `Unreachable { reason: "held for store verification" }` and zero SSH attempts. `lf machine doctor` shows a row saying the Machine is held and since when.
   - A write (`Operation::Write`), a peer connection (`ClientMessage::PeerRead`), a `Subscribe`, a `ServerOperation::PlanSync`, and a `Read::HarnessCatalog` are refused with `ErrorCode::Unavailable` and a message naming `lf server resume`.
   - Wait past startup tick intervals, stop with `SIGTERM`, start again, stop again: `loopflow.db` table contents (including `agent_sessions`, `held_terminals`, `runs`, `tracker_actions`, `usage_daily_rollups`, `plan_changes`, `planning_scope_checks`, `machines.public_name`) and `history.db` (`user_version = 6`, file hash) are unchanged, and `server.sock` is unlinked.
   - `lf server resume`: the hold file is gone, a new `instance` answers `Status`, and a write is admitted.
2. `install promote --hold` on a temp home: the hold exists before the store advances and survives a failed promotion; whichever starter runs next gets a held server.
3. Focused Rust tests pass under the disk-budgeted env:
   ```bash
   env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
     CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 \
     cargo test -p loopflow --lib server::service::tests::held \
     -- --nocapture < /dev/null
   env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
     CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 \
     cargo test -p loopflow --lib lf::commands::install:: < /dev/null
   ```

## Directions & Coordination Boundaries

Recorded from Task `a7874d` and review direction:
- **Zero external or recovery effects during offline verification:** no recovery, retention, tracker sends, Hub sync, terminal adoption, `machines.public_name` write, `history.db` upgrade, loopback bind, Tailscale remote bind, or peer SSH dialing.
- **Explicit supported offline verification path + tests** (preferred over relying on unguarded CLI fallbacks or external sandboxes). The recorded spelling was `lf server run --offline`; this plan keeps the supported path and its tests but moves the mode from that flag to the hold. Challenged constraint, see `.lf/scratch/questions.md` Q1.
- **Task `a7874d` "Done when" 2** reads "`lf install` either stops before server start for this upgrade or the runbook replaces it with explicit steps; a test pins which." Under a hold `lf install` keeps its start logic and what starts is held; the pinned test is that no starter can bring up effects while the hold exists. Same Q1.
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

### 1. The hold (`rust/loopflow-execution/src/installation/server.rs`)
- One file, `<LF_HOME>/verification-hold`, beside `loopflow.db` so it survives a reboot (the socket and lock files live under `/private/tmp`). Body: one JSON line with `held_at`. Presence is the whole state.
- One type: `ServerStart::{Normal, Held}`, returned by `start_mode(home)`. `service::run` reads it right after `authorize_server_start`, under the admission lock. `mod.rs::run` and `ServerCommand::Run` are unchanged: no `--offline`, no `ServerMode` argument, no extra `SIGINT` handler (the supervisor stops it with `SIGTERM` as today).
- `set_hold(home, held: bool)`: write or remove the file; if a server is listening, replace it through the same `register(home, executable, replace = true)` path `ensure()` uses for a server of another build, and wait for a `Status` whose `instance` differs. `lf server hold` and `lf server resume` are the two callers (`lf/mod.rs` `ServerCommand`, `lf/commands/server.rs`).
- `lf machine doctor` gains a row for the hold (confirm doctor rows are a generic list before relying on this; if adding a row changes a wire shape, see Q2).
- The name "offline" is already taken: `server::machines::read_offline` and `Read::read()` mean "the CLI reading with no server". The new mode is **held** everywhere (type, messages, tests, docs).

### 2. What a held server skips (`server/service.rs:run`)
| Boot subsystem | Normal | Held | What it prevents |
|---|---|---|---|
| `authorize_server_start` | runs | runs | Still respects active switch fences |
| `transcript::watch::watch` | runs | skipped | Zero outside FS watches |
| `MachineEnvironment::snapshot` | runs (`$SHELL -lc`) | skipped | Zero external login-shell exec |
| `UnixListener::bind(&path)` (`0o600`) | runs | runs | Local protocol-35 socket |
| `Loopback::bind(&path)` | runs | skipped (`None`, `Err("held for store verification")`) | Zero loopback TCP bind |
| `maintenance::start()` | runs | skipped | Zero `store::retention::prune`, `file_retention::prune`, `PRAGMA optimize` |
| `store::copy_public_name()` | runs | skipped | Zero overwrite of `machines.public_name` |
| `ops::tracker_events::watch_owned_work(None)` | runs | skipped | Zero Linear/Asana polls, zero `tracker_actions` drain, zero `planning_scope_checks.attempted_at` writes |
| `Registry::open(...)` | runs | skipped (`terminals = None`) | Zero `held.sock` bind, zero held-terminal adoption/settlement |
| `recovery::start(...)` | runs | skipped | Zero `reap_agent_processes`, `restart_runs`, `restart_waiting_runs`, `recover_conversations`, `rental::recovery::check`, `wake::Watcher`, `idle_shutdown::Watcher` |
| `plan_sync::start(...)` | runs | skipped (`plan = None`) | Zero Hub SSH exchange, zero `watch_trackers`, zero `refresh_local_usage_rollups` (wrote `usage_daily_rollups`/`plan_changes`/`plan_unsent`, upgraded `history.db` 6→7) |
| `server.identity.read_until_known(...)` | `local_machine()` (rw open) | read-only via `store::read_existing_registry()` + `store::machines::local_machine` | Zero read-write SQLite opens |
| `remote::manage(...)` | runs Tailscale listener | not started | Zero Tailscale/HTTPS binds or `mobile.json` writes |

**Admission while held — one rule from the catalog, not a list of variants.** `server/catalog.rs` already gives every operation an `effect` and `callers`. In `admit(...)`:
- `Status` and `Hello` answer as today (wire DTOs unchanged).
- Refuse `Origin::Peer(_)`, `Subscribe`/`PeerSubscribe`, and any spec whose `effect != Effect::Read`, with `ErrorCode::Unavailable` and "This Machine is held for store verification. Run `lf server resume` to start it."
- Reads that reach outside the store are the only named exceptions; today that is `Read::HarnessCatalog` (spawns harness CLIs). Find others by grepping read handlers for process spawns and network, and refuse each by the same message. `ServerOperation` variants that need a terminal registry, loopback, mobile, or plan handle fail on the `None` they were given; do not also enumerate them.
- Peer dialing on reads: when held, `Read::MachinesState` reports every roster peer `Unreachable { reason: "held for store verification" }` without touching `PeerPool`; the `query` closure passed to `read_with` returns the same refusal; `place_server_operation` never returns `Placement::Peer`. Extend `machines::read` with the held case rather than adding a third sibling of `read`/`read_offline`.

### 3. Install (`lf/commands/install.rs`, `install/published.rs`, `release/install.sh`)
- `--hold` on `lf install`, `lf install promote`, and `release/install.sh` (also `LF_INSTALL_HOLD=1`, because the released `0.16.1+a9c2ac935` `lf install` that fetches this build cannot pass a flag it does not know; confirm the variable reaches `install.sh` through `run_release_installer`). It calls `set_hold(home, true)` before `advance_switch_store`, so a promotion that fails midway still leaves the Machine held.
- Nothing else in install changes: `finish_switch`, `start_fenced_server`, `resume_switch_app`, `refresh_after_promotion`, and `schedule_after_install` keep their signatures and behavior. A server they start is held. A scheduled `lf install` during the hold is harmless for the same reason.
- Not in this plan any more: `--no-start`, `LF_INSTALL_NO_START`, `finish_switch(start_services)`, skipping `install schedule`, and the `should_refresh_after_promotion` listener check (moved to Deferred findings).

### 4. Cutover Verification Runbook (`docs/dev/cutover-verification.md`)
- New doc `docs/dev/cutover-verification.md` (linked from `docs/dev/reference-cutover.md` without touching `docs/dev/index.md` / `index.html`):
  1. Scope & cross-references (`ed2bc9` for old-writer exclusion & compatibility gate; `7dddca` for paired `loopflow.db` + `history.db` rollback snapshot and restore).
  2. Pre-cutover checks: `machines.public_name` vs `~/.lf/config.yaml` (`machine.public`), plus exact read-only SQLite queries for day-of counts (live primary Runs, Runs naming a carrier PID, waiting checkpoints, open recorded Sessions, held terminals, pending `tracker_actions`, `plan_unsent`, `history.db` `user_version`), accompanied by the 2026-12-14 Step 5E rehearsal counts for laptop and mini-heart.
  3. Exact install sequence under a hold (`LF_INSTALL_HOLD=1` / `install.sh --hold` / candidate `install promote --hold`), then `lf machine doctor` showing the Machine held. Desktop stays quit until resume.
  4. Held verification pass (C.2.2): the held server (started by `lf install server` or the supervisor), running `PRAGMA integrity_check`, `PRAGMA foreign_key_check`, ledger frontier check, current-table anti-join & edge queries (`task_creation_intents`, `task_changes`, `project_changes`, `task_state_deliveries`, `task_comment_deliveries`), protocol-35 read checks (`lf server status`, `lf machine doctor --json`, `lf work ls --json`, `lf machine state --json`, `lf ready --json`, `lf session ls --json`, `lf worktree ls --json`, `lf config show --json`), and a stop/start/stop of the held server with zero mutation.
  5. Exact code-grounded description of what the first normal boot after `lf server resume` will do to live/stopped Runs, waiting checkpoints, Sessions, held terminals, `tracker_actions`, `usage_daily_rollups`, `history.db`, and `machines.public_name`, marking the point where DB-file rollback ends.
  6. Go-live steps (`lf server resume`, Desktop launch, live smoke checks). Both Machines are held before either is resumed; a held Machine refuses the other's dial with the hold message.

## Boundaries & Security

- **Zero wire DTO changes:** `Status`, `Welcome`, `ServerDiagnostics`, and all `Read`/`Write` payloads stay identical on protocol 35 (no Swift mirror or `tests/fixtures/dto/` churn). Whether `Status` should say `held` is Q2.
- **Local socket permissions unchanged:** a held server binds the same `0o600` per-`LF_HOME` Unix socket; no TCP/loopback/Tailscale ports open.
- **No `lf security-review` required:** no changes to auth, secrets, Modal/Daytona forwarding, Tailscale mobile auth, telemetry, or release publishing credentials; a hold only reduces what the server does.
- **Read-only store guarantee:** a held server opens `loopflow.db` only through read-only opens (`open_read_only_validated` / `read_existing_registry`), never `open_sqlite` / `open_existing_store` / `open_for_promotion`, and attaches `history.db` `mode=ro`. This is a claim about every read the runbook runs, so the zero-mutation test sends exactly that list (demo step 1), not a sample of it.

## What Goes (Deletions & Exclusions)

- **Deleted from the earlier plan before any code:** `ServerMode` as a `run` argument, `lf server run --offline`, the offline-only `SIGINT` handler, `--no-start` and its plumbing through four entrypoints, `machines::read_local_only`.
- **Explicit exclusions:**
  - No changes to store forward-compatibility / `pending_migrations` / `validate_applied_schema` (owned by `ed2bc9`). Stopping the old server before an unfenced migration is that Task's old-writer exclusion, not the hold.
  - No changes to pre-migration backup retention or `history.db` automatic snapshots (owned by `7dddca`).
  - No live install, promotion, migration, or server start on this Machine or `mini-heart`.
  - No edits to `docs/dev/index.md` / `docs/dev/index.html` or `/Users/jack/.lf/workspaces/loopflow-306e2db2/591524-step-5e-deep/.lf/scratch/`.

## Passes

### Pass 1: The hold and the held server
- `ServerStart`, `start_mode`, `set_hold` in `installation/server.rs`; `lf server hold` / `lf server resume`; doctor row.
- Gate boot subsystems and admission in `server/service.rs` on `ServerStart::Held`; held case in `machines::read`.
- Tests in `server/service.rs` (`tests::held_*`) for demo step 1, started through `ensure()` rather than a test-only entry, plus one test per starter that matters in real use: a peer `lf server connect` against a held, stopped home gets a held server and an `Unavailable` refusal.
- **Verify:** `cargo test -p loopflow --lib server::service::tests::held` with the disk-budget env and `LF_*` unset.

### Pass 2: `--hold` on install
- Flag and `LF_INSTALL_HOLD=1` on `SelfCommand::Install`, `InstallCommand::Promote`, `published.rs`, `release/install.sh`.
- Tests: CLI parsing; `promote --hold` writes the hold before the store advances and keeps it when promotion fails; `install.sh --hold` passes the flag (stubbed temp dir, never a real home); the existing `a_same_epoch_update_does_not_fence_the_server` stays untouched.
- **Verify:** `cargo test -p loopflow --lib lf::commands::install::` with the disk-budget env and `LF_*` unset.

### Pass 3: Cutover verification runbook & repo gates
- Write `docs/dev/cutover-verification.md` (section 4 above) and link it from `docs/dev/reference-cutover.md`.
- Run `cargo fmt --check`, `uv run python scripts/check_repo_rules.py`, and `uv run python scripts/check_architecture.py` (no full suites).

## Deferred findings

- `refresh_after_promotion` (`install.rs:3170`) treats a leftover socket file as "a server was running" and starts one. Under a hold that start is harmless; the listener check (`status_at(&socket)?.listening`) is still a correct small fix for ordinary installs. Separate change, about ten lines plus a test.
- `server::machines::read_offline` uses a default `PeerPool` and can still dial peers over SSH from the CLI when no server runs. Not reachable while a held server listens; worth a note in the runbook ("do not run `lf machine state` with the server stopped during verification") or a rename.
- The unfenced upgrade lets the old server write during migration (`plan_switch_fence` arms only on a planning-epoch change). Owned by `ed2bc9`; arming the fence on any pending store migration would make stop-migrate-hold one sequence.

## Docs written (`write-docs`)

Changed paths:
- `docs/dev/cutover-verification.md`
- `docs/dev/reference-cutover.md`
- `docs/server.md`
- `docs/lf-reference.md`

Verified during doc writing:
- `DoctorReport` (`rust/loopflow/src/lf/commands/doctor.rs`) uses `checks: Vec<Check>`, so adding a `verification-hold` row changes no wire DTO shape (resolves the doctor half of Q2).
- Released `0.16.1+a9c2ac935` `run_release_installer` (`published.rs:695-725`) inherits the caller's environment to `/bin/sh install.sh` without stripping `LF_INSTALL_HOLD` (resolves Q4).

Open questions exposed while writing docs:
1. **`lf server resume` when no server is listening:** Demo step 1 stops the held server (`stop again`) and then runs `lf server resume` expecting a new `instance` to answer `Status` and admit a write, while §1 says `set_hold` replaces the server only "if a server is listening". Should `lf server resume` always bring up a normal server via `ensure()` (even if stopped), or only replace a listening server? (Docs currently assume `lf server resume` brings up a normal server.)
2. **`lf machine doctor` hold check severity:** `Check::warn("verification-hold", ...)` (exits 0 while visibly flagging the hold) vs `Check::ok`. (Docs currently show `warn`.)
3. **`resume_switch_app` during `lf install --hold` (Q3):** `quiesce_switch_app` records `app_was_running = true` if Desktop was open during install, and `resume_switch_app` reopens Desktop against the held server. Should `resume_switch_app` skip reopening while held, or rely on the runbook instruction to quit Desktop first?
