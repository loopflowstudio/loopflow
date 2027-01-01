# Harden `agy --server` daemon env and inactive-daemon wake receipts

## Outcome & demo

1. **Poisoned `agy` daemon cannot hijack `lf` tool attribution, and warns on start.** If someone manually runs `agy server start` from inside an `lf` Session, the daemon inherits that Session's `LF_AGENT_CALLER` (and other `LF_*` bindings). Previously, `antigravity::server::restore_tool_environment()` bailed out whenever `LF_AGENT_CALLER` was already set, so every `lf` tool invoked by other `agy --server` Sessions ran as the wrong Session. Now:
   - `restore_tool_environment()` checks `ANTIGRAVITY_ROOT_CONVERSATION_ID` -> `antigravity_server_agent(&thread)` first and overrides any mismatched `LF_AGENT_CALLER` with that conversation's `agy-<agent>.env` (and strips the mismatched caller if the env file is unreadable).
   - `hook.sh` detects when the daemon environment already carries `LF_AGENT_CALLER` before sourcing `agy-<agent>.env`, and passes `LF_AGY_DAEMON_CALLER=1` to `lf __context-block`, which logs a `tracing::warn!` and adds a one-sentence notice to the `Start` context block telling the session to reset the daemon with `agy server stop` outside an `lf` Session.
