# Plan: Protect Live Terminal Viewers and Interactive PTYs from Silent Closure

## Outcome & demo

No automatic Task retirement, idle cleanup, server restart, or implicit resume can kill a live terminal a person is watching or typing in:

1. **The host decides whether a close yields to viewers**: `Request::CloseNotice` carries `cause: CloseCause` (`TaskCompleted`, `TaskAbandoned`, `ShellClosed`, `TaskUnassigned`) instead of free `text`. `transport/hosted.rs` owns both the sentence shown in the terminal and the rule: cleanup causes (`TaskCompleted`, `TaskAbandoned`) get `Reply::Busy` whenever any live viewer is attached (or while an adopted previously-viewed terminal is in its post-restart reconnect grace); a person's own close (`ShellClosed`, `TaskUnassigned`) always ends the terminal. No caller can pair a cleanup sentence with a forced close.
2. **Mac sleep/wake & store-lag proof retirement**: `ops/task/retirement.rs` asks the host (`transport::viewed`) when a non-ended terminal's recorded `Viewed(at)` is older than `VIEWER_OBSERVATION_GRACE` (30s), so waking a sleeping Mac or a lagging `lifetime::Watcher` never reads a live viewer as gone. Only a reachable host's answer replaces the record; any error leaves the existing 30s rule in charge, so a stopped server or ended terminal still expires.
3. **Viewed Workspace shells hold Task retirement**: `task_viewer_holds` and `viewer_retirements` include `desktop_shells` for the Task, and `ops/task/retirement.rs::advance` sends `TaskCompleted` to shells and stops before checkout deletion when the host answers `Busy`. An idle shell has no job or open work to block deletion, so this return is the only thing keeping the checkout under a watched shell.
4. **Idle shutdown, `recovery::retire_idle`, and viewer heartbeat/reconnect hardening**:
   - `Hosted::pass` reads and decodes incoming viewer frames (updating `heartbeat_at` on any attached frame) *before* checking `heartbeat_expired`, preventing scheduling jitter from dropping a viewer whose heartbeat is already queued on the socket.
   - `Registry::readopt` seeds `Hosted.observed_hold` from `held_terminals` and gives a previously-viewed adopted terminal a 10s monotonic `VIEWER_RECONNECT_GRACE`, during which it still counts as viewed: `ready_to_park` (the one check behind both `idle_shutdown` and `recovery::retire_idle`) and cleanup `CloseNotice` refuse. If no viewer returns, the ordinary `viewer_hold` transition records `Absent(now)` and the idle and checkout clocks start from there.
   - `session_idle.rs` is unchanged: `viewer_absent_at` stays an absence time. A viewed terminal is protected by `ready_to_park`, not by the idle query.
5. **No silent `TakeOver` of live non-holder interactive PTYs**: Opening a Session with `held_terminal_id IS NULL` and a live (or unknown-liveness) provider PID from `lf resume`, `lf open`, Desktop, Mobile, `recovery`, or `wake` refuses with `ErrorCode::Conflict` (`reason: "take_over_required"`) instead of sending SIGTERM. Taking over requires explicit `lf resume <id> --take-over` (wire `SessionOpen.take_over = true`); `--fork` and `--prepare` continue to work without `--take-over`.

