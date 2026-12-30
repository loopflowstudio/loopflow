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
- `session_inputs.provider_thread` = the **saved** thread this input continues or created. Two writers only: the provider persisted a conversation during this input (turn boundary, headless `system/init`, exit-time file check — never pre-spawn, never an empty `SessionStart` / `session_start`), or admission carried forward the saved thread this input resumes. Drives `has_provider_history` from SQLite alone.
- `agent_sessions.provider_thread` = the **selected** thread: what the attached process speaks in. Meaningful only while that process lives. Nothing resumes from it.

**Three rules, one owner each (concept review, replaces exit reconciliation and the `session_thread` fallback):**
1. **One resolver.** `transcript::saved_thread(session)` reads the current input's `session_inputs.provider_thread` and drops it when `thread_lost`. No fallback to `agent_sessions.provider_thread`. Every resuming reader — interactive and headless — calls it.
2. **Admission sets the selection and carries the saved thread forward.** The transaction that admits a launch writes `agent_sessions.provider_thread = <resolved saved thread or NULL>`, as `ResumeTransfer::replace_agent(resume_thread, …)` already does for a replaced agent. When a headless turn appends an input, the same transaction writes that thread onto the new `session_inputs` row. A turn that fails before `system/init` therefore still leaves the conversation resumable from SQLite: `has_provider_history` stays true and the next turn resolves the same thread with no second column consulted.
3. **Exit records a fact, never repairs one.** At exit, write `session_inputs.provider_thread` iff the transcript exists and the column is unset (bare or hookless launches). Exit does not touch `agent_sessions.provider_thread`: a `SIGKILL` of `lf` skips exit code, so a stale selection must already be harmless, and rule 2 makes it so.

Why not reconcile at exit: Pi's `session_start` already arrives as `NativeBoundary::Activate`, which rejects a thread that differs from a non-NULL selection (`steers.rs`, "this Session selects …"). After a failed launch the selection names a phantom path; a fresh launch reports a new path and is refused unless the selection was cleared first. Only admission runs on every path that leads there.

## Cross-harness & launch-mode trace

