# LOO-1246: Steers reach a Claude Session after its native conversation changes

## Outcome & demo

When an open Claude Session's native conversation ID changes without a `SessionStart` select (for example after compaction, `/resume`, `/fork`, or a transiently failed `SessionStart`), subsequent turn boundaries (`PostToolUse`, `PostToolUseFailure`, `UserPromptSubmit`, `Stop`) from the Session's live `AgentProcess` follow the new conversation instead of failing permanently with `invalid control authority: Context callback names native conversation <A>; this Session selects <B>`. Mid-turn steers, turn-end activity (`yielded = 1`), idle wakes (`open_inbox`), and resume (`session_inputs.provider_thread`) all keep working on the new conversation.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib sqlite::steers::tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib store::steer_lifecycle_tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::boundary::tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib lf::commands::context::tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test session_steers < /dev/null
```
Proves end-to-end that an `lf`-launched Claude Session whose native `session_id` changes without a `SessionStart` select receives a queued steer at its next turn boundary (`PostToolUse` and `UserPromptSubmit`), updates `agent_sessions.provider_thread` and `session_inputs.provider_thread`, records `Stop` idle state, and still rejects subagent callbacks (`agent_id`), `Activate` foreign threads, replaced `AgentProcess` capabilities, and stale idle wakes for the old thread.

## Root cause

In `rust/loopflow-storage/src/sqlite/steers.rs::with_provider_context`, after already proving the callback holds the secret capability of the Session's current live `AgentProcess` (`steer_adapters` joined with `agent_sessions` where `s.agent_process_id = a.agent_process_id AND s.agent_ended_at IS NULL`), the boundary match only allows `NativeBoundary::Select` to move an existing `Some(current)` selection. Every `Turn`, `SavedTurn`, and `Activate` callback naming a different `thread` returns `InvalidAuthority`.

In addition, `rust/loopflow/src/lf/commands/context.rs::read_news` mapped every event other than `SessionStart` and `UserPromptSubmit` — including Claude's `PostToolUse` and `PostToolUseFailure` — to `NativeBoundary::Activate`, whereas `rust/loopflow/src/server/boundary.rs` mapped only `OpenCodeMessagesTransform | PiContext` to `Activate` and everything else to `Turn`.

As a result, once Claude's `session_id` changed without `SessionStart` updating `agent_sessions.provider_thread`:
- `PostToolUse` / `PostToolUseFailure` failed in `read_news` (`Activate` -> `InvalidAuthority`), logging `steers unread at this boundary; the next one asks again` on every tool call.
- `UserPromptSubmit` failed in both `server/boundary.rs` (`record_native_turn` -> `SavedTurn`) and `read_news` (`SavedTurn`).
- `Stop` failed in `server/boundary.rs` (`record_native_turn` -> `SavedTurn`), leaving `session_activity.yielded = 0`, skipping `After::TurnEnd`, and leaving `agent_sessions.provider_thread` stale so Claude's `open_inbox` (`record["sessionId"] == Some(thread)`) dropped idle wakes too.
- `session_inputs.provider_thread` stayed pinned to the old thread, so reconnect/resume reopened the pre-change conversation.

## Noun inventory

| Noun | Disposition | Distinct behavior / reason |
|---|---|---|
| `SteerAdapter` | survives | Launch-minted `(session, agent_process_id, capability)` proving a callback comes from the Session's current live `AgentProcess`. |
| `agent_sessions.provider_thread` | survives | Single live record of which native conversation the Session currently selects. |
| `session_inputs.provider_thread` | survives | Saved resume target for the current input; updated only when history is confirmed (`SavedTurn`, `Select { source: "resume" \| "fork" }`). |
| `ProviderTransition` | survives | Recorded lineage in `agent_sessions.transition` and `history.session_history` whenever the live process moves to another native thread. |
| `NativeBoundary::Select { source }` | survives | Explicit provider start (`SessionStart`); carries `source` (`startup`, `resume`, `clear`, `compact`, `fork`) for transition kind (`Forked`), startup baselining, and keeping empty `startup`/`clear` off `session_inputs.provider_thread`. |
| `NativeBoundary::Activate { source }` | survives | Callbacks that may fire for subagents (`OpenCodeMessagesTransform`, `PiContext`, `PiSteer`, unpersisted `pi_session_start`); only fills a missing (`None`) selection and refuses overwriting `Some(current)`. |
| `NativeBoundary::Turn` | survives (reshaped) | Subagent-filtered turn/tool callback (`PostToolUse`, `PostToolUseFailure`, `PreToolUse`); keeps the read-only fast path when already selected and now selects a new or missing thread (`source: "observed"`) without touching `session_inputs.provider_thread`. |
| `NativeBoundary::SavedTurn` | survives (reshaped) | Subagent-filtered turn start/end (`UserPromptSubmit`, `Stop`, persisted Pi event); selects a new or missing thread (`source: "observed"`) and publishes `session_inputs.provider_thread` (preserving `account_id`). |
| `"this Session selects none yet"` refusal arm | deleted | Redundant once `Turn` and `SavedTurn` from the owned live process select a missing or changed thread. |
| `with_provider_context` wrapper in `claim_work_session_wake` | collapsed | Collapses into direct `store.claim_wake_steers(adapter, Some(thread), false)`, matching `claim_chat_wake`. A wake is server-initiated from a previously read `provider_thread`, so it must verify `s.provider_thread = ?4` and never overwrite a newer selection. |

**Migration-only pieces:** None. No SQLite schema changes, no migrations, no wire DTO changes.

## Source of truth & affected surfaces

**Canonical records:**
- `agent_sessions.provider_thread` (live selection) and `steer_adapters` (live process authority).
- `session_inputs.provider_thread` (saved resume reference).
- `agent_sessions.transition` / `history.session_history` (`provider_transition`).

**Planned edits:**
1. `rust/loopflow-storage/src/sqlite/steers.rs`: simplify the `match (boundary, selected.as_deref())` in `with_provider_context` to three arms:
   - `(_, Some(current)) if current == thread => {}`
   - `(NativeBoundary::Activate { .. }, Some(current)) => Err(InvalidAuthority(...))`
   - `_ => UPDATE agent_sessions SET provider_thread=?2 WHERE id=?1`
   Update the doc comment on `with_provider_context`.
2. `rust/loopflow-storage/src/steer.rs`: update the `NativeBoundary` doc comment to reflect that `Turn` and `SavedTurn` from the owned live process follow a new conversation while `Activate` remains fill-when-empty.
3. `rust/loopflow-execution/src/steer.rs`: remove the `with_provider_context(..., NativeBoundary::Turn, ...)` wrapper from `claim_work_session_wake`, calling `store.claim_wake_steers(adapter, Some(thread), false)` directly (matching `claim_chat_wake`). Otherwise a stale idle wake racing a conversation change would revert `agent_sessions.provider_thread` back to the old thread.
4. `rust/loopflow/src/lf/commands/context.rs`: in `read_news`, align the `event` -> `NativeBoundary` match with `server/boundary.rs`:
   - `"UserPromptSubmit"` -> `NativeBoundary::SavedTurn`
   - `"SessionStart"` -> `NativeBoundary::Select { source }`
   - `"OpenCodeMessagesTransform" | "PiContext" | "PiSteer"` -> `NativeBoundary::Activate { source: event }`
   - `_` (`PostToolUse`, `PostToolUseFailure`, etc.) -> `NativeBoundary::Turn`
   Keep `PostToolUse` on `Turn` (not `SavedTurn`) so routine tool hooks stay on the read-only fast path without requiring `session_inputs.provider_thread` to be populated first (verified by `a_boundary_with_nothing_to_settle_does_not_wait_for_another_sessions_write`).
5. `docs/dev/reference.md`: update the `Steer` row's sentence on native conversation selection to match the new rule.

**Cross-harness & launch-mode trace:**

| Harness | Subagent filter | Hook / callback path | Chat vs WorkSession vs Worker vs Batch | Behavior on native conversation change |
|---|---|---|---|---|
| **Claude** | `Launcher::hook_callback` drops non-null `agent_id` before server/store | `lf __context-block` (`SessionStart`, `UserPromptSubmit`, `PostToolUse`, `PostToolUseFailure`, `Stop`) | Managed (`Chat`, `WorkSession`, `Worker`) report via `LF_PROVIDER_CONTEXT` -> `session.boundary` then `read_news`; `Batch` reads directly via `LF_BARE_STEER` (`unrecorded = true`). `Chat` wakes via `claim_chat_wake`; `WorkSession` via `claim_work_session_wake`; both use Claude's `open_inbox` (`sessions/<pid>.json` `sessionId`). | Now follows immediately on `PostToolUse`/`PostToolUseFailure` (`Turn`) and `UserPromptSubmit`/`Stop` (`SavedTurn`), updating `provider_thread`, `session_inputs.provider_thread`, `yielded`, and Claude inbox matching. |
| **Codex** | `Launcher::hook_callback` drops non-null `agent_id` | Same `hook_settings` (`SessionStart`, `UserPromptSubmit`, `PostToolUse`, `Stop`) | Same `LF_PROVIDER_CONTEXT` vs `LF_BARE_STEER` split; wakes via Codex app-server endpoint (`claim_chat_wake` / `claim_work_session_wake`). | Same improvement as Claude when a Codex conversation switches without `SessionStart`. |
| **Antigravity (`agy`)** | `antigravity::hook_callback` drops empty `lastUserInput` | `lf __context-block --harness agy` (`PreInvocation` -> `SessionStart`/`UserPromptSubmit`/`PostToolUse`, `Stop`) | Uses `thread_file` (`follow_thread`) to emit `SessionStart` on conversation change; `Chat` wakes via `AntigravityChat` socket, `WorkSession` via `AntigravityServer`/terminal. | Already emits `SessionStart` on `PreInvocation`; now also recovers if `Stop` or a post-change tool hook arrives while `thread_file` is absent/stale. |
| **OpenCode** | Plugin filters `input.sessionID !== owner` in JS + `NativeBoundary::Activate` in store | `context_opencode.js` -> `server.boundary` (`OpenCodeMessagesTransform`, `UserPromptSubmit`, `Stop`) + `ownNews` (`OpenCodeMessagesTransform`) | `Chat` & `WorkSession` listen on `wake` socket; `Worker` reports unnamed `Stop`; `Batch` skips server. | Unchanged: `OpenCodeMessagesTransform` stays `Activate`, preserving defense-in-depth against subagent transforms. |
| **Pi** | `PiContext`, `PiSteer`, unpersisted `session_start` stay `Activate` | `context_pi.mjs` -> `server.boundary` (`event` -> `pi::observe_native`, `PiContext`) + `ownNews` (`PiSteer`) | `Chat` & `WorkSession` listen on `wake` socket; `Batch` skips server. | Unpersisted `session_start` stays `Activate`; persisted turn events (`SavedTurn`) can follow a moved file. Full Pi `/new` switching remains out of scope for this Task. |

**Passed-over alternatives:**
- *Making `PostToolUse` use `SavedTurn`*: breaks the read-only fast path when `session_inputs.provider_thread` is still unset (taking a write lock on routine tool hooks) and adds an extra `resume_input` lookup on every changed-thread tool hook, while `UserPromptSubmit` and `Stop` already publish `session_inputs.provider_thread`.
- *Only adding more `SessionStart` matchers in `context_block.rs`*: still leaves a Session permanently broken whenever Claude changes `session_id` without firing `SessionStart` or when `SessionStart` hits a transient failure.
- *Dropping `Activate` completely*: weakens OpenCode/Pi defense-in-depth where request callbacks can theoretically arrive from subagents without `agent_id`.

**Absent / error states:**
- Replaced/ended `AgentProcess` or invalid `capability` -> `StoreError::InvalidAuthority("Context adapter no longer owns this provider")`.
- Empty `thread` -> `StoreError::InvalidAuthority("Context callback names no native conversation")`.
- `Activate` with `Some(current) != thread` -> `StoreError::InvalidAuthority("Context callback names native conversation {thread}; this Session selects {current}")`.
- Stale wake (`claim_work_session_wake` / `claim_chat_wake`) targeting an old `thread` -> `StoreError::InvalidAuthority("Context adapter no longer owns this provider conversation")`, leaving the newer `provider_thread` untouched.
- Subagent hook (`agent_id` on Claude/Codex, empty `lastUserInput` on Antigravity) -> `hook_callback` returns `None`, printing nothing and touching neither server nor store.

## Boundaries & security

- **Authority boundary:** Only a caller holding the live `AgentProcess`'s secret `steer_adapters.capability` (with `agent_ended_at IS NULL` and `s.agent_process_id = a.agent_process_id`) can move `provider_thread`.
- **Latency & lock contention:** Routine same-thread `Turn` and `SavedTurn` callbacks stay on the read-only fast path with zero write locks. Only an actual transition enters `TransactionBehavior::Immediate` under `lock_session_dispatch`.
- **Security and privacy:** No changes to auth, secrets, outbound data, credential forwarding, mobile/Tailscale server auth, or release publishing; `lf security-review` is not required.

## What goes

- Deleted error branch in `rust/loopflow-storage/src/sqlite/steers.rs`: `(NativeBoundary::Turn | NativeBoundary::SavedTurn, None) => Err("...this Session selects none yet")`.
- Deleted wrapper in `rust/loopflow-execution/src/steer.rs`: `store.with_provider_context(...)` around `claim_wake_steers` in `claim_work_session_wake`.
- Retired / replaced obsolete assertions that expected a live-process `Turn`/`SavedTurn` callback without `agent_id` naming another thread to fail:
  - `rust/loopflow-storage/src/sqlite/steers_tests.rs`: replace the `Turn` refusal assertion in `a_cleared_conversation_becomes_the_selection_and_receives_steers` with dedicated tests proving `Turn` and `SavedTurn` follow a new conversation (updating `provider_thread`, `ProviderTransition`, and on `SavedTurn` `session_inputs.provider_thread`) while `Activate` still refuses (`activation_never_moves_an_existing_selection` stays intact).
  - `rust/loopflow-execution/src/store/steer_lifecycle_tests.rs`: remove the `record_native_turn(&adapter, "child", true, Some(0)).is_err()` check inside `silent_native_turns_hold_the_terminal_until_their_agent_is_replaced` (keep the replaced-agent refusal checks intact).
  - `rust/loopflow/src/server/boundary.rs`: replace `a_foreign_conversation_is_refused` with tests proving `PostToolUse`/`UserPromptSubmit`/`Stop` follow a changed native thread while `OpenCodeMessagesTransform` (`Activate`) still refuses a foreign thread.
  - `rust/loopflow/tests/session_steers.rs`: in `public_context_capability_rejects_children_and_replacement`, keep the `agent_id` subagent refusal and replaced-agent refusal intact; replace the `child-native` refusal block with a test proving a Claude Session whose native ID changes without `SessionStart` still receives a steer at its next turn boundary (`PostToolUse` and `UserPromptSubmit`), plus a test proving a stale `claim_work_session_wake` for the old thread fails and never reverts `provider_thread`.
- **Exclusions:** No SQLite migrations, no `swift/` changes, no Pi `/new` `Activate` changes, no changes to `context_block.rs` hook matchers.

## Passes

**Pass 1 (complete, shippable change):**
1. Update `with_provider_context` in `rust/loopflow-storage/src/sqlite/steers.rs` and doc comment in `rust/loopflow-storage/src/steer.rs`.
2. Simplify `claim_work_session_wake` in `rust/loopflow-execution/src/steer.rs` to call `store.claim_wake_steers` directly.
3. Align `read_news` boundary classification in `rust/loopflow/src/lf/commands/context.rs` so `PostToolUse` / `PostToolUseFailure` use `NativeBoundary::Turn` and only `OpenCodeMessagesTransform | PiContext | PiSteer` use `NativeBoundary::Activate`.
4. Update `docs/dev/reference.md` Steer row.
5. Update obsolete test assertions and add tests for:
   - `Turn` and `SavedTurn` moving `provider_thread` (and `SavedTurn` updating `session_inputs.provider_thread`) with `ProviderTransition` recorded.
   - `PostToolUse`, `UserPromptSubmit`, and `Stop` in `context.rs` / `server/boundary.rs` following a changed native conversation ID and delivering steers.
   - Stale `claim_work_session_wake` refusing the old thread without reverting `provider_thread`.
   - End-to-end Claude Session steer delivery after native ID changes without `SessionStart` (while `agent_id` subagent callbacks and replaced `AgentProcess` adapters stay refused).
6. Run the headless acceptance check suites above plus `cargo fmt --check`.
