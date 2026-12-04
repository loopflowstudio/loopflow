# LOO-1259: Collapse held-terminal CLI re-exec into one direct Session runtime

## User-visible outcome

Every interactive work session (`lf resume`, Desktop panes, Mobile `session.continue`, server recovery, and Antigravity idle wakes) resolves once and launches its provider directly inside `terminal_holder` with no nested `lf` process sitting in the PTY or re-parsing CLI flags. Held terminals continue surviving Machine server restarts and `lf install` upgrades, multi-viewer attachment and Ghostty repaint behave identically, startup progress and failures reach whichever surface opened the Session, and shared wire framing + slimmed `Hosted` remove the transport/holder indirection.

**Scope split (decided 2026-12-04):**
- **LOO-1259 (this Task):** Pass 1 (direct provider spawn, `session.continue` unification, unified `ExitSettlement`, single launch flock, no `CaptureHandoff`) + Pass 4 (shared 5-byte frame codec, slim `Hosted`, relay split, and docs scoped strictly to what ships here).
- **LOO-1264 (filed):** Pass 2 — store new Session captures in `history.db::session_history` only on the decided 90-day retention window (both prompts/replay and `--context`/`--instructions`; `turns` stay permanent) and fold `SessionRecorder` into `FactWriter`.
- **LOO-1263 (filed):** Pass 3 — consolidate `os_process/` and `harness/agent_process.rs` into `process/`, replace `harness/dispatch.rs`'s manual Future poller, and replace `transport/lifetime.rs`'s 2-second SQLite poll.

### Choices made for review (headless kickoff)