| Harness | Thread naming (Chat / WorkSession) | Pre-change bug | New write rule (Chat, WorkSession, Batch/Worker) | Lost-transcript recovery (`thread_lost`) |
|---|---|---|---|---|
| **Claude** | `Assigned` / `Assigned` | `native_session.rs` writes `session_inputs.provider_thread` before `spawn()`; `SessionStart { source: "startup" \| "clear" }` writes both `agent_sessions.provider_thread` and `session_inputs.provider_thread` before any turn or `.jsonl`. | Do not write before `spawn()`. `SessionStart` (`startup`/`clear`) sets live `agent_sessions.provider_thread` only. First turn (`UserPromptSubmit`/`Stop` via `NativeBoundary::Turn`, or `SessionStart` with `resume`/`fork`) writes `session_inputs.provider_thread`. At exit (`run_provider`/`settle_exit`), if still unset (bare/hookless or recording gap), write iff `.jsonl` exists on disk; otherwise leave both columns alone (the next admission resets the selection). Headless `Driver` already writes only on `system/init`. | `true` when `.jsonl` is missing — recovers on both interactive and headless (`lf -b steer`), including pre-fix DBs and 30-day expiry. |
| **Codex** | `Reported` / `Reported` | `open_native` starts `app-server`, runs `thread/start` + `thread/name/set` (which persists the rollout immediately, needed by `bare_codex_records_and_resumes_an_empty_chat_without_hooks`). Pre-fix failures were rare, but a deleted rollout caused `codex.rs:639` (`saved_thread` mismatch) and `agent/mod.rs` to fail headless turns. Also `/new` in TUI (`SessionStart { source: "startup" }`) wrote `session_inputs.provider_thread` before any turn. | Keep pre-spawn `write_provider_session` **only** when `client.remote.is_some()` (Codex `open_native` already created & named the thread). `/new` in TUI updates `session_inputs.provider_thread` on its first turn (or at exit if rollout exists). On a fresh start, admission writing `NULL` to the selection avoids `codex.rs:639` and `runtime.rs:341` rejections. | `true` when rollout `.jsonl` is missing — recovers on both interactive and headless. |
| **OpenCode** | `Assigned` / `Assigned` | `native_session.rs` writes `session_inputs.provider_thread` before `spawn()`; `OpenCode::locate_transcript` checks only `opencode.db` existence, not whether `session_v2` has the row. Failed launch leaves `has_provider_history = true` and breaks `-a <other>` (`conversation_log`). | Do not write before `spawn()`. `OpenCodeMessagesTransform` (`Activate`) sets live `agent_sessions.provider_thread` only. `UserPromptSubmit` (`Turn`) writes `session_inputs.provider_thread`. At exit, write iff `opencode.db` has a `session_v2` row for `ses_…`; otherwise write nothing. `OpenCode::locate_transcript` verifies the `session_v2` row exists. | `false` for same-provider (`--session` creates if absent); cross-provider treats missing/0-turn `session_v2` as unsaved history (falls back to `session.request`). |
| **Pi** | `Assigned` (Chat) / `Reported` (WorkSession) | Bare Pi writes `session_inputs.provider_thread` before `spawn()` (causing headless `lf -b steer` to fail in `validate_resume` with `"Pi conversation file is missing"`). Managed Pi writes `write_provider_session` on `session_start` before `.jsonl` is persisted on disk (whereas headless `Driver` already gates on `persisted(path)`). | Bare Pi: do not write before `spawn()`; write at exit iff `find_conversation_file` finds a file on disk. Managed Pi (`observe_native`): delete eager `if startup { write_provider_session }`; use `Activate` while `!persisted(&thread)` and `Turn` once `persisted(&thread)` is true, matching headless `Driver`. The next launch's admission clears the phantom selection, so its `Activate` is accepted. | `false` (preserved!): a **saved** Pi conversation whose file was later deleted still fails explicitly in `validate_resume` per the Pi 1.3.0 protocol invariant. |
| **Antigravity (`agy`)** | `Reported` / `Reported` | Already reports only on first prompt (`PreInvocation` with non-empty `lastUserInput`, or headless stream). | Unchanged: `boundary.rs` `opening = true` calls `record_native_turn` (`NativeBoundary::Turn`), writing `session_inputs.provider_thread`; bare server-down `agy` writes `reported_thread_path` on first prompt and records at exit via `record_reported_thread`. | `false` (no phantom thread is ever written before first prompt). |

## Noun inventory

| Noun | Disposition | Justification against sketch |
|---|---|---|
| `session_inputs.provider_thread` | **survives** | Canonical saved, resumable thread per input; drives `has_provider_history` in SQLite without per-Session filesystem probes. |
| `agent_sessions.provider_thread` | **survives (narrowed)** | The selection of the attached process: wakes (`wake.rs`), turn hooks (`with_provider_context`), live model switch (`switch_live`), Codex close validation (`session_threads`). Set at admission to the resolved saved thread or NULL; no reader resumes from it after exit. |
| `ops/session.rs::saved_thread` | **collapsed** → `transcript::saved_thread` | Single canonical saved-thread resolver shared by interactive (`prepare_input`, `create_thread`, `fork`) and headless (`resolve_session_config`, `run::resume`). Reads `session_inputs` only. |
| `LfProcessRuntime::conversation_resume_token` + its two call sites in `run_admitted_agent` | **deleted if the trace holds** | It reads the selection as a resume reference — the fallback that made clearing `resume_token` alone change nothing. With carry-forward, the input already names the thread. Before deleting, trace each caller of `run_admitted_agent` that sets a runtime but no `resume_token` (Graph steps continuing a worker); any that exists moves to `saved_thread`. If one cannot, it stays and validates with `thread_lost`. |
| `reconcile_session_thread` (planned, never built) | **dropped** | Exit-time repair of the selection. Admission owns it (rule 2). |
| `native_session.rs` pre-spawn `write_provider_session` for `Assigned` threads | **deleted** | Was the root source of phantom threads; replaced by turn-boundary writes plus an exit-time write when a transcript actually exists. |
| `pi.rs::observe_native` `if startup { write_provider_session }` | **deleted** | Wrote unpersisted Pi session paths on `session_start`; collapsed into `with_provider_context` (`Turn` only when `persisted(&thread)`). |
| `NativeBoundary::Select` unconditional `session_inputs` write (`steers.rs`) | **collapsed** | `Select { source: "startup" \| "clear" }` updates live `agent_sessions.provider_thread` only; `NativeBoundary::Turn` and `Select { source: "resume" \| "fork" }` update `session_inputs.provider_thread` (keeping `provider_account` and the read-only fast path). |
| `LfProcessRuntime::continue_with_context` thread retention | **survives (narrowed)** | Takes `resume_thread: Option<&AgentSessionId>` (not a `clear_thread` flag — one value says both what resumes and what clears) and passes it to `claim_input`, which writes it to the selection and to the new input row. `codex.rs:639` and `runtime.rs:341` then compare against the thread the launch actually resumes. |
| `ExitSettlement` | **survives (unchanged shape)** | No new field needed: `ThreadName::Assigned` thread IDs are deterministically derived from `session.artifact_key` via `harness.thread_name(assigned_thread)`. |

