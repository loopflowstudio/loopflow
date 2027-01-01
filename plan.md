# Plan: Protect Live Terminal Viewers and Interactive PTYs from Silent Closure

## Outcome & demo

No automatic Task retirement, idle cleanup, server restart, or implicit resume can kill a live terminal a person is watching or typing in:

1. **Live-viewer guard on automatic `CloseNotice`**: `transport/hosted.rs` refuses `Request::CloseNotice { force: false }` with `Reply::Busy` whenever any live viewer is attached (or while an adopted previously-viewed terminal is in its post-restart reconnect grace). Explicit closes (`Shell closed`, `Task unassigned`) pass `force: true` and still close immediately.
2. **Mac sleep/wake & store-lag proof retirement**: `ops/task/retirement.rs` probes `transport::viewed` when a non-ended terminal's `viewer_hold_at` is older than `VIEWER_OBSERVATION_GRACE` (30s) or about to expire, so waking a sleeping Mac or lagging `lifetime::Watcher` never mistakes a live viewer for a crashed server. A stopped server or ended terminal still expires cleanly.
3. **Viewed Workspace shells hold Task retirement**: `task_viewer_holds` and `viewer_retirements` include `desktop_shells` for the Task, and `ops/task/retirement.rs::advance` sends `force: false` to shells and aborts checkout deletion if a live viewer refuses closure.
4. **Idle shutdown, `recovery::retire_idle`, and viewer heartbeat/reconnect hardening**:
   - `Hosted::pass` reads and decodes incoming viewer frames (updating `heartbeat_at` on any attached frame) *before* checking `heartbeat_expired`, preventing scheduling jitter from dropping a viewer whose heartbeat is already queued on the socket.
   - `session_idle.rs` preserves `viewer_hold_at` when `viewer_hold = 'viewed'` instead of collapsing it to `0`.
   - `Registry::readopt` loads prior `viewer_hold` from `held_terminals` and grants previously-viewed adopted terminals a 10s monotonic `VIEWER_RECONNECT_GRACE` window so `idle_shutdown`, `recovery::retire_idle`, and automatic `CloseNotice` do not reap a terminal while its viewer reconnects across a server restart.
5. **No silent `TakeOver` of live non-holder interactive PTYs**: Opening a Session with `held_terminal_id IS NULL` and a live (or unknown-liveness) provider PID from `lf resume`, `lf open`, Desktop, Mobile, `recovery`, or `wake` refuses with `ErrorCode::Conflict` (`reason: "take_over_required"`) instead of sending SIGTERM. Taking over requires explicit `lf resume <id> --take-over` (wire `SessionOpen.take_over = true`); `--fork` and `--prepare` continue to work without `--take-over`.

