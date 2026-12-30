# LOO-1008: Headless turns and saved provider threads

## Outcome & demo

A conversation whose provider never saved history — whether launched interactively (missing binary, refused trust dialog, login failure, crash, Ctrl+C before a turn) or never started — records no saved provider thread. As a result:

1. `lf -b steer <id> <text>` (the current CLI for headless turns; replaced `lf -b session resume <id> --message <text>`) starts a fresh provider thread instead of running `--resume <unsaved>` and failing with `No conversation found`.
2. `lf -b -a <other> steer <id> <text>` starts on `<other>` without failing in `conversation_log::turns` with the impossible advice `"Keep this conversation open and retry after <provider> saves its first turn."`
3. When no saved thread exists, the headless turn carries `session.request` (if present and non-empty, never `PRIMARY_MESSAGE`) followed by the steer message — matching interactive `lf resume` and `lf session restart`.
4. `lf session list`, `lf resume --explain`, and Desktop report `has_provider_history = false` (`"Try again"` / `"Start conversation"`, not `"Open here"`), and `lf session send`, `lf session fork`, and `lf resume --prepare -a <other>` do not fail looking for a transcript that never existed.
5. Even on a pre-fix database, after a `SIGKILL` post-`SessionStart`, or after a saved Claude/Codex transcript expires/disappears on disk, headless turns recover cleanly through the same canonical saved-thread check as interactive openers (while Pi's missing-saved-file refusal invariant remains intact).

**Acceptance check (headless):**
Run a new integration test in `rust/loopflow/tests/transport_tests.rs` (plus focused unit tests in `loopflow-execution` and `loopflow-storage`):
1. Launch `lf -a claude resume` three times against a stand-in `claude` that exits 1 before saving any transcript (including once after firing a `SessionStart` hook).
2. Assert `lf session list --json` reports `action.label == "Try again"` (not `"Open here"`), `session_inputs.provider_thread IS NULL`, and `agent_sessions.provider_thread IS NULL`.
3. Run `lf -b steer <id> "say ok"` with a stand-in `claude` that rejects `--resume` for any missing transcript file — assert it launches without `--resume`, succeeds, and saves the new thread so a follow-up `lf -b steer <id> "again"` passes `--resume <new-thread>`.
4. Repeat on a second never-saved Claude conversation with `lf -b -a codex steer <id> "continue"` — assert it succeeds on Codex without calling `conversation_log`, carrying any stored `session.request` before `"continue"`.
5. Repeat against a pre-fix row (`session_inputs.provider_thread` and `agent_sessions.provider_thread` pre-populated with a UUID whose `.jsonl` is absent) — assert both same-provider and `-a codex` `lf -b steer` recover and start fresh rather than passing `--resume <missing>`.

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test transport_tests a_headless_turn_on_an_unsaved_conversation -- --nocapture < /dev/null
```

## Redesign sketch (why this is not a third patch)

Prior fixes patched around pre-spawn thread recording at read time:
- Pre-LOO-984: pre-checks in `run_client` (`which_command` + server check) and `lost_thread` on one open path.
- LOO-984 (`#1991`): deleted those guards and added `saved_thread` (`transcript::thread_lost`) in `ops/session.rs` (`prepare_input`, `create_thread`), leaving `has_provider_history`, `lf -b steer` (`resolve_session_config`, `agent/mod.rs`, `run::resume`), `fork`, `work_move`, and non-Claude/Codex harnesses broken.

Bolting `saved_thread` only onto `resolve_session_config` and `agent/mod.rs` would be a third patch and would leave `has_provider_history` ("Open here" instead of "Try again"), Pi, OpenCode, `fork`, and `work_move` lying.

**Workflows from scratch:**
- **Open interactively (`lf resume`, Desktop pane, `lf -i`, `lf <skill>`)**: a live process needs a thread identifier as soon as it starts so wakes (`lf steer`), turn hooks (`UserPromptSubmit`/`Stop`), live model switches, and Codex close validation work before the first turn completes. That live thread is **not** saved history until a turn or provider persistence actually occurs.
- **Run a headless turn (`lf -b steer <id> <text>`, optionally `-a <other>`)**: reads the conversation's saved thread (if any). Resumes natively when saved on the same provider; imports via `conversation_log` when saved on another provider; starts fresh (carrying `session.request` + message) when unsaved.
- **List / explain / fork / move / rollover (`lf session list`, `lf resume --explain`, `lf session fork`, `lf session send`)**: busiest read is `lf session list`, which reads SQLite only (`has_provider_history`, no per-Session filesystem probes). It must be truthful directly from SQLite.

**Two distinct facts using the two existing columns (zero schema changes):**
- `agent_sessions.provider_thread` = the live process's current thread while running (and after exit, reconciled to the input's saved thread).
- `session_inputs.provider_thread` = the **saved**, resumable thread for that input. Written only once the provider actually persisted a conversation (not pre-spawn, not on empty `SessionStart` / `session_start`). Drives `has_provider_history` truthfully with zero filesystem I/O during listing.

