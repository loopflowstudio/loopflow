# Open questions & resolved probes — 285706

## Resolved during kickoff

1. **Harness default with no recorded model (`agent_sessions.model`):** Probed `~/.lf/loopflow.db` across the last 30 days. `claude` (117), `codex` (145), and `agy` (14) all record SQL `NULL` (never `""`) when no model is explicitly selected, alongside recorded model IDs (`gpt-6.2-sol`, `gemini-4-neon-high`, `sonnet`, `opus`, `haiku`, `fable`, `claude-opus-5-6`, `gpt-6.3-astra`). `WorkAgent` trims/filters empty strings defensively and formats `label` as the harness display name alone when `model` is `None`.
2. **Live in-process model switch (`SwitchedLive`)** (no longer on this PR's path; interactive Sessions are not the source of `agent`)**:** Verified in `rust/loopflow-execution/src/ops/session/switch.rs:312-322`. `switch_live` calls `store.record_session_agent(...)` immediately after the control socket acknowledges `"switched\n"` (already unit-tested). No write-path bug.
3. **Run-step `session_id` timing vs agent Live:** Verified in `rust/loopflow-execution/src/process/runtime.rs:76-102` and `pre_5c_run_session_history_hygiene.sql:112`. `claim_session_input` inserts into `session_inputs` with `lf_process_id` and fires the `run_step_register_session` trigger in the same transaction, setting `run_steps.session_id` strictly before `owner.record_agent(...)` and `agent_process::spawn` record the OS PID. Every harness in `HarnessKind::ALL` (`claude`, `codex`, `opencode`, `pi`, `agy`) and `native_session.rs` calls `owner.record_agent(...)` before spawn.

## Reversible assumptions taken headless

1. **Only the running step's agent is shown** (concept review, reverses the earlier primary-conversation fallback). `agent` is the live agent of the primary Run's running step, else `null`; waiting, stopped and between-steps rows show none, even with the primary conversation open. Evidence: 0 of 13,006 step Sessions in the last 30 days ran in a primary Session, and four Tasks at review time each held a `claude`/`agy` step beside a `codex` primary. Showing the last step's agent or the conversation's harness on those rows would be a separate named field; deferred.
2. **Model displays as its recorded ID** (`sonnet`, `gpt-6.2-sol`, `gemini-4-neon-high`) rather than a probed catalog label, avoiding per-Machine CLI spawns on state reads. Changing to a cached label later touches only `WorkAgent.label`.
3. **The rule gates on `!step.stop && primary_run.state == Running`.** An unended `run_steps` row left behind on a Stopped/Interrupted Run will not surface an orphaned step agent as if the Run were running.
4. **Tight rows (400 pt):** `machine` holds `.layoutPriority(1)`, the harness label drops whole via `ViewThatFits(in: .horizontal)` before crushing `sentence`, and `sentence` truncates with `…`. Judge final balance in Pass 3's 400 pt screenshots across Dark, Light, and Terracotta.
5. **Version skew:** Older peer Machines omitting `agent` fail to decode until upgraded (`Machines move together`); no `release/unreleased/` note needed since there is no manual upgrade step beyond updating `lf`.

6. **Pass 1 fixtures.** The shared Machine fixture is a waiting checkpoint consumed by Desktop tests. Keep its agent null and use the attendance fixture for the populated running case. The three matches in step4_single_writer_e2e.rs are closure return types, so no literal needs updating.

7. **Desktop layout.** Use ViewThatFits around the entire row label so SwiftUI measures the title and sentence before deciding whether the harness fits. The 400 pt catalog specimen retained the full Machine and dropped the long harness in both densities and all three themes. The installed server still lacks the new key, so the mounted navigation check and captures use WorkFixtureTransport.

8. **Compression.** Read provider and model by Session ID on the existing current-step query. One indexed join replaces collecting and formatting every live agent. Keep the same Work-scoped Session liveness check and verify the Machine query plan.

9. **CI repair.** The merge queue reported the remote export's exit status without its stderr, and the original test passed on macOS. Treat overlapping provider startup as fixture noise: this scratch round trip needs a placed checkout, so park a provider-free Flow before exporting and require the deliberate destination conflict as the first give-back error.