### Headless acceptance check

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib sqlite::task_retirement:: < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::task::retirement:: ops::session:: transport:: < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test transport_tests server_status_close_reason_for_retired_session completed_task_cleanup_ends_its_held_shell_and_settles_jobs idle_shutdown_stops_both_codex_processes_only_after_the_viewer_leaves < /dev/null
```

Plus new focused Rust tests proving:
- Sleep-stale `viewer_hold_at` (`now > at + 30`) with a live host keeps the Task, conversation, and checkout intact; stopped server still expires.
- `CloseNotice { cause: TaskCompleted | TaskAbandoned }` replies `Reply::Busy` and leaves the terminal alive while a viewer is attached; `ShellClosed` and `TaskUnassigned` still end it and show their sentence.
- A viewed Workspace shell holds `task_retirements`, resets deadlines on reattach, refuses automatic shell close, and preserves the checkout; once the viewer leaves and grace elapses, shell closure and job settlement proceed.
- Adopted previously-viewed terminal survives `idle_shutdown` / `retire_idle` during its reconnect grace window, and a viewer with a queued heartbeat/input frame is not dropped by `heartbeat_expired`.
- Live non-holder interactive PTY (`held_terminal_id IS NULL` + live provider PID) is untouched and returns `ErrorCode::Conflict` (`take_over_required`) on `ops::session::open`, `SessionOpen { take_over: false }`, and cold-rollover/`-a` handoff; succeeds and stops the old client only with `--take-over` / `take_over: true`.

---

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
| --- | --- | --- |
| `Request::CloseNotice { cause }` | **survives** (reshaped) | `text: String` collapses into `cause: CloseCause`. The four sentences were already a closed set; the host derives the sentence and whether viewers hold the close from the one value. A `force: bool` beside `text` was rejected: it is a function of the cause and lets a caller send `"Task completed"` forced. Held-terminal `registry::REVISION` advances `5 → 6`. |
| `CloseCause` (`TaskCompleted`, `TaskAbandoned`, `ShellClosed`, `TaskUnassigned`) | **new** (in `transport/wire.rs`) | Why a terminal is being ended. `yields_to_viewers()` and `sentence()` live on it, next to the host that enforces them. |
| `Reply::Busy` | **survives** (reused existing variant) | Already declared in `transport/wire.rs`; returned when a cleanup `CloseNotice` is refused because a viewer is live or reconnecting. |
| `CloseNoticeOutcome` (`Accepted`, `Viewed`) | **survives** (internal enum in `transport.rs`) | Distinguishes an accepted close from a live-viewer refusal without overloading transport `Err` (which means unreachable server/terminal). |
| `VIEWER_OBSERVATION_GRACE` (30s) | **survives** (reshaped role) | How long the recorded `Viewed(at)` is trusted without asking, and the rule when the host cannot be asked. A reachable host's answer outranks it. |
| `VIEWER_RECONNECT_GRACE` (10s monotonic `Instant`) | **survives** (on `Hosted`) | After `Registry::readopt` adopts a previously-viewed terminal, it counts as viewed until a viewer attaches or the window ends. |
| `ResidentSession.viewer_absent_at` | **survives** (unchanged) | An absence time only. Carrying a viewed time in it was rejected: the host's `ready_to_park` already refuses a viewed terminal, so the change protected nothing and overloaded the name. |
| `Hosted.close_notice: Option<…>` | **survives** (unchanged) | One pending notice. A `Vec` queue was rejected as speculative: a second notice in the same pass loses only its reply, the requester times out in 1s and cleanup retries next pass. |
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
  - When SQLite says stale `Viewed(at)` (`now >= at + 30`) on a non-ended terminal, cleanup asks `transport::viewed(terminal)`:
    - `Ok(true)` → `Viewed(now)`.
    - `Ok(false)` → the host saw the viewer leave; the recorded time rule applies.
    - `Err(_)` → unknown, and it stays unknown: neither viewed nor absent is inferred. The recorded time rule (`at + VIEWER_OBSERVATION_GRACE`) applies, so a dead server never pins a checkout. A host that is merely slow or still replaying is protected where it matters: its close notice fails or answers `Busy`, and live execution or the `Busy` return blocks checkout deletion.
  - The question is a read that spares sibling terminals and keeps the retirement row honest; it is never the guard. The guard is the host's `Busy`, decided in memory at the moment of the close, so a viewer that attaches after `reconcile` is still safe.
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
- **Security and privacy**: No auth, secret handling, Modal/Daytona forwarding, telemetry, or Tailscale auth boundary changes. `SessionOpen.take_over` is an ordinary boolean on an already-authenticated operation (`Runs::OnSession`). No `lf security-review` required.

---

## What goes

- **Deleted / replaced behavior**:
  - Blind `VIEWER_OBSERVATION_GRACE` expiry without live-host verification in `ops/task/retirement.rs` (including the duplicated inline check in `conversation_closes` for abandoned Tasks).
  - Policy comments and test assertions that Workspace shells do not hold Task retirement (`task_retirement.rs`, `desktop/shells.rs`, `transport_tests.rs::completed_task_cleanup_ends_its_held_shell_and_settles_jobs`).
  - Unconditional `stop_session_agent` on implicit `TakeOver` (including through `replace_thread` / `open_waiting_locked`).
  - Updating `VIEWED` constant in `task_retirement.rs` from `"Retained by an open Task Session viewer"` to `"Retained by an open Task terminal viewer"` and updating the two matching unit assertions.
- **Exclusions**:
  - No Swift UI changes (`swift/LoopflowMac/` or `swift/LoopflowiOS/` views): this Task runs on the `code` flow. Interactive "Take over" confirmation buttons in Desktop/Mobile UI can be filed as a separate `desktop`/`mobile` Task if wanted; both apps already surface the server's `Conflict` refusal cleanly.
  - No SQLite migrations.

---

## Passes

### Pass 1: Held-terminal live-viewer guard, heartbeat order, and adoption reconnect grace
- `rust/loopflow-execution/src/transport/wire.rs`: add `CloseCause` with `sentence()` and `yields_to_viewers()`; `Request::CloseNotice { cause: CloseCause }` replaces `{ text }`.
- `rust/loopflow-execution/src/transport/registry.rs`: bump `REVISION` `5 → 6`; in `readopt`, read `held_terminals`'s prior `ViewerHold` and pass it into `Hosted::take_up`, which seeds `observed_hold`.
- `rust/loopflow-storage/src/sqlite/transport.rs`: add `terminal_viewer_hold(&self, terminal: &TerminalId) -> StoreResult<Option<ViewerHold>>`.
- `rust/loopflow-execution/src/transport/hosted.rs`:
  - Read and decode viewer frames (refreshing `heartbeat_at` on any attached frame) *before* expiring silent viewers; answer queued `Controlled` queries after expiration/leave settle.
  - Track `reconnect_grace_until: Option<Instant>` (`VIEWER_RECONNECT_GRACE = 10s`) on adopted previously-viewed terminals. One private `viewed()` (any live viewer, or inside the window) feeds `ready_to_park`, the close decision, and the `viewer_hold` transition; include the window's end in `deadline()`.
  - At the existing `close_notice.take()` site, after viewers have settled for the pass: if `cause.yields_to_viewers() && self.viewed()`, reply `Reply::Busy` and change nothing; otherwise end the terminal as today with `cause.sentence()`.
- `rust/loopflow-execution/src/transport.rs`: `close_notice(id, cause) -> Result<CloseNoticeOutcome>`.
- Callers name their cause: `desktop/shells.rs` (`ShellClosed`), `ops/task/unassign.rs` (`TaskUnassigned`), `ops/task/retirement.rs` (`TaskCompleted` / `TaskAbandoned`). Update `transport/README.md`, `scripts/benchmarks/server_idle.py` (`HELD_REVISION = 6`, `cause`), and the raw `close_notice` request in `transport_tests.rs`.
- **Tests**: unit/integration tests in `transport/registry_tests.rs`, `transport/hosted.rs`, and `transport_tests.rs` covering cleanup-cause refusal vs person-cause acceptance, queued-heartbeat survival, and post-restart reconnect grace against `idle_shutdown` and `retire_idle`.

### Pass 2: Task retirement sleep-stale probe and viewed Workspace shell retention
- `rust/loopflow-storage/src/sqlite/task_retirement.rs`:
  - Include `desktop_shells` (`WHERE task_id=?1 AND terminal_id IS NOT NULL`) in `task_viewer_holds` and `viewer_retirements` (indexed via `desktop_shells_task` and `desktop_shells_terminal`).
  - Generalize `VIEWED` reason string and update outdated shell-retention comments in `task_retirement.rs` and `desktop/shells.rs`.
- `rust/loopflow-execution/src/ops/task/retirement.rs`:
  - One per-terminal hold function, taking the live-view question as a closure (`transport::viewed` in production), replaces both the Task-wide `viewer_hold` fold's freshness test and the inline copy in `conversation_closes`' abandoned branch.
  - `close_conversations` and `advance` (shells) send `TaskCompleted` / `TaskAbandoned`; on `CloseNoticeOutcome::Viewed`, record `ViewerHold::Viewed(now)` for that terminal with `record_viewer_hold` (it resets the retirement in the same write) and, in `advance`, return `Ok(())` without deleting the checkout.
- **Tests**:
  - `task_retirement.rs`: viewed shell holds Task retirement, resets due deadline/retry on reattach, and stays query-plan bounded.
  - `retirement_tests.rs`: sleep-stale `viewer_hold_at` retained when the host answers viewed, expired when it answers unviewed or cannot be reached; viewed shell holds checkout.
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
- **Check before building Pass 3**: follow one real case through `server/wake.rs` and `server/recovery.rs` — a Session running in a person's own terminal, bound to a Task, when a steer arrives. If either can reach the refusal, it must not call `record_start_failure`: a Session someone is typing in has not failed to start. If neither selects a Session with a live client, say so in a test and leave them alone.

---

## Docs

Updated in place for the settled behavior:
- `docs/sessions.md` — `--take-over` refusal and examples for unshared live clients, Workspace shell viewer holds on Task retirement (including sleep/wake), and 10 s post-restart reconnect grace.
- `docs/workspaces.md` — `lf open` refusal for unshared live clients and viewed Session/shell retention on finished Task worktrees.
- `docs/surfaces.md` — Workspace Shell viewer holding Task completion/abandonment cleanup.
- `docs/work.md` — viewed Task conversations and Workspace shells keeping terminals and checkouts alive during `lf abandon` cleanup.
- `docs/troubleshooting.md` — viewed Task conversations and Workspace shells holding completed-Task and abandonment retirement across sleep/wake.
- `docs/server.md` — protocol revision 74, `session.open` `take_over` field, and `Unshared live Session` (`take_over_required`) wire refusal example.
- `docs/dev/reference.md` — Desktop shell row updated to reflect viewer holds on Task retirement and checkout deletion.
- `rust/loopflow-execution/src/transport/README.md` — `CloseNotice` / `CloseCause`, heartbeat ordering, 10 s reconnect grace, and `registry::REVISION` 6.
- `release/unreleased/protocol-74-session-open-take-over.md` — upgrade note for protocol revision 74 and held-terminal revision 6.

## Review targets

None yet: no code exists. The first built review checks the Headless acceptance list above.

## Deferred findings

- **Desktop and Mobile cannot confirm a take-over.** Recorded direction asks for "an explicit confirmation / `--take-over` flag". The CLI gets the flag; in Desktop and Mobile a person who opens a Session running in another terminal reads a sentence naming a CLI command and has no control to act on it. Separate outcome on the `desktop`/`mobile` flow (one confirm control per app plus `takeOver: true` on the existing operation). Until it lands this is a step back for opening such a Session from the apps.
- **`MIN_REVISION = 74`** makes every older Desktop, Mobile and CLI refuse this server until upgraded. Required because `take_over` has no default; irreversible once released, and called out in the release note.
- **Challenge, not adopted:** drop the stale-`Viewed` question to the host entirely and let `Busy` be the only live read. Rejected because a completed Task with one watched and one unwatched terminal would lose the unwatched one after a sleep, and the retirement row would read "closing" instead of "Retained by an open Task terminal viewer".
- **Note:** two close notices landing in one host pass leave the first requester without a reply (1s timeout, retried next cleanup pass). Unchanged by this work.