## Cross-harness & launch-mode trace

| Harness | Thread naming (Chat / WorkSession) | Pre-change bug | New write rule (Chat, WorkSession, Batch/Worker) | Lost-transcript recovery (`thread_lost`) |
|---|---|---|---|---|
| **Claude** | `Assigned` / `Assigned` | `native_session.rs` writes `session_inputs.provider_thread` before `spawn()`; `SessionStart { source: "startup" \| "clear" }` writes both `agent_sessions.provider_thread` and `session_inputs.provider_thread` before any turn or `.jsonl`. | Do not write before `spawn()`. `SessionStart` (`startup`/`clear`) sets live `agent_sessions.provider_thread` only. First turn (`UserPromptSubmit`/`Stop` via `NativeBoundary::Turn`, or `SessionStart` with `resume`/`fork`) writes `session_inputs.provider_thread`. At exit (`run_provider`/`settle_exit`), if still unset (bare/hookless or recording gap), write iff `.jsonl` exists on disk; otherwise reconcile `agent_sessions.provider_thread` back to `session_inputs.provider_thread` (`NULL` or prior saved thread). Headless `Driver` already writes only on `system/init`. | `true` when `.jsonl` is missing — recovers on both interactive and headless (`lf -b steer`), including pre-fix DBs and 30-day expiry. |
| **Codex** | `Reported` / `Reported` | `open_native` starts `app-server`, runs `thread/start` + `thread/name/set` (which persists the rollout immediately, needed by `bare_codex_records_and_resumes_an_empty_chat_without_hooks`). Pre-fix failures were rare, but a deleted rollout caused `codex.rs:639` (`saved_thread` mismatch) and `agent/mod.rs` to fail headless turns. Also `/new` in TUI (`SessionStart { source: "startup" }`) wrote `session_inputs.provider_thread` before any turn. | Keep pre-spawn `write_provider_session` **only** when `client.remote.is_some()` (Codex `open_native` already created & named the thread). `/new` in TUI updates `session_inputs.provider_thread` on its first turn (or at exit if rollout exists). On headless fresh start, clearing `agent_sessions.provider_thread` avoids `codex.rs:639` and `runtime.rs:339` rejections. | `true` when rollout `.jsonl` is missing — recovers on both interactive and headless. |
| **OpenCode** | `Assigned` / `Assigned` | `native_session.rs` writes `session_inputs.provider_thread` before `spawn()`; `OpenCode::locate_transcript` checks only `opencode.db` existence, not whether `session_v2` has the row. Failed launch leaves `has_provider_history = true` and breaks `-a <other>` (`conversation_log`). | Do not write before `spawn()`. `OpenCodeMessagesTransform` (`Activate`) sets live `agent_sessions.provider_thread` only. `UserPromptSubmit` (`Turn`) writes `session_inputs.provider_thread`. At exit, write iff `opencode.db` has a `session_v2` row for `ses_…`; otherwise reconcile `agent_sessions.provider_thread`. `OpenCode::locate_transcript` verifies the `session_v2` row exists. | `false` for same-provider (`--session` creates if absent); cross-provider treats missing/0-turn `session_v2` as unsaved history (falls back to `session.request`). |
| **Pi** | `Assigned` (Chat) / `Reported` (WorkSession) | Bare Pi writes `session_inputs.provider_thread` before `spawn()` (causing headless `lf -b steer` to fail in `validate_resume` with `"Pi conversation file is missing"`). Managed Pi writes `write_provider_session` on `session_start` before `.jsonl` is persisted on disk (whereas headless `Driver` already gates on `persisted(path)`). | Bare Pi: do not write before `spawn()`; write at exit iff `find_conversation_file` finds a file on disk. Managed Pi (`observe_native`): delete eager `if startup { write_provider_session }`; use `Activate` while `!persisted(&thread)` and `Turn` once `persisted(&thread)` is true, matching headless `Driver`. Reconcile `agent_sessions.provider_thread` at exit if never persisted. | `false` (preserved!): a **saved** Pi conversation whose file was later deleted still fails explicitly in `validate_resume` per the Pi 1.3.0 protocol invariant. |
| **Antigravity (`agy`)** | `Reported` / `Reported` | Already reports only on first prompt (`PreInvocation` with non-empty `lastUserInput`, or headless stream). | Unchanged: `boundary.rs` `opening = true` calls `record_native_turn` (`NativeBoundary::Turn`), writing `session_inputs.provider_thread`; bare server-down `agy` writes `reported_thread_path` on first prompt and records at exit via `record_reported_thread`. | `false` (no phantom thread is ever written before first prompt). |