No schema migrations, new tables, new columns, or new wire DTOs.

## Source of truth & affected surfaces

- **Canonical saved history:** `session_inputs.provider_thread` (read via `store.input_provider_session(key)`), validated through `crate::transcript::saved_thread` (which checks `transcript::thread_lost` for Claude/Codex). A failed Turn 2 after a saved Turn 1 keeps Turn 1's thread because admission carried it onto Turn 2's input, not because a reader falls back to another column.
- **Consumers updated / verified:**
  - `rust/loopflow-execution/src/transcript/mod.rs` — `pub fn saved_thread` + `pub(crate) fn thread_persisted` (using `thread_lost` for Claude/Codex and `locate_transcript` for Pi/OpenCode/Antigravity).
  - `rust/loopflow-harness/src/transcript/opencode.rs` + `rust/loopflow-execution/src/harness/opencode.rs` — `has_session` query in `OpenCode::locate_transcript`.
  - `rust/loopflow-storage/src/sqlite/steers.rs` — `with_provider_context` writes `session_inputs.provider_thread` on `NativeBoundary::Turn` and `Select { source: "resume" | "fork" }` (not `"startup"`/`"clear"`), extending the read-only fast path to check `c.provider_thread IS ?4`.
  - `rust/loopflow-storage/src/sqlite/processes.rs` & `sessions.rs` — `claim_input` / `claim_session_input_in` take `resume_thread` and write it to `agent_sessions.provider_thread` and the appended `session_inputs` row in the admitting transaction. The interactive admission that reuses an input (`attach_session`, `prepare_agent_process`) sets the selection the same way; `replace_input_in`'s `CASE WHEN provider IS ?5 THEN provider_thread END` stays for its other callers (`append_input`, `replace_session_input`) and is overwritten by admission where a launch follows.
  - `rust/loopflow-execution/src/harness/native_session.rs` & `harness/exit.rs` — remove pre-spawn `write_provider_session` for non-remote (`Assigned`) launches; add a shared exit-time `record_saved_thread` (write `session_inputs.provider_thread` iff the transcript exists and the column is unset) in both `run_provider` and `settle_exit`/`settle_idle_exit`.
  - `rust/loopflow-execution/src/harness/pi.rs` — remove `if startup { write_provider_session }` in `observe_native`; gate `NativeBoundary::Turn` on `persisted(&thread)`.
  - `rust/loopflow/src/lf/commands/context.rs` — in `read_news` (server-stopped bare launches), use `NativeBoundary::Turn` for `UserPromptSubmit` so bare server-down Claude chats record `session_inputs.provider_thread` on first prompt.
  - `rust/loopflow-execution/src/agent/session.rs` (`resolve_session_config`) — resolve `resume_token` through `transcript::saved_thread`.
  - `rust/loopflow-execution/src/agent/mod.rs` & `process/runtime.rs` — `continue_with_context` passes `resume_thread` to admission; `conversation_resume_token` and its two fallbacks in `run_admitted_agent` go once the caller trace in the noun inventory holds.
  - `rust/loopflow/src/lf/commands/run.rs` (`resume`) — check `transcript::saved_thread` before calling `conversation_log::continuation`; when no saved thread exists (or cross-provider transcript has 0 turns), prepend `session.request` (if non-empty) before `message` instead of calling `conversation_log::continuation`.
  - `rust/loopflow-execution/src/ops/session.rs` (`prepare_input`, `create_thread`, `fork`) & `ops/session/conversation_log.rs` — collapse local `saved_thread` into `transcript::saved_thread`; `fork` seeds from `source.request` when no saved thread exists; `conversation_log::turns` error distinguishes running vs stopped sessions (never tells a caller to "Keep this conversation open" for a stopped session).