1. **Direct provider spawn from `terminal_holder` (zero `lf` inside the PTY) instead of a narrow internal `lf holder exec` wrapper.**
   - *Passed over:* Keeping a thin internal `lf` binary spawned by `terminal_holder` that reads a JSON launch spec and `exec`s the provider. That would still keep `Handoff`, `LF_TRANSPORT_*`, child control requests (`Request::ExitRecord`, `Request::NativeStarted`, `Request::Directory`), `exec_native`/`exec_client`, and cross-process lock drop/reacquire.
   - *Second review (after Pass 1 stopped on Claude's stdin):* the stop does not revive the launcher. A launcher that builds the `Command` itself must run `open` in the PTY (the second resolve this Task deletes); one that runs a server-prepared launch needs the launch as data, and then the holder can run it in the same few lines.
   - *Why direct spawn wins:* Probes verified that Codex already uses a named FIFO (`attachment.lifeline`, `rust/loopflow-execution/src/harness/codex.rs:660`) rather than an anonymous pipe, OpenCode only needs a stderr file path, and hook admission (`rust/loopflow-storage/src/sqlite/steers.rs:45-105`) validates `steer_adapters` + `agent_ended_at IS NULL` (both set before spawn) without requiring `agent_pid`. Adding optional `stderr_path` and `lifeline_path` to `terminal_holder` rev 5 lets the server prepare the provider once, spawn the provider directly in `terminal_holder`, and hand `ExitSettlement` directly to `Hosted` in memory.
2. **Delete `ServerOperation::SessionStart` (arbitrary `argv`) and unify held launches on `ServerOperation::SessionContinue`.**
   - *Passed over:* Keeping `session.start` with a new typed payload beside `session.continue`.
   - *Why:* `Swift` (`swift/Loopflow/Services/ServerProtocol.swift:270`) already sends only `session.continue` (never `session.start`), and Desktop shells use `task.shell.start`. Adding `env: Option<Vec<(String, String)>>` and `placement: Option<String>` to `SessionContinue` gives CLI `lf resume`, Desktop, Mobile, recovery, and wake one server entrypoint and removes arbitrary `argv` execution from the server protocol.
3. **Store new capture manifests (with `process`), lightweight context attribution (`assets` + `decisions`, no duplicate prompt text), and terminal receipts in `history.db::session_history`, with `prepared` state on `loopflow.db::session_events`.**
   - *Passed over:* Writing large prompt blobs into `loopflow.db::session_events` (would bloat WAL and contend on the hot single-writer store lock under 100s of concurrent agents) or creating a new `history.db` table when `session_history` already holds `<key>:manifest.json`, `<key>:terminal.json`, export triggers (`session_export_changes`), and 90-day retention.
   - *Why:* `context_usage.rs:237-252` reads only `assets` and `decisions` (zero prompt text), so prompt text is stored once (inside `<key>:manifest.json` `process`), never duplicated, and off `loopflow.db`'s write lock. `session_events.prepared` (`INTEGER NOT NULL DEFAULT 0`) holds active preparation state in `loopflow.db` so deleting `history.db` never loses active state.
4. **Three locks, one job each: the launch flock (`lock_session_process`, who may launch), `fence_locator` RW flock (`LOCK_SH` dispatch/hooks + `LOCK_EX` transitions, who may write), and `attachment_token` CAS (which attachment is current). The server takes the same launch flock on a blocking thread for the length of one start; no in-server mutex. The `prepared`→`launching` rename lock and the `Option<File>` threading go.** (Changed by concept review, finding 3.)
   - *Passed over:* the kickoff's server mutex for held launches beside a "scoped local advisory lock" for everything else. Two mechanisms for one rule that do not exclude each other: `lf -b steer SESSION` or a chat takeover holding the flock would not exclude a server launch holding the mutex. flock excludes between two opens in one process too, so one lock serializes server starts with each other and with local launches.
   - *Also passed over:* merging the launch lock into `fence_locator` or dropping `attachment_token` CAS. Claude 2.1.296 deadlocks large inputs (>512 B) unless stdin dispatch and `SessionStart` hooks both hold `LOCK_SH` concurrently (`rust/loopflow-storage/src/sqlite/processes.rs:1251-1253`, `rust/loopflow-execution/src/harness/dispatch.rs:144-206`). Holding `fence_locator` across slow launch setup (up to 20s for Codex `open_native`) would deadlock hooks, and because the flock is transient, `attachment_token` CAS is still required to fence stale writers and exit settlers.
5. **Environment: keep both doors' answers (question 1, option a).** A terminal open carries the caller's shell environment as a nullable `env` on `session.continue`; Desktop, phone, recovery and wake use the Machine server's. This changes nothing a person relies on today.
   - *Passed over for this Task:* (b) always the Machine's environment: the simpler model, removes `env` from the wire and the forwarding rule below, but shell-only variables stop reaching work sessions. (c) remember the first open's environment: stores secrets at rest. Surfaced for `ship-review`; choosing (b) later is a deletion.
6. **Starting is an operation with an answer.** `session.continue` replies with zero or more `progress {step, seconds}` frames on the same request ID, then `{terminal_id}` or `error {code, message}`. The CLI, the Desktop relay and the phone print progress and the error from the reply where they print `Preparing conversation` now. A failed start leaves no held terminal; the failure is still recorded on the Task by `stopped()`. (Concept review, finding 1.)
   - *Passed over:* the server writing those lines into a childless held terminal before the agent starts (keeps today's look, but puts `lf` text back into the provider's stream); the thin `lf holder exec` launcher (keeps the lines for free, but keeps the child control channel and the lock drop/retake).

---

## Demo and acceptance check

**Demo:** Start the Machine server, open a work session (`lf resume --task <ID>`), verify `ps` shows the provider (e.g. `claude` or `codex --remote`) as a direct child of `lf holder run`, restart `lf server` while the provider stays alive, reattach a second viewer (`lf resume <SESSION>`), steer an idle Antigravity session to wake it in place, quit the provider, and inspect `lf history show <SESSION> --context` and `lf history replay <RUN>` against the existing capture format.

**Headless acceptance check (exercises source of truth + every consumer):**

```bash
# 1. Focused unit & integration suite across all 5 harnesses, holder survival, replay, locking, and wire fixtures
cargo test -p loopflow-storage --lib sqlite::processes::
cargo test -p loopflow-execution --lib terminal_holder:: transport:: harness:: process:: session_record::
cargo test -p loopflow --test transport_tests --test session_launch_contract --test session_steers --test machine_commands

# 2. End-to-end headless verification in an isolated LF_HOME (automated as an integration test):
#    - Start lf server; launch a work session for each HarnessKind::ALL stub via SessionContinue
#    - Assert holder's direct child argv[0] is the provider binary (never `lf`)
#    - For Codex: restart lf server, assert codex app-server stays alive via holder-inherited FIFO lifeline,
#      and reattach viewer receives screen output
#    - For Antigravity: enqueue a steer while idle, assert wake cycles the held PTY directly into `agy -i <steer>`
#      with no `LF_WAKE_STEERS` or `lf resume` child
#    - Quit provider; assert unified exit settlement updates agent_sessions, held_terminals,
#      history.turns and the capture's terminal receipt, and removes the holder receipt directory
#    - Run `lf history show <run> --context`, `lf history show <run> --instructions`, and `lf history replay <run>`
#      against the produced capture
#    - Run Swift protocol & owner-wire tests:
#      swift test --package-path swift --filter 'ServerProtocolTests|OwnerStreamTests'
```

Expected result: all tests pass, existing captures remain readable and replayable, `ps` or holder inventory confirms direct provider children, Codex app-server survives server restart, and Swift protocol descriptions and binary wire fixtures match bit-for-bit.

---

## Source of truth

| Concern | Authoritative owner | Stored where |
|---|---|---|
| Live Session state, attachment CAS, held terminal link, prepared capture flag | `loopflow.db` (`agent_sessions`, `held_terminals`, `session_events`, `steer_adapters`, `session_activity`) | `$LF_HOME/loopflow.db` |
| Capture manifest (including `AgentProcessRequest` for replay/resume), context attribution (`assets` + `decisions`), terminal receipts, silences, retry attempts, turn usage | `history.db` (`session_history`, `turns`) | `$LF_HOME/history.db` (separate write lock, 90-day `session_history` retention, auto-exported by `machine_records.rs`) |
| Historical captures written by earlier builds | Read-only fallback on disk | `$LF_HOME/runs/<ab>/<key>/` and `$LF_HOME/machines/<origin>/runs/<ab>/<key>/` (never written by new code) |
| Live PTY master, child PID, 2 MiB output ring, exit receipt (`exit.json`) | `terminal_holder` (`lf holder run`, one per build SHA-256, store-free) | `<private>/holder-<sha12>.sock`, `$LF_HOME/holders/<sha12>/<terminal>/exit.json` |
| Server-restart terminal adoption metadata & last screen | Machine server (`transport::registry`) | `$LF_HOME/holders/<sha12>/<terminal>/{meta,exit-record,native-client}.json`, `$LF_HOME/screens/<session>.ghostsnp` |
| Runtime provider logs, Claude plugin temp dirs, cross-provider continuation logs | Ephemeral runtime files (pruned by `file_retention.rs`) | `$LF_HOME/logs/`, `$LF_HOME/tmp/skills/`, `$LF_HOME/handoffs/` |

---

## Architecture and de-risked findings

### Why this is a redesign (git history)

Recent history (`#1958`, `#1965`, `#1966`, `#1972`, `#1974`, `#2009`, `#2040`, `#2064`, `#2072`, `#2085`) migrated Loopflow through three architectural shifts — `lf session serve` → `lf holder run`, `loopflow.db` history → `history.db`, and `processes` table → owner columns — while leaving the old bridges in place: CLI argv re-exec (`delegate` → `SessionStart`), on-disk `$LF_HOME/runs/` staging mirrored into `history.db`, and four separate process/locking modules. Patching another edge case onto this stack would be the fourth patch on top of replaced models; collapsing each bridge removes the indirection at the root.

### Pillar 1: Single-entry held Session runtime

**Current flow (`ops/human_session.rs:1201-1334`, `transport.rs:308-465`, `server/service.rs:1093-1632`, `harness/native_session.rs:648-745`):**
`lf resume` resolves the Session, takes `LaunchLock`, drops it, copies `std::env::args()` into `ServerOperation::SessionStart`, starts `lf holder run` → spawns a second `lf resume` inside the PTY with `LF_TRANSPORT_{HELD,PARENT,CONTROL}`, re-resolves the Session, runs `harness.open()`, sends `Request::{ExitRecord,NativeStarted,Directory}` back over `held.sock` to `Hosted`, and `exec`s the provider. Exit settlement is duplicated in `native_session.rs` (direct `Chat`) vs `harness/native_exit.rs` (held `WorkSession`).

**Target flow:**
1. **Caller resolves once:**
   - CLI `lf resume` calls `ops::human_session::open()` to handle `--prepare`, `--json`, `fork`, `NewThread`, external `provider_conversation::admit`, and `session_kind()` (`Chat` vs `WorkSession`).
   - Bare `Chat` stays in the caller's process (`process::foreground::hand_to` + `spawn_native`) and settles exit via the single `settle_exit()`.
   - `WorkSession`: if already live (`Intent::View` + `session_terminal`), attaches directly (`transport::attach`). Otherwise sends `ServerOperation::SessionContinue` (carrying `session`, `request`, `rows`, `cols`, `task`, `machine`, `agent`, plus optional `env` and `placement` — no `argv`), previews `<session>.ghostsnp`, and `exec`s into `lf session attach`.
2. **Server prepares and launches the provider directly (`rust/loopflow/src/server/session_runtime.rs`):**
   - One entrypoint serves `SessionContinue`, `server::recovery`, and `server::wake` (Antigravity).
   - Takes the Session's launch flock (`lock_session_process`) on a blocking thread for the length of the start (eliminating concurrent duplicate starts and the loser-exits-inside-PTY / relay-hop dance, and excluding local `lf -b steer` / chat takeovers of the same Session) + `fence_locator` `LOCK_EX` around attachment transitions.
   - Re-checks live `session_terminal` under lock: if another caller just started it, returns that `TerminalId` immediately.
   - Runs `setup::finish` / `primary::admit_workspace` / `TakeOver` (`stop_session_agent`), streaming what they print today (request line, `Checkout ready 1.2 s`, "Stopped the provider client that had this conversation; continuing here.", failures) as `progress`/`error` reply frames instead of `println!` into a PTY. Six sites in `setup.rs` and `native_session.rs`.
   - Calls the harness's `open(&Launch, &LaunchContext) -> Prepared` (the same call bare `Chat` makes before spawning): builds prompt/context if fresh, runs `admit()`, binds `session_terminal(&session, &attachment, &terminal_id)`, calls `harness.open()`. **It reads no process environment or cwd.** The kickoff check (no `set_var`/`set_current_dir`) looked at writes; the risk is reads: 33 env/cwd reads under `harness/` and 20 under `ops/` (PATH lookup in `claude.rs:608`, `native_session.rs:1159`, `antigravity.rs:741`; `PI_CODING_AGENT_DIR`; `current_dir()` in `antigravity.rs:174`), every `Command` inheriting the process environment, and `admit_current` requiring "an admitted invocation". Inside the server each of those silently answers with launchd's environment. Codex `open_native` spawning `codex app-server` during preparation is the likely first casualty.
   - Produces `Prepared { launch: ProviderLaunch, lifeline: Option<File>, thread, settlement: ExitSettlement, … }`. **`ProviderLaunch` is the one representation of "a provider, ready to run"** (concept review 2, finding 1): `{ argv, cwd, env /* whole environment, nothing inherited */, stdin: Option<PathBuf> /* read to EOF, absent = terminal (Claude) */, stderr: Option<PathBuf> /* appended, absent = terminal (OpenCode) */, lifeline: Option<PathBuf> /* FIFO writer the child keeps open (Codex) */ }`. `NativeClient.process: Command` and `stderr: Option<File>` go; the chat path runs `launch.into_command().spawn()` (~15 lines) and the holder is sent the same value. No `PreparedProvider` copy.
   - Claude's first message is a `0600` file in the terminal's own `holders/<sha12>/<terminal>/` directory; the server unlinks it when `Started` returns (settlement removes the directory if the server died in between). Only the path is in the request; the bytes never enter argv, env or `meta.json`.
   - *Passed over:* passing open descriptors to the holder over its socket (most general, keeps the prompt in an unlinked file) — needs `SCM_RIGHTS` on a JSON-lines protocol with no precedent here, for three known uses.
   - Writes `meta.json`, `exit-record.json`, and `native-client.json` in `<LF_HOME>/holders/<sha12>/<terminal>/` for server-restart survival.
   - Calls `holder.start(terminal, launch)` (holder wire **revision 5**: `terminal_holder::wire::Launch` carries the `ProviderLaunch` paths `stdin`, `stderr`, `lifeline`, and answers `Started { pid, started_at }`). The holder claims the controlling terminal with `TIOCSCTTY` on the slave descriptor it already holds, not on fd 0 (`terminal_holder.rs:1033` today), so stdin can be a file. A standalone macOS probe confirmed a 432,000-byte prompt via a regular-file stdin followed by `/dev/tty` input after `TIOCSCTTY` on the slave.
     - The holder reads the child's birth time before starting its waiter thread and returns it in `Started`, so a provider that exits at once is still recorded as a `(pid, started_at)` pair (finding 3). Check when building that macOS answers for an exited-unwaited child; if not, use `SpawnRecording`'s pre-exec handshake. No store access enters the holder.
     - In `pre_exec`, if `stderr_path` is set (OpenCode), holder opens `O_CREAT|O_WRONLY|O_APPEND` (`0600`) and `dup2`s to stderr.
     - Compatibility is simpler than rev-by-rev: the server sends starts only to the holder of its own build, so no older holder ever sees the new fields. Older holders still answer `List`/`Read`/`Write`/`Resize`/`Restore`/`Forget`/`Retire`/`Cycle` for terminals they already hold.
     - In `pre_exec`, if `lifeline_path` is set (Codex's `attachment.lifeline` FIFO), holder opens `O_WRONLY|O_NONBLOCK` without `FD_CLOEXEC` (this fails with `ENXIO` unless `codex app-server` already holds the read end; the Codex test starts from a cold app-server) so `codex --remote` inherits the open lifeline writer FD. The writer the server opened belongs to that one `Prepared` (not the process-wide `HELD_LIFELINES` in `os_process/lifeline.rs`, which in a server would hold every app-server it ever started — finding 2); once `Started` returns, the server drops it; `codex app-server` now survives Machine server restarts and `lf install` upgrades, and shuts down automatically if `codex --remote` or the holder dies.
   - Immediately records `agent_pid` + `agent_os_started_at` in SQLite from `Started { pid, started_at }` while still holding the Session lock (hook callbacks in `steers.rs:45-105` check `steer_adapters` + `agent_ended_at IS NULL`, both written before spawn, so there is no startup-hook race; if the server crashes before writing `agent_pid`, `readopt()` backfills it from `holder.list()`).
   - Installs `ExitSettlement` + `NativeClient` directly on `Hosted` in memory — **no child control requests over `held.sock`**.
3. **Unified exit settlement:**
   - Delete `harness/native_exit.rs`. One `ExitSettlement` struct and one `settle_exit(store, &settlement, status) -> Settled` function handles both direct `Chat` waits and held `WorkSession` exits (`Hosted` + `registry::settle`).
   - Keep a read-only `LegacyExitRecord` serde fallback in `Hosted` so a build upgraded via `lf install` can still settle an in-flight `exit-record.json` written by a pre-LOO-1259 build.
4. **Sibling variants across `HarnessKind::ALL` and `LaunchKind`:**
   - **Claude (`claude.rs:1298-1386`):** Direct spawn of `claude`; wakes via Claude inbox socket (`Reach::Inbox`), no cycling.
   - **Codex (`codex.rs:1081-1250`):** Server runs `open_native()` on `spawn_blocking` (starts `codex app-server` with FIFO `attachment.lifeline`, recovers history, opens thread, binds hooks, reports first boundary, optional opening turn), passes `lifeline_path` to holder rev 5, spawns `codex --remote unix://<endpoint> resume -- <thread>`. Wakes via app-server RPC (`Reach::Codex`), no cycling. Departure of evicted remote client uses `read_stream::follow_revisions` (Pillar 3) instead of 2s SQLite polling.
   - **OpenCode (`opencode.rs:372-438`):** Direct spawn of `opencode --standalone --session ses_<id>` with `stderr_path` pointing to `$LF_HOME/logs/opencode-<key>.stderr.log`. Wakes via plugin Unix socket (`Reach::Inbox`), no cycling.
   - **Pi (`pi.rs:641-715`):** Direct spawn of `pi` with `context_pi.mjs`. Wakes via extension Unix socket (`Reach::Inbox`), no cycling.
   - **Antigravity (`antigravity.rs:510-592`, `server/wake.rs:376-422`):** Direct spawn of `agy`. For held-PTY idle wake (`Reach::Terminal`), `wake::cycle()` claims steers, calls the harness's `open` with `WakeSteers(claimed)` as a Rust parameter (no `LF_WAKE_STEERS` env var, no `replacing_held_provider()`), gets `agy -i <text>` with `LF_LAUNCH_STEERS`, and sends `Request::Cycle` to the holder. Holder reaps old `agy`, calls `reopen_slave()` (handling macOS BSD PTY slave revocation after session-leader exit, `terminal_holder.rs:972-998`), and spawns new `agy` directly. The payload fits pre-upgrade rev-4 holders. Publishing replacement authority requires a handoff between reap and exec (see the Pass 1 counterexample). Unheld `Chat` keeps in-process `ChatWake` passing `ClaimedSteers` directly without `LF_WAKE_STEERS`.
   - **Headless (`Batch`, `Worker`):** Unchanged lifetime (no holder/PTY); benefit from Pillars 2 & 3 (no `$LF_HOME/runs/` writes, single `FactWriter`, unified `process` layer, no `dispatch.rs` poller).
   - **Desktop shells (`desktop::shells`):** Continue using `TaskShellStart` and `terminal_holder` directly, unchanged.
5. **Wire framing & `Hosted` reduction:**
   - Extract one small shared 5-byte `tag: u8 | len: u32 BE` frame codec (`FrameDecoder` / `encode_frame`) reused by `transport/wire.rs` (4 MiB limit) and `terminal_holder/wire.rs` (64 KiB limit). Wire bytes remain 100% identical for Swift `OwnerProtocol.swift` and rev 1–5 holders.
   - Strip `Hosted` (`transport/hosted.rs`) of `control_key`, `Request::{ExitRecord,NativeStarted,Directory}`, `execution_directory_requested`, `CaptureHandoff`, and `lifetime.rs` polling. Split `transport.rs`'s 436-line raw-TTY poll loop into focused relay helpers while keeping DEC 1004 focus, `CSI 5 n` catch-up drain, `Paste` framing, and `LF_SERVER_STATUS` Desktop status intact.

### Pillar 2: Single SQLite recording pipeline (`FactWriter` + `history.db`)

**Current state (`session_record.rs` 1,089 prod, `capture.rs` 349 prod, `activity.rs` 208 prod, `loopflow-storage/src/session_record.rs` 616 prod, `fact_writer.rs` 396 prod):**
Every launch stages `manifest.json`, `context.json` (duplicating full `system_prompt` and `task_prompt`), `prepared`→`launching` rename locks, and `terminal.json` under `$LF_HOME/runs/<ab>/<key>/`, then copies `manifest.json` (with `process: None` stripped!) and `terminal.json` into `history.db::session_history`. Meanwhile `SessionRecorder::record_conversation` observes the same `ConversationEvent` stream beside `FactWriter`.

**Target state:**
1. **Additive SQLite migration (`scripts/new_migration.py capture_prepared_state`):**
   - Add `prepared INTEGER NOT NULL DEFAULT 0` to `loopflow.db::session_events`. `preserve_capture_update` (`process_rows_on_owners.sql:1068-1075`) explicitly lists immutable columns, so updating `prepared` from `1` to `0` is allowed without rebuilding triggers. Verify `EXPLAIN QUERY PLAN` and `query_plans::GROWING` (no new partial index needed; lookups key on `seq` / `session_id` / `receipt_key`).
   - `prepare` inserts the `session_events` `kind='captured'` row with `prepared = 1` (writing NO premature `<key>:manifest.json` to `history.db`, avoiding `append_in` payload conflicts; `pending_inputs` in `sqlite/sessions.rs:1400-1403` already includes prepared captures via `s.input_published = 1`).
   - `claim_prepared` runs an atomic `IMMEDIATE` `UPDATE session_events SET prepared = 0 WHERE seq = ?1 AND prepared = 1`, replacing the `prepared`→`launching` filesystem rename lock.
   - `ops/human_session.rs` (`launch_consumed`, `capture_is_prepared`) reads `session_events.prepared` from SQLite, falling back to on-disk `dir.join("prepared").is_file()` only for legacy rows created before the migration.
2. **Write capture payloads once to `history.db::session_history`:**
   - `<key>:manifest.json` now retains `process: Option<AgentProcessRequest>` (full prompt text stored **once**, on `history.db`'s independent write lock).
   - `<key>:context.json` stores lightweight `RecordedContext` (`assets` + `decisions`, matching `context_usage.rs:237-252` — no duplicate `system.text` / `task.text`).
   - `<key>:terminal.json` writes `TerminalReceipt` via stateless `record_terminal(store, session, key, captured_event, outcome)` — **deleting `SessionRecorder` and `CaptureHandoff`** (`ExitSettlement` carries only `capture_key: Option<String>` and `captured_event: Option<i64>`).
   - Drop obsolete `SessionGraphStep` / `SessionGraphMembership` from write paths (`SessionCaptureSpec`), keeping read-only serde tolerance for historical manifests.
   - Move the 3 non-manifest runtime files out of `$LF_HOME/runs/`:
     - `<harness>.stderr.log` → `$LF_HOME/logs/<harness>-<key>.stderr.log` (pruned by `file_retention.rs`)
     - Claude `skill-<random>/` → `$LF_HOME/tmp/skills/skill-<random>/` (pruned by `file_retention.rs` instead of leaking `.keep()` forever)
     - `conversation.md` → `$LF_HOME/handoffs/<key>.md`
   - **Read-only legacy fallback** for `$LF_HOME/runs/` (and `$LF_HOME/machines/<origin>/runs/`) stays in one small helper (`session_record::legacy`) called by: `replay.rs`, `agent/session.rs` (`resolve_session_config`), `ops/human_session.rs:2086`, `context_usage.rs`, `session_history.rs:173`, and `machine_records.rs` export.
3. **Fold `SessionRecorder` observation into `FactWriter`:**
   - Move the 4 unique behaviors from `SessionRecorder` into `FactWriter` / stateless helpers:
     1. Silence detection (>600s gap → `<key>:silence:{seq}` in `history.session_history`, read by `lf session usage --weekly`) → `FactWriter`.
     2. `record_input_error` (`session_events.turn_error` on `ConversationEvent::Error`, read by Graph runner `graph.rs:1156`) → `FactWriter`.
     3. `observe_provider` (`session_events.provider_thread`/`provider_account`) → `FactWriter::select_session` + `native_session`.
     4. Failed/retried `ProviderAttempt{Started,Finished}` → direct store call in `agent/mod.rs` retry loop.
   - Remove `SessionRecorder::record_conversation` from `harness/drive.rs` so `FactWriter` is the sole conversation-event observer. Keep `session_record/activity.rs` CPU quietness sampler wired to `FactWriter`'s activity updates instead of a duplicate event channel.

### Pillar 3: Unified `process` layer, no manual Future poller, no 2s SQLite poll

**Current state (`process/` 1,821 prod, `os_process/` 1,457 prod, `harness/agent_process.rs` 778 prod, `harness/dispatch.rs` 89 prod, `transport/lifetime.rs` 282 prod, `agent/mod.rs` signal hooks):**
Lifecycle, OS inspection, spawning, lifelines, signal hooks, and attachment fencing are split across four modules with circular dependencies (`os_process` → `agent::register_interrupt_cleanup` → `os_process::foreground::end_leader`; `process/attachment` taking `close: impl FnOnce()` closures to avoid importing `harness/agent_process`).

**Target state:**
1. **One `process/` module (`rust/loopflow-execution/src/process/`):**
   - `process/os.rs` (+ `macos.{rs,c}`): OS inspection (`OsProcess`, `RecordedProcess`), group/session signaling & termination (`ProcessGroupGuard`, `terminate_*`), PATH/binary resolution.
   - `process/spawn.rs` (or `detached.rs`, `foreground.rs`, `lifeline.rs`, `signals.rs`): detached launch (`LF_LAUNCHER_FD`), bare-terminal `Foreground`, `WATCHDOG` + `SpawnRecording` + FIFO lifelines, and `INTERRUPT_HOOKS` moved out of `agent/mod.rs` (breaking all circular dependencies).
   - `process/lifecycle.rs`: merges `process/attachment.rs` + `process/runtime.rs` + `harness/agent_process.rs` — eliminates `close: impl FnOnce()` closure inversion, `exec_native`, `exec_client`, and `inherit_lifelines`. `agent/mod.rs` keeps only headless retry/failover/config logic.
2. **Collapse the 4 concurrency controls cleanly:**
   - **Deleted:** `prepared`→`launching` disk rename lock (now atomic SQLite `UPDATE`).
   - **Deleted:** 5-layer `LaunchLock` `Option<File>` threading (`ConversationLaunch.lock` → `Cli.launch_lock` → `AgentConfig.launch_lock` → `native_session` → `exec_native`), because no launch crosses a process any more. The lock itself stays: the server and every local transition (`Chat`, `primary`, `provider_conversation`, `lf -b steer`) take the same `lock_session_process` flock where they launch. This lands with Pass 1, not Pass 3.
   - **Kept & focused:** `fence_locator` advisory flock (`LOCK_SH` for dispatch + hooks; `LOCK_EX` for attachment transitions) + `attachment_token` DB CAS — preserving the Claude 2.1.296 >512 B concurrent startup-hook/dispatch fix.
3. **Delete `harness/dispatch.rs`'s hand-rolled `Wake`/`thread::park_timeout` poller and `off_reactor`:**
   - **Pipe harnesses (`claude.rs`, `pi.rs`, `common.rs`):** Keep synchronous/nonblocking `OwnedFd` stdin and write with a ~25-line `write_with_timeout(fd, bytes, 2s)` using `libc::poll(POLLOUT)` + `libc::write` inside `spawn_blocking` under `LOCK_SH`. Works 100% off-reactor (even succeeds under a stalled Tokio reactor, where `within()` could only time out).
   - **Codex WebSocket (`codex.rs`):** Expose RAII `SessionDispatchGuard` acquired via `tokio::task::spawn_blocking` (so no async task ever blocks a Tokio worker on `flock`/SQLite, making `off_reactor` obsolete), then run standard `tokio::time::timeout(DISPATCH_LIMIT, writer.send(message)).await` while holding the guard.
   - Keep `harness/dispatch_tests.rs` scenarios (reactor stall, Claude 2.1.296 >512 B concurrent hook + write, takeover waits for both) passing against the new primitives.
4. **Delete `transport/lifetime.rs`'s 2-second SQLite poll:**
   - Subscribe `Registry` / `Hosted` remote-client departure checks to the existing `read_stream::follow_revisions` (`store-observer` kqueue/notify stream on `revisions.sessions`, already used by `TitleReader`), plus direct in-server push when a takeover runs through the server.
   - Move `ViewerHold` persistence to event-driven `StoreWork` (retrying with backoff only while a write failed, zero timer ticks when synced).

---

## Affected surfaces and consumers

- **CLI (`rust/loopflow`):** `lf resume`, `lf open`, `lf session *`, `lf history show/replay`, `lf session usage`, `lf graph`, `lf doctor`, `lf server`, `lf holder run`. All public CLI flags and JSON outputs stay compatible.
- **Server wire (`rust/loopflow-execution/src/machine/wire.rs`, `rust/loopflow/src/server/service.rs`, `swift/Loopflow/Services/ServerProtocol.swift`):** Delete `ServerOperation::SessionStart`; add nullable `env` and `placement` to `ServerOperation::SessionContinue` (no defaults per DTO rules; Swift encodes `nil` for both); add `progress` reply frames and a typed start `error`, which Desktop's relay and the phone render. Update schema/fixture tests and run `ServerProtocolTests/everyEncodedOperationIsTheDescribedOperation`.
- **Viewer wire (`transport/wire.rs`, `swift/Loopflow/Services/OwnerProtocol.swift`):** Wire bytes and `tests/fixtures/dto/owner/*.bin` remain **unchanged**; `OwnerStreamTests` must pass unchanged.
- **Holder wire (`terminal_holder/wire.rs`):** Bump `REVISION` from `4` to `5`: `Launch` gains optional `stdin`, `stderr` and `lifeline` paths, `Started` gains `started_at`, and the controlling terminal is claimed on the slave descriptor. Server remains backward-compatible with rev 1–4 holders running across `lf install` (only rev 5 holders receive new starts; rev 4 holders handle `List`, `Read`, `Write`, `Resize`, `Restore`, `Forget`, `Retire`, and Antigravity `Cycle`).
- **Desktop (`swift/LoopflowMac/`):** `GhosttyTerminalView.swift` continues launching `lf session resume <id>` with `LF_SERVER_STATUS` and `LF_TERMINAL_ID`; no Swift UI changes required beyond `ServerProtocol.swift`.
- **Rental export/import (`machine_records.rs`):** New captures automatically export via existing `history.session_history` triggers; legacy `$LF_HOME/runs/` export/import keeps working.
- **Overlapping open PRs to respect:**
  - `#2042` (touches `harness/native_exit.rs`, `ops/human_session/moves.rs`, `store/file_retention.rs`) — keep `moves.rs` and `file_retention.rs` edits minimal.
  - `#2031` (Antigravity idle wake on top of `#2064`) — preserve all Antigravity idle-wake behavior on direct `Cycle`.
  - `#2058` (touches `transport.rs`, `os_process/detached.rs`) — keep `detached` API surface clean when moving under `process/`.

---

## Absent and error states

- **First open whose checkout (or any preparation step) fails:** the same error text reaches a terminal `lf resume`, a Desktop pane and a client that speaks only `session.continue`, as the reply's `error`; no held terminal is left; `stopped()` records the failure on the Task as today. A slow checkout shows its progress lines in all three.
- **Server unreachable on `lf resume` (work session):** Fails fast with `Loopflow server is not running; run lf server status` (unchanged); never falls back to unheld launch.
- **Store locked/unavailable during hook (`lf context`) or exit settlement:** Records a `RecordingGap` in `logs/lf.log`; never fails the turn or blocks quit past `SETTLE_WAIT` (800 ms). Unsettled terminal directories stay under `holders/<sha12>/<terminal>/` and retry via `held-status` until SQLite accepts the exit.
- **Server crash between `holder.start()` and `record_agent_process_identity()`:** Next server startup calls `holder.list()`, reconciles the running terminal by `meta.json` + `exit-record.json`, and backfills `agent_pid` + `agent_os_started_at` if still `NULL`.
- **Lost `SessionContinue` reply:** Repeating `SessionContinue` with the same `request` ID returns the already-started `TerminalId` without spawning a second provider.
- **Missing/pruned capture or unreadable legacy `$LF_HOME/runs/`:** `lf history show` reports `Replay: unavailable` and context gaps (`None`, never `0`); `lf history replay` fails with a clear message naming the missing capture; `resolve_session_config` falls back to `agent_sessions` columns.
- **Holder older than rev 5 on Antigravity wake:** no `End`, so wake skips cycling and the steer waits for the next turn (as rev 1–3 holders already do). Documented in `docs/sessions.md`.
- **Pre-upgrade `exit-record.json` during `lf install`:** Deserialized via `LegacyExitRecord` fallback so in-flight exits settle cleanly.
- **Stale attachment takeover:** `attachment_token` CAS returns `InvalidAuthority`; evicted Codex remote client receives immediate `follow_revisions` / server-push notification and exits with its departure notice.

---

## Operational boundary

- **SQLite write-lock contention (100s of concurrent agents over ~10k Tasks):** Full prompt text (`manifest.process`) and `context` attribution write to `history.db` (separate file + write lock), never `loopflow.db`. `session_events.prepared` adds zero new indexes and updates a single PK row once per prepared Session.
- **Idle CPU/IO:** Zero 2-second SQLite polling when held sessions are idle (`transport/lifetime.rs` deleted; `follow_revisions` uses existing kqueue/notify observer).
- **Bounded responsiveness:** Quit returns provider exit to viewers within `SETTLE_WAIT` (800 ms; background linger up to `SETTLE_LINGER` = 20 s). Fenced dispatch times out at `DISPATCH_LIMIT` (2 s) on the OS clock independent of Tokio's reactor.
- **Holder limits:** 2 MiB output ring per PTY; 60 s idle exit after last child and reader; private `0700` socket dir under `/tmp/lf-<uid>-<hash16>`.

---

## Security and privacy

- **No attack-surface claim.** Deleting `session.start` removes client-supplied `argv`, but a caller-supplied `env` chooses `PATH` and so chooses which `claude` runs. The socket is same-user and private, so nothing is lost and nothing is gained; the PR says only that the server launches resolved Sessions.
- **Forwarded starts carry no caller environment.** `session.continue` for a Task another Machine runs is forwarded with `ask_there`. Today the forwarded operation has no environment; the forward must null `env`, or the laptop's shell (API keys included) travels to the peer. A wire fixture test covers it.
- **Private state & permissions:** `terminal_holder` sockets, lock files, `stderr_path`, and `handoffs/` stay `0700`/`0600` same-user private. `stdin`, `stderr` and `lifeline` paths are constructed solely by the server inside `$LF_HOME` (never accepted from external wire clients).
- **Prompt/secret hygiene:** No provider credentials or raw tokens are added to `history.db`, `exit-record.json`, or logs. Removing `LF_TRANSPORT_CONTROL` / `control_key` eliminates an unnecessary ambient secret env var in provider environments.
- **`lf security-review`:** **Run before delivery** — this change modifies `ServerOperation::SessionContinue` admission, `terminal_holder` process spawning (`stdin` / `stderr` / `lifeline` paths in `pre_exec`), and advisory lock boundaries.

---

## Exclusions

- Splitting the 50-column `agent_sessions` table or dropping leaving SQLite columns (handled separately with staged migrations such as `LOO-965`).
- Replacing Desktop's embedded Ghostty `lf session resume` spawn or changing Mobile's `OwnerProtocol` binary frame format.
- Migrating existing historical `$LF_HOME/runs/` directories on disk into `history.db` (they remain readable via the read-only fallback).
- Rewriting `scripts/context_ablation.py` beyond keeping it compatible with legacy files or documenting its SQLite source (offline developer analysis script).

---

## What goes

**Deleted files:**
- `rust/loopflow-execution/src/harness/native_exit.rs` (233 prod + 290 test) — merged into unified `ExitSettlement`
- `rust/loopflow-execution/src/session_record/capture.rs` (349 prod + 51 test) — replaced by stateless SQLite capture functions
- `rust/loopflow-execution/src/harness/dispatch.rs` (89 prod + 199 test) — replaced by `poll(POLLOUT)` + RAII `SessionDispatchGuard`
- `rust/loopflow-execution/src/transport/lifetime.rs` (282 prod + 115 test) — replaced by `follow_revisions` + `StoreWork`
- `rust/loopflow-execution/src/process/attachment.rs` (174 prod) & `rust/loopflow-execution/src/harness/agent_process.rs` (778 prod + 952 test) — merged into `process/lifecycle.rs`
- Top-level `rust/loopflow-execution/src/os_process.rs` + `os_process/{detached,foreground,lifeline}.rs` (1,457 prod + 1,123 test) — consolidated into `process/` (deleting cross-module wrappers and `inherit_lifelines`)

**Deleted symbols, wire ops, env vars, and state machines:**
- Wire op: `ServerOperation::SessionStart` (arbitrary `argv`)
- Child control protocol: `Request::{ExitRecord,NativeStarted,Directory}`, `control_key`, `Handoff`, `LF_TRANSPORT_HELD`, `LF_TRANSPORT_PARENT`, `LF_TRANSPORT_CONTROL`, `transport::current()`, `hand_exit_record`, `drop_exit_record`, `native_return`, `report_directory`
- Re-exec & wake indirection: `delegate()`, `delegate_session()`, `delegate_prepared_session()`, `start_held()`, `admit_current()`, `replacing_held_provider()`, `LF_WAKE_STEERS`, `exec_native()`, `exec_client()`, `inherit_lifelines()`
- Recording indirection: `SessionRecorder`, `CaptureHandoff`, `SessionGraphStep`/`SessionGraphMembership` write paths, `$LF_HOME/runs/*/{manifest.json,context.json,terminal.json,prepared,launching}` writer + staging/fsync state machine, `SessionRecorder::record_conversation`
- Concurrency/polling indirection: `prepared`→`launching` rename lock, 5-layer `LaunchLock` `Option<File>` threading (`ConversationLaunch.lock`, `Cli.launch_lock`, `AgentConfig.launch_lock`), `dispatch::{within, Unpark, send_fenced, write_fenced, off_reactor}`, `lifetime::{Watcher, Client, Viewing}` 2s SQLite poll
- Duplicate framing: separate 5-byte `encode`/`Decoder` copy in `terminal_holder/wire.rs` vs `transport/wire.rs`

**Behavior and data that MUST survive:**
- Held terminals surviving Machine server restarts and `lf install` upgrades (including rev 1–4 running holders and in-flight `exit-record.json`)
- Codex `app-server` surviving Machine server restarts via FIFO lifeline held by `codex --remote`
- Antigravity held-PTY idle wake, keeping the pane, its viewers and scrollback (holder keeps the PTY and calls `reopen_slave`). **Revised (concept review 3, question 1, taken as (a) for `ship-review`):** a terminal opened by a pre-upgrade build (rev ≤4 holder, `lf` in its PTY) no longer wakes in place; the steer waits for the next turn or tool call, and reopening restores idle wake. No design that removes `lf` from the PTY can keep it: rev 4's atomic `Cycle` has no moment between reap and exec, and the in-PTY launcher being deleted is what filled it.
- Claude 2.1.296 >512 B stdin write + concurrent `SessionStart` hook (`LOCK_SH`) + exclusive takeover (`LOCK_EX`)
- Multi-viewer attachment, sizing ownership, Ghostty VT snapshots (`.ghostsnp`), paste closing on disconnect, Desktop `LF_SERVER_STATUS`, Mobile `OwnerProtocol.swift`
- `lf history replay`, `lf history show --context/--instructions`, `lf session usage --weekly`, rental export/import, and read-only access to historical `$LF_HOME/runs/` records

---

## Passes

**Split decided (2026-12-04):** LOO-1259 ships Pass 1 + Pass 4 below. Pass 2 (captures in SQLite only, 90-day retention for both prompts/replay and `--context`/`--instructions`) moved to **LOO-1264**, and Pass 3 (`process/` merge, `dispatch.rs`, `lifetime.rs`) moved to **LOO-1263**. Do not implement Pass 2 or Pass 3 in this Task.

### Pass 1 — One door: direct provider spawn, one settlement, one launch lock (riskiest)

**Attachment slice `106ee103cb`.** The resume claim takes explicit launcher and caller data. The fenced holder write transfers the attachment to the terminal child and invalidates a stale reaper snapshot. The five-provider holder matrix and four attachment regressions passed.

**Served-start slice `15760669e9`.** CLI, `session.continue`, recovery and stopped-session wakes now prepare providers in the Machine server. The holder records the child and adoption repairs an incomplete handoff. Six transport checks passed, including Claude and Codex restart, request replay, concurrent resumes, and startup failure. The five-provider matrix and two launch-mode tests passed. The built CLI matches the schema fixture and Swift parses the encoder. Swift protocol and owner-stream tests remain for Pass 4.

**Next.** Implement Antigravity's in-place `End`/direct `Start` in `rust/loopflow/src/server/wake.rs`, `server/session_runtime.rs`, and `rust/loopflow-execution/src/terminal_holder.rs`. This releases the last production re-exec path and allows removal of the legacy launcher control protocol. Finish Pass 1's startup progress frames, shared exit settlement, and migration of the raw `session.start` tests. Pass 4 follows.

**What the store already means.** `attached_lf_process_id IS NOT NULL` is the "attached" bit read by about ten queries and the fence (`require_attachment_in`, `require_owner`); keep it. `AttachmentHolder` (`attached_pid`, `attached_os_started_at`) has always held the provider client in the terminal, because the in-PTY launcher records its own pid and then `exec`s. `agent_pid`/`agent_os_started_at` is the process a stop or move signals: the same as the holder for Claude, OpenCode, Pi and Antigravity, the app-server for Codex (`codex.rs::start_inner` → `spawn_with_lifeline`, then `exec_client` into `codex --remote`). A held Codex session already has holder = `codex --remote`, agent = app-server.

**Delivers:** every held launch goes through `session.continue` into one server `session_runtime`, the provider is the holder's child, and the person sees preparation progress and failure from the reply. **Teaches:** whether five harnesses run from a launch value under an empty process environment, whether Codex's lifeline survives a server restart when the holder opens it, and whether a wake as stop-then-start keeps the Antigravity pane.

- **1. Launch as data — done in `d0a41f0868`.** Five harnesses build `ProviderLaunch` with explicit cwd and environment.
- **2a. Holder rev 5 — done in `ce5c13e459`.** Prepared stdin, stderr and FIFO launches, controlling tty, child birth time, rev-4 wire compatibility; registry readopt keeps child and FIFO writer across a registry restart.
- **2b. Server runtime, one `start(session, terminal)`.** In order:
  1. **A minted ID claims the attachment** (concept review 4, finding 2; replaces review 3's "the request is the launcher"). The server mints one `LfProcessId` per start (`session.continue`, recovery, wake) and claims through the same `attach_in` chat uses, passing `AttachingLf { lf_process_id: start, holder: the server's own pid + birth, terminal: Some(terminal) }` as a value. The ID is launcher and "attached" marker exactly as `attach_in` writes them now, and is what the agent's own `lf` commands name as origin. No journal row is added (the table that would hold it is leaving, LOO-965). The claim functions in `process/attachment.rs` take `AttachingLf` from their caller; chat passes one built from its own process, so there is one claim path. For work sessions delete `validate_launch`, the `AGENT_CALLER_ENV` round-trip into a launcher, and `current_start` reading the process. The server stays the holder until `Started`, so a server killed mid-start is a dead holder the reaper already retires and the next `lf resume` passes `prepare_resume`; if the child did start, `holder.list()` readopt writes the holder columns from `Held.child`. *Passed over:* a claim with no holder pid until `Started` (a killed server leaves "already has an attached LfProcess; connect to it" with nothing to connect to); an optional launcher (changes `SessionAttachment`, the `AgentCaller` env format running providers hold, and the "attached" queries, to record less). *Collision, kept visible for `ship-review`:* this stretches `LfProcessId` to name a start, not an `lf` process; `journal/request.rs`'s "a request is not an owner" still holds because the owner is the terminal's child. Column renames belong with LOO-965.
  2. **One launch type — done in `be10b0e095`.** Chat and the holder use the same `os_process::ProviderLaunch`. The holder wire keeps the environment's list-of-pairs encoding. Native Chat passes UTF-8 environment entries only, reversing questions.md item 7.
  3. **Resolved cwd — done in `be10b0e095`.** Native preparation takes its directory explicitly. Codex startup parameters, OpenCode instructions and Antigravity launch folders use that directory without cloning the config to fill `AgentConfig.cwd`.
  4. **Holder identity from `Started`** (concept review 4, finding 1; answers target 5). One fenced store write beside `record_agent_process_identity` sets `attached_pid`/`attached_os_started_at` from `Started` (promote the test-only `test_set_holder` body). The server calls it for all five harnesses, and calls `record_agent_process_identity` only when `Prepared.remote` is `None` (Codex keeps its app-server as agent). Reword `AttachmentHolder`'s doc: the OS process holding the attachment, an `lf` for chat and headless runs, the held terminal's child for a work session. Check `recorded_lfs`' one consumer (it lists `attached_pid` as "every lf an owner record says runs"; it has been a provider pid after every held `exec`) and correct its description. The five-harness holder test changes from asserting the `InvalidAuthority` conflict to asserting both pairs.
  5. **Fresh starts** move from `server/service.rs` and `server/recovery.rs` into `server/session_runtime.rs`. `session.continue` gains nullable `env`/`placement`, `progress` frames and a typed `error`; the `ask_there` forward nulls `env`. Delete `session.start`. Carry the supplied provider home into Claude's status-line lookup and Codex transcript adoption; resolve the hook executable and socket from Machine context; remove the remaining env reads on the path (`PI_CODING_AGENT_DIR` `pi.rs:113`, terminal-host names `terminal_title.rs:108`, `PATH` lookups `claude.rs:611`, `antigravity.rs:737`, `native_session.rs:1193`, and Codex's `std::env::var(key)` fallback `codex.rs:656`), or show each is off the served path (in the server they answer with launchd's environment). Claude's first-message file goes in the terminal's `holders/<sha12>/<terminal>/` directory, not `$LF_HOME/tmp/` (unpruned; review note B).
  6. **Wake is stop-then-start** (finding 2). Split holder `Cycle` into `End { terminal, pid, keep } -> Ended { exit } | Skipped` (kills the child, keeps the PTY, keeps Cycle's draft/readiness checks) and `Start` accepted for a kept terminal. Server wake: claim steers → `End` → `settle_exit(old attachment)` → `start(session, kept terminal)` with steers as a Rust argument. Nothing is published before the old process has an observed exit, so `prepare_resume` passes unchanged and a skipped wake leaves the store untouched. Deletes the holder's armed replacement launch (`CycleState`), `recovery_launch` + `LF_WAKE_STEERS`, `replacing_held_provider()`. After `End` and `settle_exit` the old attachment is released, so the new claim (step 2b.1) finds no holder and an ended agent and `prepare_resume` passes unchanged (review 4 confirmed). Before adding release machinery, answer from the code what releases claimed steers today if the launcher dies mid-wake; a server death between `Ended` and `Start` leaves an exited-child terminal the registry already readopts. Rev ≤4 holders: wake skips (must-survive revision above). *Passed over:* a pre-exec gate in the holder (child spawned stopped, exec on a second request): new holder state and a child that waits forever if the server dies.
- **3. Launch exclusion.** Server takes `lock_session_process` on a blocking thread per start; delete `ConversationLaunch.lock` / `Cli.launch_lock` / `AgentConfig.launch_lock` threading.
- **4. Exit settlement.** One `ExitSettlement` / `settle_exit()` (also used by wake's `End`), `LegacyExitRecord` read fallback marked with its removal Task; `ExitSettlement` carries `capture_key`/`captured_event`, so `CaptureHandoff` goes here. Delete `harness/native_exit.rs`, `Handoff`, `transport::current()`, `LF_TRANSPORT_*`, `exec_native`, `exec_client`, `Request::{ExitRecord,NativeStarted,Directory}`.
- **5. Transport tests.** Move raw held-terminal tests in `transport_tests.rs` onto `Registry` or `TaskShellStart`.

**Managed preparation.** Codex reaches `harness/agent_process.rs::context_environment` before its app-server starts. That function probes the Machine socket and can run `lf install server`. The holder matrix starts an isolated Machine first. Carry the existing Machine context into the served preparation path and keep installation readiness with CLI callers.

**Startup recovery.** For a direct provider, keep the agent reservation until the holder confirms birth or inventory recovers it. `prepare_resume` treats `spawn_requested` without a PID as unresolved, even after the launching server dies. Codex's app-server keeps its existing spawn handshake.

**Docs commit `63a302d2a0`** describes Pass 2 behavior (`history.db` captures, 90-day retention, zero `$LF_HOME/runs/` writes, hourly pruning of `logs/`/`tmp/skills/`/`handoffs/`) that moved to **LOO-1264**. Revert/trim those Pass 2 paragraphs in this branch so docs on LOO-1259 describe only what LOO-1259 ships (server-side startup progress/errors, environment per door, direct provider-under-`lf holder run` in `ps`, and the rev-≤4 Antigravity wake sentence in `docs/sessions.md` with step 2b.6).

### Pass 2 — Moved to LOO-1264 (do not build here)

Filed as `LOO-1264` with the settled 90-day retention decision (prompts/replay and `--context`/`--instructions` expire at 90 days in `history.db::session_history`; `turns` stay permanent).

### Pass 3 — Moved to LOO-1263 (do not build here)

Filed as `LOO-1263` (`process/` consolidation, replacing `harness/dispatch.rs`'s manual Future poller, and replacing `transport/lifetime.rs`'s 2-second SQLite poll).

### Pass 4 — Shared framing, slim `Hosted`, scoped docs (in scope for LOO-1259)

- Share the 5-byte `tag | len` codec between `transport/wire.rs` and `terminal_holder/wire.rs` (bit-identical bytes).
- Slim `Hosted`/`Registry` of leftover handoff fields; split `transport.rs`'s relay loop.
- Trim `docs/telemetry.md`, `docs/security.md`, and `docs/troubleshooting.md` of Pass 2 (`LOO-1264`) claims; keep Pass 1 docs and update `docs/dev/reference*.md`, `transport/README.md`, `server/README.md`; run `lf security-review` and Swift `ServerProtocolTests` + `OwnerStreamTests`.

---

## Review targets

For the review after the server cutover (Pass 1 steps 2b.1, 2b.4–2b.6, 3, 4). Target 1 is met (review 4); target 2 is mostly met.

1. Each `HarnessKind::ALL` launch runs under an empty process environment and a resolved cwd; nothing on the served path reads `current_dir()`, `PI_CODING_AGENT_DIR`, terminal-host variables, `LF_WAKE_STEERS`, `PATH` or Codex's `std::env::var` fallback from the process.
2. Claude in a held terminal receives a 400 KB first message with no prompt in argv or env, then accepts a viewer's keys — through a real served start.
3. Quitting a held Codex terminal stops its app-server while the Machine server keeps running; restarting the server from a cold app-server does not stop it, and a reattached viewer gets screen output — through a real served start.
4. After a held start, the attachment's holder is the pid and birth the holder reported, for all five harnesses; the agent is the same process for four and the app-server for Codex; an immediate exit records both pairs whole.
5. A server stopped between claim and `Started` leaves a conversation the next `lf resume` opens, with no reboot.
6. A failed first open shows one error, the same text, in a terminal, a Desktop pane and a `session.continue`-only client; no held terminal is left.
7. One launch lock: a local `lf -b steer` and a server start of the same Session exclude each other.
8. `session.continue` forwarded to another Machine carries no caller environment (wire fixture test).
9. No production `transport::current()`; `ps` shows the provider as the holder's direct child for all five harnesses.
10. No function reachable from a served start reads `current_lf_process_id()`, `current_holder()` or `transport::current()`; the claim is made with an ID minted for that start, through the same `attach_in` chat uses.
11. An Antigravity idle wake on a rev-5 holder ends the old attachment with an observed exit before the new one exists, keeps the pane, and a skipped wake leaves the store as it found it.

## Deferred findings

- **Rename `session.continue`** (review note C). With `session.start` gone it means "make sure this Session has a held terminal". One Swift case and one fixture; cheap now, not required.
- **Preparation panic or hang inside the server** (note E, speculative). `spawn_blocking` and the per-Session lock contain it to that Session; held agents do not depend on the server. No machinery.
- **Rex still shows `lf`** (note D). The viewer relay stays the pane's foreground program; the 2026-11-05 agent-in-terminal sketch is neither revived nor foreclosed.
- **Older holder silently ignores a launch path** (review 2, note B). Moot once the server sends starts only to its own build's holder and wake uses `End`+`Start`.
- **Older server meeting a newer holder (downgrade)** (review 3, note D). Not a setup this work serves; no machinery.
- **`holder` names two ideas** (review 3): the PTY owner and `AttachmentHolder`/`agent.holder`. Step 2b.4 rewords the doc; a rename of the attachment side is optional cleanup.
- **Two terminal columns** (review 4, note A). `held_terminal_id` (read by `session_terminal`) and `attached_terminal_id` (set at claim and by `record_session_terminal`) hold the same value for a work session once `transport::current()` is gone. Check what chat stores in the second; if a duplicate, it is a staged drop for LOO-965, not this Task.
- **Server dies between `holder.start` and the identity write while a second client resumes before readopt** (review 4, note E, speculative). The launch lock and `session_terminal` already send that client to the live terminal. No machinery.
- **First-message file left if the server dies before `Started`** (note C). Owner-only, in the terminal directory settlement removes (step 2b.5); recovery restarts from the store, not the file.
- **122,880-byte `validate_terminal_turn` cap** (note D, "cmux's per-argument transport limit") may no longer apply on the held path for OpenCode and Antigravity once no `lf` sits between host and provider. One look during Pass 1 step 2; not asked for.
- **`LegacyExitRecord` removal.** Needed only until conversations started before the upgrade end; file its removal Task with Pass 1.

---

## Open decisions

**Loop status (unblocked 2026-12-04):** Decisions 2 and 3 are answered. Proceeding with the Pass 1 server cutover (steps 2b.1, 2b.4–2b.6, 3–5) and Pass 4 (shared framing, slim `Hosted`, scoped docs), judged against `## Review targets`.

0. **Antigravity wake for terminals open across `lf install`** (review 3, question 1) — taken as (a): the steer waits for the next turn; reopening restores idle wake. Matches recorded direction that old-peer support is rejected; lasts only until each old conversation is reopened. (b) close and reopen in a new terminal (loses scrollback); (c) keep the in-PTY launcher for old terminals (defers the Task's main deletion). For `ship-review`; not undoable for a shipped release.
1. **Environment per door** — taken as (a) keep both; (b) always the Machine's is the simpler model and a later deletion. For `ship-review`.
2. **Capture and replay retention — decided: (a) 90 days for both prompts/replay and `--context`/`--instructions`** (`turns` stay permanent; dates legacy `$LF_HOME/runs/` reader removal). Recorded in Wave `runtime` memory and carried into `LOO-1264`.
3. **One PR or three — decided: (b) three Tasks/PRs.** LOO-1259 ships Pass 1 + Pass 4 (direct start, shared framing, slim `Hosted`, scoped docs). Pass 2 filed as `LOO-1264`; Pass 3 filed as `LOO-1263`.

---

## User-facing docs written

- `docs/sessions.md` — startup progress and error reporting from the server across terminal/Desktop/phone, held work-session environment by door (including no forwarding to remote Machines), and rev-≤4 Antigravity wake note (added with step 2b.6).
- `docs/troubleshooting.md` — direct provider-under-`lf holder run` process tree in `ps`. (Trim Pass 2 hourly pruning / `history.db` capture paragraphs from `docs/telemetry.md`, `docs/security.md`, and `docs/troubleshooting.md` so they ship with `LOO-1264`, not ahead of code.)

---

## Done when

- Held interactive sessions across all five harnesses (`claude`, `codex`, `opencode`, `pi`, `antigravity`) resolve once and spawn their provider directly inside `terminal_holder` through `SessionContinue` with unified exit settlement — no CLI argv re-exec of `lf resume`, no `ServerOperation::SessionStart`, no `harness/native_exit.rs`, no `CaptureHandoff`, no `LF_TRANSPORT_*`/`LF_WAKE_STEERS`/`replacing_held_provider()`, and no 5-layer `LaunchLock` `Option<File>` threading.
- `transport/wire.rs` and `terminal_holder/wire.rs` share one 5-byte frame codec with bit-identical wire bytes, and `Hosted` is stripped of child control requests and capture-handoff persistence.
- Held-terminal server-restart survival (including Codex app-server lifeline continuity), `lf install` upgrade compatibility with rev 1–4 holders and in-flight `exit-record.json`, multi-viewer attachment, Swift `ServerProtocolTests` + `OwnerStreamTests`, and Antigravity rev-5 idle wake all pass.
- Docs on the branch match what ships in LOO-1259 (Pass 2 `history.db` capture / `$LF_HOME/runs/` removal prose removed so it lands with `LOO-1264`).