## Noun inventory

| Noun | Disposition | Justification against sketch |
|---|---|---|
| `session_inputs.provider_thread` | **survives** | Canonical saved, resumable thread per input; drives `has_provider_history` in SQLite without per-Session filesystem probes. |
| `agent_sessions.provider_thread` | **survives** | Live process's active thread for wakes (`wake.rs`), turn hooks (`with_provider_context`), live model switch (`switch_live`), and Codex close validation (`session_threads`); reconciled to `session_inputs.provider_thread` at exit. |
| `ops/session.rs::saved_thread` | **collapsed** → `transcript::saved_thread` | Single canonical saved-thread resolver shared by interactive (`prepare_input`, `create_thread`, `fork`) and headless (`resolve_session_config`, `run::resume`, `agent/mod.rs`). |
| `native_session.rs` pre-spawn `write_provider_session` for `Assigned` threads | **deleted** | Was the root source of phantom threads; replaced by turn-boundary writes + exit reconciliation when a transcript actually exists. |
| `pi.rs::observe_native` `if startup { write_provider_session }` | **deleted** | Wrote unpersisted Pi session paths on `session_start`; collapsed into `with_provider_context` (`Turn` only when `persisted(&thread)`). |
| `NativeBoundary::Select` unconditional `session_inputs` write (`steers.rs`) | **collapsed** | `Select { source: "startup" \| "clear" }` updates live `agent_sessions.provider_thread` only; `NativeBoundary::Turn` and `Select { source: "resume" \| "fork" }` update `session_inputs.provider_thread` (keeping `provider_account` and the read-only fast path). |
| `LfProcessRuntime::continue_with_context` thread retention | **survives (narrowed)** | Takes `resume_thread: Option<&AgentSessionId>` (or `clear_thread: bool`): clears `agent_sessions.provider_thread = NULL` when starting fresh so `conversation_resume_token()`, `codex.rs:639`, and `runtime.rs:339` never resurrect a lost thread. |
| `ExitSettlement` | **survives (unchanged shape)** | No new field needed: `ThreadName::Assigned` thread IDs are deterministically derived from `session.artifact_key` via `harness.thread_name(assigned_thread)`. |

No schema migrations, new tables, new columns, or new wire DTOs.

## Source of truth & affected surfaces