### Headless acceptance check

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib sqlite::task_retirement:: sqlite::session_idle:: < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::task::retirement:: ops::session:: transport:: < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test transport_tests server_status_close_reason_for_retired_session completed_task_cleanup_ends_its_held_shell_and_settles_jobs idle_shutdown_stops_both_codex_processes_only_after_the_viewer_leaves < /dev/null
```

Plus new focused Rust tests proving:
- Sleep-stale `viewer_hold_at` (`now > at + 30`) with a live host keeps the Task, conversation, and checkout intact; stopped server still expires.
- `Request::CloseNotice { force: false }` replies `Reply::Busy` and leaves the terminal alive while a viewer is attached, while `force: true` still ends it (`Shell closed`, `Task unassigned`).
- A viewed Workspace shell holds `task_retirements`, resets deadlines on reattach, refuses automatic shell close, and preserves the checkout; once the viewer leaves and grace elapses, shell closure and job settlement proceed.
- Adopted previously-viewed terminal survives `idle_shutdown` / `retire_idle` during its reconnect grace window, and a viewer with a queued heartbeat/input frame is not dropped by `heartbeat_expired`.
- Live non-holder interactive PTY (`held_terminal_id IS NULL` + live provider PID) is untouched and returns `ErrorCode::Conflict` (`take_over_required`) on `ops::session::open`, `SessionOpen { take_over: false }`, and cold-rollover/`-a` handoff; succeeds and stops the old client only with `--take-over` / `take_over: true`.

---

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
| --- | --- | --- |
| `Request::CloseNotice { text, force }` | **survives** (reshaped) | Adds `force: bool` (no default) to distinguish explicit user closes (`Shell closed`, `Task unassigned`) from automatic retirement (`Task completed`, `Task abandoned`). Held-terminal `registry::REVISION` advances `5 → 6`. |
| `Reply::Busy` | **survives** (reused existing variant) | Already declared in `transport/wire.rs`; returned when `CloseNotice { force: false }` is refused due to a live or reconnecting viewer. |
| `CloseNoticeOutcome` (`Accepted`, `Viewed`) | **survives** (internal enum in `transport.rs`) | Distinguishes an accepted close from a live-viewer refusal without overloading transport `Err` (which means unreachable server/terminal). |
| `VIEWER_OBSERVATION_GRACE` (30s) | **survives** (reshaped role) | Remains the fast-path freshness bound and stopped-server fallback; no longer an authoritative absence verdict while a live server reports `Viewed` or `Waiting`. |
| `VIEWER_RECONNECT_GRACE` (10s monotonic `Instant`) | **survives** (on `Hosted`) | Holds `ready_to_park`, `CloseNotice { force: false }`, and `Absent` transition briefly after `Registry::readopt` adopts a previously-viewed terminal. |
| `task_viewer_holds` / `viewer_retirements` | **survives** (expanded) | Single SQLite source for Task terminal viewer holds across both `agent_sessions` and `desktop_shells`. |
| `SessionResumeIntent::TakeOver` | **survives** | Still names the state in `lf session ls` / `--explain` (`"Take over"`), now gated behind explicit `take_over: bool` before any `stop_session_agent` or `replace_thread`. |
| `SessionOpen.take_over: bool` & CLI `--take-over` | **survives** | Explicit opt-in on `lf resume` / `lf session resume` and `ServerOperation::SessionOpen` (mirrors `SessionRestart.confirm_restart: bool`). Server protocol advances `73 → 74`. |
| `VIEWER_OBSERVATION_GRACE` blind expiration / silent `TakeOver` | **deleted** | Replaced by live-host probe on stale `Viewed`, in-memory live-viewer refusal in `Hosted`, and explicit `take_over` gate. |
| SQLite migrations | **none** | Zero table or column changes; `held_terminals.viewer_hold`, `viewer_hold_at`, and `desktop_shells.terminal_id` (indexed by `desktop_shells_task` and `desktop_shells_terminal`) already exist. |

---

## Source of truth & affected surfaces

### Canonical authority

- **Live viewer presence on a running held terminal**: `Hosted.viewers` (in-memory on the Machine server) is canonical. SQLite `held_terminals.(viewer_hold, viewer_hold_at)` is an eventually-consistent cache written off the byte path by `lifetime::Watcher`.
  - When SQLite says fresh `Viewed(at)` (`now < at + 30`), cleanup trusts it with zero IPC.
  - When SQLite says stale `Viewed(at)` (`now >= at + 30`) or due `Absent(at)` on a non-ended terminal, cleanup probes `transport::viewed(terminal)`:
    - `Ok(true)` → live viewer (`Viewed(now)`).
    - `Err(Waiting)` → server still adopting holder after restart → defer as viewed (`Viewed(now)`).
    - `Ok(false)` → server confirmed unviewed → trust SQLite expiration.
    - `Err(other)` → server stopped or terminal ended → expire via `at + VIEWER_OBSERVATION_GRACE` so a dead server never pins a checkout forever.
  - Even if a viewer attaches after `reconcile`, `Hosted::pass` enforces `CloseNotice { force: false } → Reply::Busy` synchronously in memory.
- **Live non-holder PTY protection**: `agent_sessions.(held_terminal_id, agent_process_id, agent_pid, agent_os_started_at)` projected through `resume_intent(summary)`.
  - `held == true` → `View` (shared held terminal; attaches another viewer, never kills).
  - `held == false && agent_process_id.is_some() && agent_process_evidence != Dead` → `TakeOver` (live or unknown-liveness non-holder PTY). Refused with `ErrorCode::Conflict` (`data: { reason: "take_over_required", session_id }`) unless `take_over == true`.
  - `Dead` / `None` → `Resume` or `Start` (no live PTY; dead attachments settle without signaling).

### Cross-surface & cross-harness trace

- **Harnesses (`claude`, `codex`, `opencode`, `pi`, `agy`)**: All five share `Hosted`, `Registry`, `ops/task/retirement.rs`, `server/idle_shutdown.rs`, `server/recovery.rs`, `ops/session.rs`, and `server/session_runtime.rs`. No per-harness branching is needed; all five gain identical viewer and non-holder PTY protection.
- **Chat vs WorkSession launches**:
  - **Chat** (`lf -i`, `lf <skill>`, bare session): runs directly in caller's TTY (`held_terminal_id IS NULL`). Opening it via another `lf resume <id>` (direct `ops::session::open`), Desktop (`LF_SERVER_STATUS` forces `WorkSession` → `SessionOpen { take_over: false }`), Mobile (`SessionOpen { take_over: false }`), or remote `lf open --machine` (`SessionOpen { take_over: false }`) now hits the `take_over` gate and refuses instead of sending SIGTERM. `lf resume <id> --take-over` explicitly takes over; `lf resume <id> --fork` starts a new Session leaving the live PTY running.
  - **WorkSession** (Task/Wave/Repo primary): runs in the terminal holder (`held_terminal_id IS NOT NULL`), so `resume_intent` is `View` and Desktop/Mobile/CLI attach peacefully. If a live bare Chat was bound to a Task (`lf session bind`), it still has `held_terminal_id IS NULL` and is now protected from silent takeover by Desktop, Mobile, `lf resume --work`, `recovery`, and `wake`.
- **Desktop & Mobile consumers**:
  - **Desktop**: launches `lf session resume <id>` (or `lf open --machine <m> --session <id> --here`) inside Ghostty with `LF_SERVER_STATUS`. On `take_over_required`, `open_held_session` publishes `State::Ended` with the refusal sentence naming `lf resume <id> --take-over` / `--fork`.
  - **Mobile**: `RemoteMobileClient.start` sends `ServerOperation.sessionOpen(..., takeOver: false)`. `ServerError(code: .conflict)` has `mayHaveHappened == false`, so `TerminalLink.begin()` displays the refusal sentence directly without changing any iOS view code.
  - **Wire & protocol mirrors**:
    - Held-terminal entrance `registry::REVISION`: `5 → 6` (`rust/loopflow-execution/src/transport/registry.rs`, `rust/loopflow-execution/src/transport/README.md`, `scripts/benchmarks/server_idle.py`). Mobile never speaks the `held.sock` entrance revision directly (the local server bridges it).
    - Server protocol `REVISION`/`MIN_REVISION`: `73 → 74` (`rust/loopflow-execution/src/machine/wire.rs`, `swift/Loopflow/Services/ServerProtocol.swift`, `swift/LoopflowMobile/RemoteMobileClient.swift`, `swift/LoopflowTests/ServerProtocolTests.swift`, and fixtures `tests/fixtures/dto/server/{hello,welcome,status,readiness,session_open}.json`).
    - Upgrade note: `release/unreleased/protocol-74-session-open-take-over.md`.

---

## Boundaries & security

- **Latency & query bounds**:
  - `task_viewer_holds` adds an indexed `IN (SELECT d.terminal_id FROM desktop_shells d WHERE d.task_id=?1 AND d.terminal_id IS NOT NULL)` using `desktop_shells_task`.
  - `viewer_retirements` adds a `UNION` branch joining `desktop_shells` on unique index `desktop_shells_terminal` (`WHERE d.terminal_id=?1`). Both stay bounded (no growing scans; verified by existing `viewer_holds_do_not_scan_session_history_for_every_retirement` and query-plan tests).
  - Live-host probing (`transport::viewed`) runs only when a non-ended terminal's SQLite hold is stale (`>= 30s`) or due (`>= 15m`), with a 1s socket timeout.
- **Recovery limits**:
  - `VIEWER_RECONNECT_GRACE` (10s monotonic `Instant`) bounds post-restart retention for previously-viewed terminals; if a viewer died while the server was down, `Hosted` transitions to `Absent(now)` after 10s so idle shutdown and Task retirement still make forward progress.
  - `Hosted` queues `CloseNotice` requests in a `Vec` rather than a single `Option` so concurrent close notices never drop a requester's reply.
- **Security and privacy**: No auth, secret handling, Modal/Daytona forwarding, telemetry, or Tailscale auth boundary changes. `SessionOpen.take_over` is an ordinary boolean on an already-authenticated operation (`Runs::OnSession`). No `lf security-review` required.

---

## What goes

- **Deleted / replaced behavior**:
  - Blind `VIEWER_OBSERVATION_GRACE` expiry without live-host verification in `ops/task/retirement.rs` (including the duplicated inline check in `conversation_closes` for abandoned Tasks).
  - Policy comments and test assertions that Workspace shells do not hold Task retirement (`task_retirement.rs`, `desktop/shells.rs`, `transport_tests.rs::completed_task_cleanup_ends_its_held_shell_and_settles_jobs`).
  - `session_idle.rs` collapsing `viewer_hold = 'viewed'` to `viewer_absent_at = 0`.
  - Unconditional `stop_session_agent` on implicit `TakeOver` (including through `replace_thread` / `open_waiting_locked`).
  - Updating `VIEWED` constant in `task_retirement.rs` from `"Retained by an open Task Session viewer"` to `"Retained by an open Task terminal viewer"` and updating the two matching unit assertions.
- **Exclusions**:
  - No Swift UI changes (`swift/LoopflowMac/` or `swift/LoopflowiOS/` views): this Task runs on the `code` flow. Interactive "Take over" confirmation buttons in Desktop/Mobile UI can be filed as a separate `desktop`/`mobile` Task if wanted; both apps already surface the server's `Conflict` refusal cleanly.
  - No SQLite migrations.

---

## Passes

### Pass 1: Held-terminal live-viewer guard, heartbeat order, and adoption reconnect grace
- `rust/loopflow-execution/src/transport/wire.rs`: add `force: bool` to `Request::CloseNotice`.
- `rust/loopflow-execution/src/transport/registry.rs`: bump `REVISION` `5 → 6`; in `readopt`, query `held_terminals`'s prior `ViewerHold` and pass it into `Hosted::take_up`.
- `rust/loopflow-storage/src/sqlite/transport.rs`: add `terminal_viewer_hold(&self, terminal: &TerminalId) -> StoreResult<Option<ViewerHold>>`.
- `rust/loopflow-execution/src/transport/hosted.rs`:
  - Read and decode viewer frames (refreshing `heartbeat_at` on any attached frame) *before* expiring silent viewers; answer queued `Controlled` queries after expiration/leave settle.
  - Track `reconnect_grace_until: Option<Instant>` (`VIEWER_RECONNECT_GRACE = 10s`) on adopted previously-viewed terminals; hold `ready_to_park`, `CloseNotice { force: false }`, and `Absent` transition during that window and include it in `deadline()`.
  - Queue `CloseNotice` in a `Vec` and refuse `force == false` with `Reply::Busy` whenever any viewer is live or within `reconnect_grace_until`; accept `force == true` unconditionally.
- `rust/loopflow-execution/src/transport.rs`: update `close_notice(id, text, force) -> Result<CloseNoticeOutcome>`.
- Update explicit callers (`desktop/shells.rs`, `ops/task/unassign.rs`) to pass `force: true`, plus `transport/README.md` and `scripts/benchmarks/server_idle.py` (`HELD_REVISION = 6`).
- `rust/loopflow-storage/src/sqlite/session_idle.rs`: keep `viewer_hold_at` when `viewer_hold IN ('viewed', 'absent')`.
- **Tests**: unit/integration tests in `transport/registry_tests.rs`, `transport/hosted.rs`, `sqlite/session_idle.rs`, and `transport_tests.rs` covering `CloseNotice { force: false }` refusal vs `force: true` acceptance, queued-heartbeat survival, and post-restart reconnect grace against `idle_shutdown` and `retire_idle`.

### Pass 2: Task retirement sleep-stale probe and viewed Workspace shell retention
- `rust/loopflow-storage/src/sqlite/task_retirement.rs`:
  - Include `desktop_shells` (`WHERE task_id=?1 AND terminal_id IS NOT NULL`) in `task_viewer_holds` and `viewer_retirements` (indexed via `desktop_shells_task` and `desktop_shells_terminal`).
  - Generalize `VIEWED` reason string and update outdated shell-retention comments in `task_retirement.rs` and `desktop/shells.rs`.
- `rust/loopflow-execution/src/ops/task/retirement.rs`:
  - Extract a single `terminal_live_hold` / `viewer_hold_with` helper with an injectable live-view probe (`transport::viewed` in production).
  - Use it for both `reconcile` and `conversation_closes` (completed and abandoned).
  - Pass `force: false` to `transport::close_notice` in `close_conversations` and `advance` (shells); on `CloseNoticeOutcome::Viewed` in `advance`, re-reconcile and return `Ok(())` without deleting the checkout.
- **Tests**:
  - `task_retirement.rs`: viewed shell holds Task retirement, resets due deadline/retry on reattach, and stays query-plan bounded.
  - `retirement_tests.rs`: sleep-stale `viewer_hold_at` retained when probe reports `Viewed` or `Recovering`, expired when probe reports `Absent` or `Unavailable`; viewed shell holds checkout.
  - `transport_tests.rs`: update `completed_task_cleanup_ends_its_held_shell_and_settles_jobs` to prove viewed shell is retained while viewer is attached and closes/settles jobs after viewer detaches and grace elapses.

### Pass 3: Refuse implicit `TakeOver` of live non-holder interactive PTYs across CLI, server, and wire mirrors
- `rust/loopflow-execution/src/ops/session.rs` & `resume_explanation.rs`:
  - Add `take_over_required(session)` returning `Error::new(ErrorCode::Conflict, ...)` with `{"reason": "take_over_required", "session_id": ...}`.
  - Add `take_over: bool` parameter to `open`, `prepare_held_input`, and `open_waiting_locked`.
  - Check `resume_intent(&summary) == SessionResumeIntent::TakeOver && !take_over` *before* `NewThread` rollover/handoff (`replace_thread`) and before `stop_session_agent`.
  - In `open_waiting_locked`, never signal a live agent when `!take_over` (only settle already-dead attachments).
  - Update `opening()` help copy and `resume_explanation.rs::render()` to mention `--take-over` (keeping label `"Take over"`).
- `rust/loopflow-execution/src/machine/wire.rs` & `rust/loopflow-execution/src/transport.rs`:
  - Bump `REVISION = 74`, `MIN_REVISION = 74`.
  - Add `take_over: bool` to `ServerOperation::SessionOpen`; plumb through `transport::open_held_session` and `transport::open_session`.
- `rust/loopflow/src/server/session_runtime.rs` & `rust/loopflow/src/server/service.rs`:
  - Add `pub take_over: bool` to `Start` (defaulting `false` in `Start::new` for `recovery` and `wake`), pass through `SessionOpen` handler and `prepare_held_input`.
- `rust/loopflow/src/lf/mod.rs`, `commands/session.rs`, `commands/ssh.rs`, `commands/open/conversation.rs`:
  - Add `--take-over` (`conflicts_with = "fork"`) to `SessionCommand::Resume` and update `after_help`.
  - Forward `--take-over` through `commands/session.rs` and `commands/ssh.rs` (including the `--prepare` + `relay_over` path); pass `take_over: false` in `open/conversation.rs::routed_terminal`.
- Wire fixtures, Swift protocol mirror (non-UI), and release note:
  - Update `tests/fixtures/dto/server/{hello,welcome,status,readiness,session_open}.json`.
  - Update `swift/Loopflow/Services/ServerProtocol.swift` (`revision = 74`, `minRevision = 74`, `.sessionOpen(..., takeOver: Bool)`), `swift/LoopflowMobile/RemoteMobileClient.swift`, and `swift/LoopflowTests/ServerProtocolTests.swift`.
  - Add `release/unreleased/protocol-74-session-open-take-over.md`.
- **Tests**:
  - `ops/session/tests.rs`: live non-holder PTY (and unknown-liveness admitted holder, and rollover/handoff on live non-holder PTY) refuses with `Conflict` (`take_over_required`) when `take_over == false` and leaves PID/attachment untouched; succeeds with `take_over == true`; `--fork` and `--prepare` still work without `--take-over`.
  - `transport_tests.rs` / `machine_commands.rs`: `ServerOperation::SessionOpen { take_over: false }` returns `conflict` (`take_over_required`) and leaves live non-holder PID alive; `take_over: true` stops it and opens a held terminal.
  - `schema.rs` and Swift `ServerProtocolTests` round-trip validation for revision 74.
