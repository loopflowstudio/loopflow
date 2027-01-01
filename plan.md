# Harden `agy --server` daemon env and inactive-daemon wake receipts

## Outcome & demo

1. **A poisoned `agy` daemon cannot hijack `lf` tool attribution.** If someone manually runs `agy server start` from inside an `lf` Session, the daemon inherits that Session's `LF_AGENT_CALLER` (and other `LF_*` bindings). Today `antigravity::server::restore_tool_environment()` bails out whenever `LF_AGENT_CALLER` is already set, so every `lf` tool invoked by other `agy --server` Sessions runs as the wrong Session. Now the registry decides: when `ANTIGRAVITY_ROOT_CONVERSATION_ID` names a live `--server` launch, `restore_tool_environment()` removes whatever `LF_AGENT_CALLER` the daemon carried and applies that launch's `agy-<agent>.env`. No warning, no new env var, no `hook.sh` or `__context-block` change (see "What goes").
2. **A failed `agy --server` wake shows on the receipt.** When `agy server` stops under an open TUI (held Work session or direct Chat), the wake keeps steers unread and `yielded = 1` as before, and the dispatcher now records `store.record_wake_failure(adapter, ...)` so `lf steer`, `lf session steers`, `steer.get`, and `steer.preview` report `could not start for the steer (Antigravity server unavailable)` instead of `is set to wake` / `is set to wake in its terminal`. The periodic wake pass retries; once the daemon runs again and a wake (or manual turn) succeeds, `start_failure` clears.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib harness::antigravity::tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::wake::tests::antigravity_server_ < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test session_launch_contract antigravity_server < /dev/null
```
All pass: a tool in a poisoned daemon resolves to its own conversation's Session, and inactive-daemon wakes put `Antigravity server unavailable` on receipts for both held Work sessions and direct Chats and clear it on recovery.

## Noun inventory

| Noun | Disposition | Distinct behavior / notes |
|---|---|---|
| `antigravity::server::restore_tool_environment` | survives (reshaped) | Recovers an `agy --server` tool's launch env from `ANTIGRAVITY_ROOT_CONVERSATION_ID` before CLI admission. The registry match alone decides; an inherited `LF_AGENT_CALLER` is no longer consulted. |
| Early `if var_os(AGENT_CALLER_ENV).is_some()` guard | deleted | It encoded "a nested launch already carrying its own caller wins", but a nested launch never carries `ANTIGRAVITY_ROOT_CONVERSATION_ID` (`remove_caller_session_env` strips it; `agy-<agent>.env` unsets it). With the ID set and a live `--server` launch matched, any caller present came from the daemon. |
| "caller already matches this agent" check (earlier plan) | deleted before built | Same argument: the state "ID set, server launch matched, caller already correct" has no real producer, so parsing `AgentCaller` to compare `agent_process_id` guards nothing. Remove the caller and apply the file unconditionally. |
| `LF_AGY_DAEMON_CALLER` / `DAEMON_CALLER_ENV`, `hook.sh` capture, `emit_block` Start notice (earlier plan) | deleted before built | See "What goes": the only conversations that could show the notice are the ones the override already repairs, its reader is the model, and its advice stops the shared daemon under every open TUI. |
| `antigravity::hook_script` (`hook.sh`) | survives (unchanged) | Already sources `agy-<agent>.env` unconditionally, so hooks were never misattributed. |
| `antigravity::server::wake` | survives (unchanged) | Still returns its error; steers stay unclaimed or are released; `undo_wake` still records a post-reservation failure. |
| `server::wake::wake` dispatcher, `Reach::AntigravityServer` arm | survives (reshaped) | Records `record_wake_failure` for any failed server wake except `ReaderFloorUnmet`, the same way `session_runtime::wake` does for held terminals. One rule ("a failed wake is recorded") instead of a pre-/post-`record_woken` partition. |
| `SqliteStore::record_wake_failure` & `agent_sessions.start_failure` | survives (unchanged) | Existing wake-failure record, read by `SteerDeliveryContext::state` for `Wake` / `ChatWake` / `NeedsReopen`, cleared by `record_woken` / `record_native_turn`. Idempotent (`start_failure IS NOT ?3`), so periodic retries and the `undo_wake` overlap write nothing new. |

**Migration-only pieces:** none. Zero schema changes, migrations, wire DTO changes, CLI flags, or env vars.

## Source of truth & affected surfaces

- **Tool identity (`agy --server`):** ownership lives in `agent_sessions` (`provider_thread`, `agent_process_id`, `agent_ended_at IS NULL`, `AGY_SERVER_ATTACHED`, unique `count(*)=1`) paired with `LF_HOME/context-deliveries/agy-<agent>.env`. The file exports or unsets every name in `caller_session_env()` (including `LF_AGENT_CALLER`, `LF_PROCESS_ID`, `LF_EXECUTION_ID`, `ANTIGRAVITY_ROOT_CONVERSATION_ID`), so applying it replaces the whole inherited `lf` identity, not just the caller.
  - Consumers: `journal::with_process` -> `restore_tool_environment` -> `journal::agent_caller()` (all `lf` CLI commands invoked from daemon tools).
  - States:
    - `ANTIGRAVITY_ROOT_CONVERSATION_ID` unset (non-Antigravity commands, nested `lf` launches, hook-run `lf` after `hook.sh` sourced the file): instant no-op, no SQLite.
    - Registry absent or `antigravity_server_agent(&thread)` is `None` (standalone `agy`, ended `--server` launch, ambiguous `count(*) > 1`, raw `agy --server`): env untouched, so standalone `agy` keeps its own `LF_AGENT_CALLER`.
    - `Some(agent)`: remove `LF_AGENT_CALLER`, then parse and apply `agy-<agent>.env`. If the file is unreadable or invalid the caller stays removed, so the wrong Session is never attributed; `with_process` already logs the error.
- **Wake failures (`agy --server`):** the record is `agent_sessions.start_failure` via `store.record_wake_failure(adapter, ...)`, written in the `Reach::AntigravityServer` arm of `rust/loopflow/src/server/wake.rs::wake`.
  - Consumers: `SteerDeliveryContext::state()` (`rust/loopflow-execution/src/engine/steer.rs`) powers `lf steer`, `lf session steers`, `steer.get`, `steer.preview`, and Desktop/Mobile receipts; it already turns `Wake | ChatWake | NeedsReopen` into `StartFailed(reason)` when `start_failure` is set.
  - Recovery: the periodic wake pass calls `wake_idle` again; `record_woken` (successful wake) and `record_native_turn` (manual turn) clear `start_failure`.
  - Error states: `reader_floor_unmet` errors propagate unrecorded. If `record_wake_failure` itself fails, `tracing::warn!` and return the original wake error.
  - The arm runs only after `has_steers_to_wake`, so a failure is never recorded with nothing pending.
- **Sibling harnesses:** Claude, OpenCode, Pi inboxes and the per-Session Codex app-server have no shared daemon that can stop under an open TUI. Standalone Antigravity already records (`session_runtime::wake` for held terminals, `native_session` for direct Chats). `Reach::AntigravityServer` covers both held Work sessions and direct Chats through the one arm.

## Boundaries & security

- `restore_tool_environment` skips SQLite when `ANTIGRAVITY_ROOT_CONVERSATION_ID` is unset; nothing is added to the hot path.
- Never log `LF_AGENT_CALLER` or env values.
- Removing an inherited caller when `agy-<agent>.env` is unreadable prevents cross-Session misattribution on partial failure.
- No auth, secrets, outbound data, or untrusted input changes — `lf security-review` is not required.

## What goes

- The `if std::env::var_os(AGENT_CALLER_ENV).is_some() { return Ok(()); }` early return in `rust/loopflow-execution/src/harness/antigravity/server.rs`, and its doc sentence "A nested launch already carrying its own caller wins."
- The `AGENT_CALLER_ENV = "nested"` assertion in `antigravity::tests::server_hooks_and_tools_recover_only_the_live_launch`: it sets the root conversation ID and a caller together, a state no nested launch produces.
- **The poisoned-daemon `Start` warning, before it is built.** Reasons, in order of weight:
  1. `hook.sh` exists only in folders `lf` launched, and only reads `agy-<agent>.env` for `--server` launches. Those are exactly the conversations the override repairs completely (the env file resets every `lf` marker). The conversations still affected — a raw `agy --server` conversation — have no `lf` hook and would never see it.
  2. The `Start` block is read by the model. The action ("`agy server stop` outside an `lf` Session") is one it cannot take from inside its own Session.
  3. Following the advice stops the shared daemon under every open `agy --server` TUI, which is the failure half 2 of this Task reports.
  The brief offered warn **or** strip/ignore; this takes strip/ignore.
- **Exclusions:** no daemon restart during wake (see Deferred findings f1), no CLI flag or env var, no SQLite schema change, no other harness.

## Passes

### Pass 1: registry-first tool environment

1. `rust/loopflow-execution/src/harness/antigravity/server.rs`: in `restore_tool_environment()`, delete the early return; after `antigravity_server_agent(&thread)` returns `Some(agent)`, `std::env::remove_var(AGENT_CALLER_ENV)` and then read/parse/apply the file as today. Update the doc comment to say the registry match decides.
2. Tests:
   - `antigravity::tests::server_hooks_and_tools_recover_only_the_live_launch`: replace the "nested wins" assertion with (a) daemon carries a foreign `LF_AGENT_CALLER` plus root ID -> caller, `LF_HELD_TERMINAL`, `LOOPFLOW_DIRECTIVE_FILE` are this launch's; (b) env file missing -> returns an error and `LF_AGENT_CALLER` is unset; (c) caller set with no root ID -> untouched; (d) root ID that matches no live `--server` launch (existing ended-launch case) with a caller set -> caller untouched.
   - `rust/loopflow/tests/session_launch_contract.rs`: extend the `agy --server` tool case so a tool running `lf steer` with a foreign `LF_AGENT_CALLER` in the daemon env records `sender_session_id` as the live Session.

### Pass 2: record failed server wakes

1. `rust/loopflow/src/server/wake.rs`: in the `Reach::AntigravityServer` arm, on `Err(error)` where `!super::reader_floor_unmet(&error)`, call `store.record_wake_failure(adapter, &format!("{error:#}"))` (warn if that fails) and return the error. `antigravity::server::wake` is not changed.
2. `docs/sessions.md`: updated in place (environment restoration overrides inherited daemon Session markers; unreachable-server wake failure receipt example and retry/recovery behavior).
3. Tests (`rust/loopflow/src/server/wake.rs`):
   - Extend `antigravity_server_wakes_a_yielded_turn_with_timers_and_releases_refused_input`: after an inactive-daemon wake, `start_failure` is `Some("Antigravity server unavailable")`, steers stay unread and unclaimed, `SteerDeliveryContext::Server(None)` reads `could not start for the steer (Antigravity server unavailable)`, and the next successful wake clears `start_failure`.
   - Direct `agy --server` chat (`chat = true`) with the daemon inactive: receipt reads the failure instead of `is set to wake in its terminal`.

## Edited docs

- `docs/sessions.md`

## Deferred findings

- **f1 — restart the daemon on wake? (challenged constraint, note)** The earlier rationale for not restarting was "respect an explicit `agy server stop`", but `docs/sessions.md` already says "Stopping the daemon does not opt out. The next interactive Antigravity launch tries to start it again", and `attach()` runs `agy server start` on every launch. The constraint stays for a different reason: nobody has observed what an open `agy --server` TUI does when its daemon stops and a new one starts. If the TUI does not reattach, a wake client would deliver the steer into a conversation the open terminal no longer shows. Needs one manual observation (`agy --server`, `agy server stop`, `agy server start`, type a turn) before it can be decided. Separate outcome; small once observed.
- **f2 — raw `agy --server` conversations in a poisoned daemon (separate outcome).** A conversation `lf` did not launch matches no registry row, so its `lf` tool calls still run as the Session that started the daemon. Telling it from a standalone `lf`-launched `agy` (legitimate caller, also unmatched) needs a second lookup: does the caller's agent process own this root conversation? That adds a query and a `/new`-`/fork` timing question for a setup nobody has reported. Cost: roughly half a day with tests.
- **f3 — one owner for wake failures (note).** `wake_idle` logs every failed wake but only held terminals and, after this Task, `agy --server` record it. Recording in `wake_idle` for every reach would make "failed wake -> receipt" one rule, but changes Claude/OpenCode/Pi/Codex receipts and needs each harness's clearing path checked. Separate outcome.
- **f4 — receipt wording (note).** `could not start for the steer (…)` describes an open, idle conversation that could not be *woken*. The sentence is shared with stopped-Session starts and lives once in Rust; a distinct `WakeFailed` sentence is a wire-visible wording change for another Task.