- **Canonical saved history:** `session_inputs.provider_thread` (read via `store.input_provider_session(key)`), reconciled with `agent_sessions.provider_thread` at exit and validated through `crate::transcript::saved_thread` (which checks `transcript::thread_lost` for Claude/Codex, and falls back to `store.session_thread` only when a prior input saved a real thread and the latest failed headless input has `NULL` — e.g., failed retry Turn 2 after saved Turn 1).
- **Consumers updated / verified:**
  - `rust/loopflow-execution/src/transcript/mod.rs` — `pub fn saved_thread` + `pub(crate) fn thread_persisted` (using `thread_lost` for Claude/Codex and `locate_transcript` for Pi/OpenCode/Antigravity).
  - `rust/loopflow-harness/src/transcript/opencode.rs` + `rust/loopflow-execution/src/harness/opencode.rs` — `has_session` query in `OpenCode::locate_transcript`.
  - `rust/loopflow-storage/src/sqlite/steers.rs` — `with_provider_context` writes `session_inputs.provider_thread` on `NativeBoundary::Turn` and `Select { source: "resume" | "fork" }` (not `"startup"`/`"clear"`), extending the read-only fast path to check `c.provider_thread IS ?4`.
  - `rust/loopflow-storage/src/sqlite/processes.rs` & `sessions.rs` — `reconcile_session_thread` (under ending attachment, restores `agent_sessions.provider_thread` to `saved` when live thread wasn't persisted) and `claim_input` option to clear `agent_sessions.provider_thread` when headless continuation starts fresh.
  - `rust/loopflow-execution/src/harness/native_session.rs` & `harness/exit.rs` — remove pre-spawn `write_provider_session` for non-remote (`Assigned`) launches; add shared `reconcile_saved_thread` on exit in both `run_provider` and `settle_exit`/`settle_idle_exit`.
  - `rust/loopflow-execution/src/harness/pi.rs` — remove `if startup { write_provider_session }` in `observe_native`; gate `NativeBoundary::Turn` on `persisted(&thread)`.
  - `rust/loopflow/src/lf/commands/context.rs` — in `read_news` (server-stopped bare launches), use `NativeBoundary::Turn` for `UserPromptSubmit` so bare server-down Claude chats record `session_inputs.provider_thread` on first prompt.
  - `rust/loopflow-execution/src/agent/session.rs` (`resolve_session_config`) — resolve `resume_token` through `transcript::saved_thread` (with `session_thread` fallback validated by `!thread_lost` so a failed Turn 2 doesn't lose Turn 1's saved thread).
  - `rust/loopflow-execution/src/agent/mod.rs` & `process/runtime.rs` — `conversation_resume_token` validates `!thread_lost`; `continue_with_context` clears `agent_sessions.provider_thread` when starting fresh (`resume_token.is_none()`).
  - `rust/loopflow/src/lf/commands/run.rs` (`resume`) — check `transcript::saved_thread` before calling `conversation_log::continuation`; when no saved thread exists (or cross-provider transcript has 0 turns), prepend `session.request` (if non-empty) before `message` instead of calling `conversation_log::continuation`.
  - `rust/loopflow-execution/src/ops/session.rs` (`prepare_input`, `create_thread`, `fork`) & `ops/session/conversation_log.rs` — collapse local `saved_thread` into `transcript::saved_thread`; `fork` seeds from `source.request` when no saved thread exists; `conversation_log::turns` error distinguishes running vs stopped sessions (never tells a caller to "Keep this conversation open" for a stopped session).
- **Absent / error states:**
  - `session_inputs.provider_thread == NULL`: no saved provider history -> `has_provider_history = false` -> `"Start conversation"` (if `prepared` marker exists) or `"Try again"` (if consumed), and both interactive and headless launches start fresh.
  - `session_inputs.provider_thread == Some(T)` with `thread_lost == true` (pre-fix DB or expired Claude/Codex transcript): `saved_thread` emits the start-again diagnostic and returns `None`; next launch starts fresh and clears stale `agent_sessions.provider_thread`.
  - `session_inputs.provider_thread == Some(T)` for Pi with missing file: `thread_lost == false`, so `validate_resume` fails explicitly (`"Pi conversation file is missing"`).
  - Failed store/FS error during exit reconciliation: logged as warning (best-effort recording invariant — never fails or alters the provider's exit).

## Boundaries & security

- **Latency / scale:** Zero filesystem probes during `lf session list` or Desktop inventory reads (pure SQLite via `has_provider_history`). Hot-path `with_provider_context(Turn)` stays read-only after turn 1 (one extra `JOIN session_inputs` equality check in the existing query). Exit reconciliation runs once per process exit, best-effort, never blocking or failing exit.
- **Recovery / concurrency:** `reconcile_session_thread` checks attachment ownership (`agent_process_id` / `attachment_token`) so a late exit from a replaced process never clobbers a takeover process's `provider_thread`. `continue_with_context` runs under `lock_session_process` and `begin_session_transfer` so clearing `agent_sessions.provider_thread` is atomic with creating the fresh input.
- **Security:** No changes to auth, credentials, secrets, outbound network, or server endpoints. `lf security-review` is not needed.

## What goes

- Pre-spawn `write_provider_session` for `ThreadName::Assigned` launches in `rust/loopflow-execution/src/harness/native_session.rs` (`prepare_held_provider` and `run_provider`).
- Eager `if startup { write_provider_session(...) }` in `rust/loopflow-execution/src/harness/pi.rs` (`observe_native`).
- Private `saved_thread` in `rust/loopflow-execution/src/ops/session.rs` (replaced by `crate::transcript::saved_thread`).
- Obsolete test assumptions:
  - `rust/loopflow-storage/src/sqlite/steers_tests.rs`: update `a_cleared_conversation_is_what_reconnect_resumes_on_the_same_account` and `a_start_names_what_reconnect_resumes_when_the_launch_named_nothing` to verify `Select { source: "startup" | "clear" }` updates `session_thread` only and `NativeBoundary::Turn` (or `Select { source: "resume" | "fork" }`) updates `input_provider_session`.
  - `rust/loopflow-execution/src/ops/session/tests.rs:1857` and `rust/loopflow/tests/session_cli_tests.rs:1173, 1218`: create the fixture transcript file for tests that assert native resume of a saved Claude/Codex thread (matching `tests/support/mod.rs::stopped_claude_conversation`).
- **Exclusions (out of scope):**
  - Cleaning up dead `session_inputs` rows from failed launches (keep each attempt in `lf session history` as LOO-984 decided).
  - Deleting `pi.rs::resume_file_args`'s relative-path fallback (kept for pre-fix DBs and `bare_pi_names_its_thread_and_resumes_it_by_that_id`).
  - Swift UI changes (Desktop already renders `SessionRecord.action.label` from Rust; fixing `has_provider_history` fixes Desktop automatically).

## Passes

Land as one coherent PR in three build/verify passes:

1. **Pass 1 — Canonical `transcript::saved_thread` + headless path + `continue_with_context` (highest risk: proves headless recovery & cross-provider switching work end to end, including pre-fix rows and failed-retry preservation).**
   - Add `transcript::saved_thread` and `OpenCode::locate_transcript` `session_v2` check.
   - Route `agent::session::resolve_session_config`, `agent/mod.rs::conversation_resume_token`, `lf/commands/run.rs::resume`, and `ops/session.rs` (`prepare_input`, `create_thread`, `fork`) through `transcript::saved_thread`.
   - Clear `agent_sessions.provider_thread` in `continue_with_context` when starting fresh (`resume_token.is_none()`), and update `conversation_log::turns` error wording for stopped sessions.
   - Update the 3 pre-LOO-984 fixture tests and run focused `loopflow-execution` + `session_cli_tests` + `session_launch_contract`.

2. **Pass 2 — Stop recording unsaved threads (writers & exit reconciliation across all 5 harnesses).**
   - Update `steers.rs::with_provider_context` (only write `session_inputs.provider_thread` on `Turn` and `Select { source: "resume" | "fork" }`) and `lf/commands/context.rs::read_news` (`UserPromptSubmit` -> `Turn`).
   - Remove pre-spawn `write_provider_session` for non-remote launches in `native_session.rs` and eager `session_start` write in `pi.rs::observe_native`.
   - Add shared `reconcile_saved_thread` on exit in `native_session.rs::run_provider` and `harness/exit.rs::settle_exit` / `settle_idle_exit` (writes `session_inputs.provider_thread` if a transcript exists on disk; otherwise reconciles `agent_sessions.provider_thread` back to `session_inputs.provider_thread` under the ending attachment).
   - Run `steers_tests`, `launch_matrix`, `pi_tests`, `session_lifecycle_tests`, `session_launch_contract`, and `transport_tests`.

3. **Pass 3 — End-to-end acceptance proofs & verification.**
   - Add integration tests covering:
     - 3 failed interactive Claude launches (including one that fires `SessionStart` before exiting) -> `has_provider_history == false`, action label `"Try again"` -> `lf -b steer <id> <text>` starts fresh without `--resume`, then follow-up `lf -b steer` resumes the saved thread.
     - Cross-provider `lf -b -a codex steer <id> <text>` on never-saved Claude conversation -> succeeds without `conversation_log` error, carries `session.request` + message.
     - Pre-fix DB row with recorded-but-missing Claude/Codex thread -> both same-provider and cross-provider `lf -b steer` recover cleanly.
     - Failed headless Turn 2 after saved Turn 1 -> Turn 3 still resumes Turn 1's saved thread.
     - Pi: never-saved bare & managed Pi launches leave no recorded thread (headless `lf -b steer` starts fresh), while a saved-then-deleted Pi file still fails explicitly in `validate_resume`.
     - OpenCode: failed launch leaves no recorded thread (`has_provider_history == false`).
   - Run `cargo fmt --check` and all targeted suites from `uv run python scripts/test.py --list`.