- **Absent / error states:**
  - `session_inputs.provider_thread == NULL`: no saved provider history -> `has_provider_history = false` -> `"Start conversation"` (if `prepared` marker exists) or `"Try again"` (if consumed), and both interactive and headless launches start fresh.
  - `session_inputs.provider_thread == Some(T)` with `thread_lost == true` (pre-fix DB or expired Claude/Codex transcript): `saved_thread` emits the start-again diagnostic and returns `None`; the next launch's admission writes `NULL` to the selection and starts fresh. `lf session list` still reads `Open here` for such a row until it is opened once — accepted, since listing does no filesystem probes.
  - `session_inputs.provider_thread == Some(T)` for Pi with missing file: `thread_lost == false`, so `validate_resume` fails explicitly (`"Pi conversation file is missing"`).
  - Failed store/FS error during exit recording: logged as warning (best-effort recording invariant — never fails or alters the provider's exit).

## Boundaries & security

- **Latency / scale:** Zero filesystem probes during `lf session list` or Desktop inventory reads (pure SQLite via `has_provider_history`). Hot-path `with_provider_context(Turn)` stays read-only after turn 1 (one extra `JOIN session_inputs` equality check in the existing query). Exit recording runs once per process exit, best-effort, never blocking or failing exit.
- **Recovery / concurrency:** Exit never writes the selection, so a late exit from a replaced process cannot clobber a takeover's thread. `continue_with_context` runs under `lock_session_process` and `begin_session_transfer`, so setting the selection is atomic with creating the input. Exit recording writes only an unset `session_inputs.provider_thread` of its own input.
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
   - Admission takes `resume_thread`: sets the selection and carries the thread onto an appended input (`continue_with_context` → `claim_input`; interactive `attach_session` / `prepare_agent_process`). Update `conversation_log::turns` error wording for stopped sessions.
   - Update the 3 pre-LOO-984 fixture tests and run focused `loopflow-execution` + `session_cli_tests` + `session_launch_contract`.

2. **Pass 2 — Stop recording unsaved threads (writers & exit recording across all 5 harnesses).**
   - Update `steers.rs::with_provider_context` (only write `session_inputs.provider_thread` on `Turn` and `Select { source: "resume" | "fork" }`) and `lf/commands/context.rs::read_news` (`UserPromptSubmit` -> `Turn`).
   - Remove pre-spawn `write_provider_session` for non-remote launches in `native_session.rs` and eager `session_start` write in `pi.rs::observe_native`.
   - Add shared `record_saved_thread` on exit in `native_session.rs::run_provider` and `harness/exit.rs::settle_exit` / `settle_idle_exit` (writes `session_inputs.provider_thread` iff a transcript exists on disk and the column is unset; never writes the selection).
   - Run `steers_tests`, `launch_matrix`, `pi_tests`, `session_lifecycle_tests`, `session_launch_contract`, and `transport_tests`.

3. **Pass 3 — End-to-end acceptance proofs & verification.**
   - Add integration tests covering:
     - 3 failed interactive Claude launches (including one that fires `SessionStart` before exiting) -> `has_provider_history == false`, action label `"Try again"` -> `lf -b steer <id> <text>` starts fresh without `--resume`, then follow-up `lf -b steer` resumes the saved thread.
     - Cross-provider `lf -b -a codex steer <id> <text>` on never-saved Claude conversation -> succeeds without `conversation_log` error, carries `session.request` + message.
     - Pre-fix DB row with recorded-but-missing Claude/Codex thread -> both same-provider and cross-provider `lf -b steer` recover cleanly.
     - Failed headless Turn 2 after saved Turn 1 -> Turn 2's `session_inputs.provider_thread` is Turn 1's thread, `lf session list` still says `Open here`, and Turn 3 resumes it.
     - Managed Pi: a launch that dies after `session_start` and before a persisted file, then a second launch -> the second `session_start` is accepted (no "this Session selects" refusal), including when the first `lf` was killed and ran no exit code.
     - Pi: never-saved bare & managed Pi launches leave no recorded thread (headless `lf -b steer` starts fresh), while a saved-then-deleted Pi file still fails explicitly in `validate_resume`.
     - OpenCode: failed launch leaves no recorded thread (`has_provider_history == false`).
   - Run `cargo fmt --check` and all targeted suites from `uv run python scripts/test.py --list`.

## Review targets

Set by the plan-stage concept review; each is one checkable behavior.

1. `grep -rn "session_thread(" rust/loopflow-execution/src rust/loopflow/src` shows no caller that turns the result into a resume reference (`resume_token`, `Start::from_thread`). Authority comparisons (`codex.rs:639`, `runtime.rs:341`) and live readers stay.
2. `transcript::saved_thread` contains no read of `agent_sessions.provider_thread`.
3. No exit path executes `UPDATE agent_sessions SET provider_thread`.
4. After a headless turn that fails before `system/init` on a conversation with a saved thread, `session_inputs.provider_thread` of the failed input equals that thread and `has_provider_history` is true.
5. The managed-Pi second-launch test in Pass 3 passes with the first `lf` killed by `SIGKILL`.
6. `continue_with_context` has no boolean thread flag.

## Docs

Updated in place for shipping behavior:
- `docs/sessions.md` — documented saved-thread recording, `Try again` vs `Open here` on unsaved launches, lost-transcript recovery for interactive and headless turns (preserving Pi's deleted-saved-file refusal), and `lf -b steer` (including `-a <harness>`) on saved vs unsaved Sessions.
- `docs/agent-api.md` — documented `lf -b steer SESSION TEXT` (including `-a <harness>`) starting fresh from the original request + message when the provider never saved history.
- `docs/dev/reference.md` — updated `Steer` and `LfSession` architecture rows to reflect that `/clear` and pre-turn starts update the live selected conversation without modifying the saved resume reference until history is persisted.

## Deferred findings

For `ship-review`; none blocks the outcome.

- **Pre-fix rows in `lf session list`.** A row recorded before this change with a thread and no transcript reads `Open here` until opened once. A one-time sweep would probe the filesystem per Session; passed over to keep listing SQLite-only.
- **Failed cross-provider turn, then a plain retry (note, speculative).** `lf -b -a codex steer` on a saved Claude conversation that dies before Codex's `system/init` leaves the Session on `codex` with no saved thread. A following `lf -b steer` carries `session.request` plus the message and not the Claude log, because the provider no longer differs. Fix would be to import whenever the nearest saved input is on another provider; separate outcome, small, only if seen.
- **`UserPromptSubmit` is a promise, not a file.** Claude and OpenCode record the saved thread at the prompt hook, a moment before the transcript exists. `thread_lost` covers Claude and Codex at read time; OpenCode's `--session` creates when absent. Pi is the provider where the gap would refuse, and Pi gates on `persisted`. Left as is.
- **`thread_lost` takes `provider: &str`.** Two providers matched by string beside a `Launcher::locate_transcript` that every harness already implements. Folding "can this harness find its transcript" into the launcher would remove the string match; separate outcome, touches all five launchers.