2. **Inactive-daemon wakes record a truthful wake failure.** When `agy server` stops under an open TUI (held Work session or direct Chat), `antigravity::server::wake()` keeps steers unread and `yielded = 1` as before, and now records `store.record_wake_failure(adapter, ...)` so `lf steer`, `lf session steers`, `steer.get`, and `steer.preview` report `could not start for the steer (Antigravity server unavailable)` instead of `is set to wake` / `is set to wake in its terminal`. Once the daemon starts again and a wake (or manual turn) succeeds, `start_failure` clears automatically.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib harness::antigravity::tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::wake::tests::antigravity_server_ < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test context_block_tests --test session_launch_contract antigravity_server < /dev/null
```
All pass: poisoned-daemon `lf` tools resolve to their own Session, poisoned-daemon `hook.sh` -> `lf __context-block` emits the `Start` warning (clean daemons and standalone fallbacks emit none), and inactive-daemon wakes record `Antigravity server unavailable` on receipts for both held Work sessions and direct Chats and clear it on recovery.

## Noun inventory

| Noun | Disposition | Distinct behavior / notes |
|---|---|---|
| `antigravity::server::restore_tool_environment` | survives (reshaped) | Recovers an `agy --server` tool's launch env from `ANTIGRAVITY_ROOT_CONVERSATION_ID` before CLI admission; now overrides mismatched `LF_AGENT_CALLER` instead of yielding to it. |
| Early `if var_os(AGENT_CALLER_ENV).is_some()` guard in `restore_tool_environment` | deleted | Replaced by `ANTIGRAVITY_ROOT_CONVERSATION_ID`-first lookup + `agent_process_id` match check. |
| `antigravity::server::DAEMON_CALLER_ENV` (`LF_AGY_DAEMON_CALLER`) | survives (new internal env var) | Single-invocation signal from `hook.sh` to `lf __context-block` that the daemon carried `LF_AGENT_CALLER` before `agy-<agent>.env` was sourced. Backwards-compatible across `lf` upgrades (unlike adding a CLI flag to `__context-block`). |
| `antigravity::hook_script` (`hook.sh`) | survives (reshaped) | Captures `[ -n "${LF_AGENT_CALLER:-}" ]` inside `if [ -r <env> ]` before sourcing `<env>` and passes `LF_AGY_DAEMON_CALLER` on the `lf __context-block` invocation only. |
| `lf::commands::context::emit_block` (`lf __context-block`) | survives (reshaped) | Emits `tracing::warn!` + one-sentence `Start` system notice when `kind == Antigravity`, `moment == Start`, and `LF_AGY_DAEMON_CALLER` is non-empty. |
| `antigravity::server::wake` | survives (reshaped) | Records `store.record_wake_failure(adapter, ...)` on pre-`record_woken` failures (inactive `agy server status`, status spawn/timeout, bad `agent_command`, `validate_terminal_turn`) while keeping steers unclaimed and `yielded = 1`. |
| `SqliteStore::record_wake_failure` & `agent_sessions.start_failure` | survives (unchanged) | Existing canonical wake-failure record, already read by `SteerDeliveryContext::state` for `Wake` / `ChatWake` / `NeedsReopen` and cleared by `record_woken` / `record_native_turn`. |

**Migration-only pieces:** none. Zero schema changes, zero migrations, zero wire DTO changes, zero new CLI flags.

## Source of truth & affected surfaces

- **Tool identity (`agy --server`):** canonical ownership lives in `agent_sessions` (`provider_thread`, `agent_process_id`, `agent_ended_at IS NULL`, `AGY_SERVER_ATTACHED`, unique `count(*)=1`) paired with `LF_HOME/context-deliveries/agy-<agent>.env`.
  - Consumers: `journal::with_process` -> `restore_tool_environment` -> `journal::agent_caller()` (all `lf` CLI commands invoked from daemon tools).
  - Absent/error states:
    - `ANTIGRAVITY_ROOT_CONVERSATION_ID` unset (all non-Antigravity commands and nested `lf` launches, which strip it via `remove_caller_session_env()` and `agy-<agent>.env`): instant no-op.
    - Registry absent or `antigravity_server_agent(&thread)` is `None` (standalone `agy`, ended `--server` launch, ambiguous `count(*) > 1`, raw `agy --server`): env left untouched, so standalone `agy` keeps its own `LF_AGENT_CALLER`.
    - `antigravity_server_agent(&thread)` is `Some(agent)` and `LF_AGENT_CALLER` already parses to `agent_process_id == Some(agent)`: already restored, no-op.
    - `Some(agent)` with absent or mismatched `LF_AGENT_CALLER`: strip any mismatched `LF_AGENT_CALLER` first, then parse and apply `agy-<agent>.env` (which installs this launch's `LF_AGENT_CALLER`, `LF_HELD_TERMINAL`, `LOOPFLOW_DIRECTIVE_FILE`, `LF_CAPTURE_KEY`, `LF_HOME`, configured env, and unsets `ANTIGRAVITY_ROOT_CONVERSATION_ID`). If `agy-<agent>.env` is unreadable, the mismatched caller stays removed so the wrong Session is never attributed.
- **Poisoned-daemon detection (`hook.sh` -> `lf __context-block`):**
  - Only active when `agy-<agent>.env` is readable (`[ -r <path> ]`), which is true exclusively for `--server` launches (standalone fallback never writes the env file; headless `agy` omits the env block).
  - Sets `LF_AGY_DAEMON_CALLER="$daemon_caller"` on the `lf __context-block` command line alone (`""` when clean, `"1"` when poisoned), preventing ambient inheritance.
  - `emit_block` warns only on `ContextMoment::Start` (once per launch / `/new` / `/fork` / `/resume`, never spamming tool calls or stops). Because Antigravity uses `ContextChannel::Task` (steers go in `userMessage`), passing the notice into `delivery.block_with_prefix(moment, ...)` places it cleanly in `systemMessage` without colliding with steers.
- **Wake failures (`agy --server`):** canonical record is `agent_sessions.start_failure` updated via `store.record_wake_failure(adapter, ...)`.
  - Consumers: `SteerDeliveryContext::state()` (`rust/loopflow-execution/src/engine/steer.rs`) powers `lf steer`, `lf session steers`, `steer.get`, `steer.preview`, and Desktop/Mobile receipts. `state()` already turns `Delivery::Wake | Delivery::ChatWake | Delivery::NeedsReopen` into `Delivery::StartFailed(reason)` whenever `reader.start_failure` is `Some`.
  - Recovery: `store.record_woken(adapter)` (on a later successful wake) and `store.record_native_turn(adapter, ..., yielded=true, ...)` (on a manual turn) both clear `start_failure = NULL`.
  - Error states: `StoreError::ReaderFloorUnmet` propagates without attempting `record_wake_failure`. If `record_wake_failure` itself fails, log `tracing::warn!` and still return the original wake error.
- **Sibling harness comparison (chat vs work session):**
  - Claude (`Reach::Inbox(Claude)`), OpenCode and Pi (`Reach::Inbox(Socket)`): wake endpoints live inside the provider process itself — no separate shared daemon can stop while the TUI remains open.
  - Codex (`Reach::Codex`): per-Session app-server owned by the launch, not a shared cross-Session daemon.
  - Standalone Antigravity: held Work sessions (`Reach::Terminal`) already call `record_wake_failure` in `server::session_runtime::wake`; direct Chats (`Reach::AntigravityChat`) already call `record_start_failure` in `harness::native_session`.
  - `agy --server` (`Reach::AntigravityServer`): covers both held Work sessions (`chat = false`) and direct Chats (`chat = true`). Both route through `antigravity::server::wake` and both map `start_failure` to `Delivery::StartFailed` in `SteerDeliveryContext::state`.

## Boundaries & security

- **Latency & write amplification:**
  - `restore_tool_environment` skips SQLite entirely when `ANTIGRAVITY_ROOT_CONVERSATION_ID` is unset.
  - `record_wake_failure` executes `UPDATE agent_sessions SET start_failure=?3 WHERE id=?1 AND agent_process_id=?2 AND start_failure IS NOT ?3`, so periodic watcher retries while the daemon stays stopped do not repeatedly rewrite the row or clobber a replacement launch.
  - `hook.sh` adds zero subprocesses; `daemon_caller` is pure POSIX shell test syntax.
- **Security and privacy:**
  - Never log or emit raw `LF_AGENT_CALLER` or env values in warnings or the `Start` notice (only the boolean fact that the daemon inherited `LF_AGENT_CALLER`).
  - Stripping a mismatched `LF_AGENT_CALLER` even when `agy-<agent>.env` is unreadable prevents cross-Session identity misattribution on partial failures.
  - No auth, secrets, outbound data, or untrusted input changes — `lf security-review` is not required.

## What goes

- Delete the unconditional `if std::env::var_os(crate::process::AGENT_CALLER_ENV).is_some() { return Ok(()); }` early return in `rust/loopflow-execution/src/harness/antigravity/server.rs`.
- Replace the stale `AGENT_CALLER_ENV = "nested"` assertion in `rust/loopflow-execution/src/harness/antigravity.rs::tests::server_hooks_and_tools_recover_only_the_live_launch` (which asserted the buggy precedence) with focused assertions for poisoned-daemon override, unreadable-env stripping, standalone `agy` preservation, and nested-launch preservation.
- **Exclusions:** Do not auto-restart an inactive `agy` daemon during wake (respect explicit `agy server stop`), do not add a new CLI flag to `__context-block`, do not touch SQLite schema or other harnesses.

## Passes

### Pass 1: Harden `agy --server` daemon env recovery and `hook.sh` / `__context-block` warning

1. `rust/loopflow-execution/src/harness/antigravity/server.rs`:
   - Add `pub const DAEMON_CALLER_ENV: &str = "LF_AGY_DAEMON_CALLER";`.
   - Rewrite `restore_tool_environment()` to read `ANTIGRAVITY_ROOT_CONVERSATION_ID` and query `antigravity_server_agent(&thread)` first; if `Some(agent)` and `LF_AGENT_CALLER` does not parse to `agent_process_id == Some(agent)`, remove `LF_AGENT_CALLER` and load/apply `agy-<agent>.env`.
2. `rust/loopflow-execution/src/harness/antigravity.rs`:
   - Update `hook_script()` when `env` is `Some(path)` to record `daemon_caller=1` when `LF_AGENT_CALLER` is non-empty before sourcing `<path>`, and pass `LF_AGY_DAEMON_CALLER="$daemon_caller"` on the `lf __context-block` command line.
3. `rust/loopflow/src/lf/commands/context.rs`:
   - In `emit_block()`, when `kind == HarnessKind::Antigravity && moment == ContextMoment::Start` and `LF_AGY_DAEMON_CALLER` is non-empty, log `tracing::warn!` and prepend a concise reference notice to `delivery.block_with_prefix(...)`.
4. Tests:
   - Update `antigravity::tests::server_hooks_and_tools_recover_only_the_live_launch` to cover poisoned-daemon override (caller + `LF_HELD_TERMINAL` + `LOOPFLOW_DIRECTIVE_FILE`), unreadable env file stripping mismatched caller, standalone `agy` preservation, nested-launch preservation (without `ANTIGRAVITY_ROOT_CONVERSATION_ID`), and `hook.sh` passing `LF_AGY_DAEMON_CALLER=1` only when `[ -r <env> ]` and `LF_AGENT_CALLER` was set.
   - Add a focused test in `rust/loopflow/tests/context_block_tests.rs` verifying `lf __context-block --moment tool --harness agy` emits the warning notice on `Start` when `LF_AGY_DAEMON_CALLER=1` and emits none when unset or on later tool calls.
   - Extend the `agy --server` tool test in `rust/loopflow/tests/session_launch_contract.rs` (or add a focused case) verifying a tool running `lf steer` with a foreign `LF_AGENT_CALLER` in the daemon env still records `sender_session_id` as the live Session.

### Pass 2: Record inactive-daemon wake failures and verify receipts

1. `rust/loopflow-execution/src/harness/antigravity/server.rs`:
   - In `wake()`, wrap the pre-`record_woken` steps (`agent_command`, `agy server status`, `validate_terminal_turn`) so any non-`ReaderFloorUnmet` error before `record_woken` calls `store.record_wake_failure(adapter, &format!("{error:#}"))` (logging a warning if recording fails) while leaving steers unclaimed/released and `yielded = 1`.
2. `docs/sessions.md`:
   - Update the Antigravity server-unreachable sentence so it states that steers stay queued and the receipt reports the wake failure until the server runs again.
3. Tests (`rust/loopflow/src/server/wake.rs`):
   - Extend `antigravity_server_wakes_a_yielded_turn_with_timers_and_releases_refused_input` to assert that after an inactive-daemon wake, `waiter.start_failure` is `Some("Antigravity server unavailable")`, steers remain unread and unclaimed, `SteerDeliveryContext::Server(None).read` and `.page` report `could not start for the steer (Antigravity server unavailable)` instead of `is set to wake`, and a subsequent successful wake clears `start_failure` to `None`.
   - Add a focused check for direct `agy --server` chats (`chat = true`) when the daemon is inactive (receipt reports `could not start for the steer (Antigravity server unavailable)` instead of `is set to wake in its terminal`) and for `validate_terminal_turn` failure recording `start_failure` + releasing steers.
