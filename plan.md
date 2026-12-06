# Plan: Honest Codex Failure Classification, Transient Retries, and Fallback Evidence

## Repro Probe Facts (2026-12-06)

Inspecting local `~/.lf/loopflow.db`, `~/.lf/history.db`, and `~/.codex/sessions/2026/12/06/rollout-*.jsonl` established two distinct facts:

1. **Why the 15:24–15:48 UTC moves happened:** On 2026-12-06 between `12:38:17 UTC` and `15:48:38 UTC`, Codex account `146e1082-75eb-451e-ac4a-566eff9443a3` actually hit `100%` usage and emitted `codexErrorInfo: "usageLimitExceeded"` (`"You’ve hit your usage limit. Visit https://chatgpt.com/settings/usage to purchase more credits or try again at Dec 12th, 2026 5:29 AM."`). Just before `15:52:34 UTC`, the usage window reset to `0%` (reaching `2%` / 98% remaining by `16:24 UTC`). Codex's `~/.codex/logs_2.sqlite` does not log turn-level `usageLimitExceeded` errors at WARN/ERROR, so checking it afterward showed only model-refresh timeouts, dropped connections, and routine `account/rateLimits/updated` events.
2. **Why `lf` obscured what happened — and where `lf` still misclassifies or fails to retry:**
   - **Hidden evidence:** `lf.log` (`agent/mod.rs:817`) logs `recoverable provider failure; retrying failure=provider usage limit delay_ms=0 resumed=false` with no agent name, no raw provider error, and no distinction between retrying the same agent vs falling back. Graph stderr (`agent/mod.rs:299`, `_record_agent_move`) prints `codex:gpt-6.2-sol: provider usage limit; continuing on claude:sonnet`, discarding the raw `reason` it already holds.
   - **Loose Codex usage-limit classification:** `codex_decode.rs` maps only 4 string `codexErrorInfo` values (`usageLimitExceeded`, `modelNotFound`, `unauthorized`, `serverOverloaded`) and collapses every other `CodexErrorInfo` variant (including `rateLimitExceeded`, `internalServerError`, `badRequest`, and all object-shaped disconnect/connection variants) to `"codex_error"`. `Codex::classify_failure` then falls through to `subscription_limit_text` substring matching on `"codex_error"`, which can mislabel non-limit errors as `UsageLimit`.
   - **Missed transient retries (disconnects & timeouts):**
     - Codex 0.174.0 `CodexErrorInfo` schema (probed via `codex app-server generate-json-schema`) exposes typed transient causes that `codex_decode.rs` ignores: `"rateLimitExceeded"`, `"internalServerError"`, `"flexUnavailable"`, `"policyCapacityUnavailable"`, and object variants `httpConnectionFailed`, `responseStreamConnectionFailed`, `responseStreamDisconnected`, `responseTooManyFailedAttempts` (each carrying optional `httpStatusCode`).
     - Codex's disconnect error (`codex_disconnected: codex app-server disconnected`) and real stream-disconnect message (`"stream disconnected before completion"`, already in `testdata/codex_error.jsonl`) are not matched as `AgentFailure::Transport` and are never retried.
     - `drive::run` returns `Err(CoreError::ExecutionFailed(...))` on transient startup timeouts/disconnects (`"Codex app-server did not open its socket within 15s"`, `"timed out waiting for codex initialize response"`, `"codex initialize channel closed"`) and does not classify closed event streams (`"{provider} event stream closed"`), bypassing `_run_with_retries`.
     - When transient retries (`2s, 5s, 15s, 30s`) on the same provider are exhausted, `_run_with_retries` stops instead of falling back to the next configured agent in `rungs`.

3. **What the repro does and does not show (concept review, 2026-12-06):** every one of the 15:24–15:48 moves was a real usage limit carrying the typed `usageLimitExceeded`. The label was right; the lost evidence (the reset time in Codex's own words) is what made it unbelievable. The classification and retry gaps in point 2 were found by reading code, not seen live.
4. **The snapshot's own typed flag is never set:** all 132 snapshots at `used_percent: 100.0` in today's rollouts carry `rate_limit_reached_type: null` (Codex 0.174.0, plan `pro`). `usedPercent >= 100` is the only working snapshot signal; do not key on `rateLimitReachedType`.

## Concepts (settled in concept review)

- **One code per failure.** A typed provider signal travels as a `ConversationEvent::Error` code, and `AgentFailure::from_code` is the only table that reads one. Seven variants, seven codes, each named for its variant: `provider_usage_limit` (`UsageLimit`), `provider_rate_limit` (`RateLimit`), `provider_capacity`, `provider_unavailable`, `provider_transport`, `provider_model_unavailable`, `provider_credential_invalidated`. `provider_rate_limited` is retired: it meant a usage limit while reading as a rate limit, which is this Task's confusion in one word.
- **Phrase lists read provider prose only.** A failure lf itself detects (startup timeout, closed socket, closed event stream) carries its `AgentFailure` as a type from the place that detects it. lf never greps an error string lf wrote.
- **A refusal is not a disconnect.** `agent_limit_recoveries` is the record `lf machine login` reads as "the provider refused a launch here" (`unanswered_refusal`, `lf machine login <provider> --refused`). Only `UsageLimit`, `CredentialInvalidated` and `ModelUnavailable` write it. A move after exhausted transient retries prints its line and logs; it writes no recovery row.
- **The transient retry count belongs to the agent being tried.** Every move to another agent starts it at zero.

## Outcome & Demo

- **Outcome:**
  1. Codex failures are classified as `AgentFailure::UsageLimit` **only** on Codex's actual limit signal: a typed limit `codexErrorInfo` (`usageLimitExceeded`, `apiKeySpendLimitExceeded`, `projectSpendLimitExceeded`, `organizationSpendLimitExceeded`), or an untyped failed turn (`codexErrorInfo` absent/`null`/`"other"`) after an observed `account/rateLimits/updated` snapshot at `100%`. Routine `<100%` snapshots and `100%` snapshots on turns that succeed never trigger a failure. Untyped `codex_error` prose never triggers `UsageLimit`.
  2. Every Codex transient cause — typed `CodexErrorInfo` (`rateLimitExceeded`, `serverOverloaded`, `flexUnavailable`, `policyCapacityUnavailable`, `internalServerError`, and `httpConnectionFailed` / `responseStreamConnectionFailed` / `responseStreamDisconnected` / `responseTooManyFailedAttempts` with `httpStatusCode` in `None | 408 | 429 | 500..=599`), mid-turn `codex_disconnected`, closed event streams, and startup connect/initialize timeouts — retries the same provider with backoff (`2s, 5s, 15s, 30s`) before falling back to the next agent in `agents`. Exhausted transient failures fall back if another agent exists, without entering `USAGE_LIMIT_WAITS`.
  3. Every retry, fallback, wait, and stop logs the sanitized raw provider error beside its classification in `lf.log` (naming `agent`, `failure`, `error`, and `next` when moving), and every fallback prints the evidence on stderr/graph logs (`{agent}: {failure} ({evidence}); continuing on {next}`).
- **Demo (headless acceptance check):**
  ```bash
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-harness --lib codex_decode:: < /dev/null
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib -- agent:: harness::conformance_tests:: < /dev/null
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test agent_tests -- codex_ < /dev/null
  ```
  Verified end-to-end with fixture Codex app-server scripts in `rust/loopflow/tests/agent_tests.rs`:
  - A Codex `usageLimitExceeded` refusal moves to Claude immediately and emits `codex:gpt-6.2-astra: provider usage limit (provider_usage_limit: You’ve hit your usage limit. …); continuing on claude:fable`.
  - A Codex disconnect (`codex_disconnected` or `responseStreamDisconnected`) or `rateLimitExceeded` retries Codex first, succeeds if Codex recovers on retry, and falls back to Claude only after retries are exhausted — naming the transport/rate-limit evidence and retry count rather than `provider usage limit`.
  - An untyped `codex_error` mentioning `"rate_limit_reached"` or `"quota exceeded"` alongside a `2%` `account/rateLimits/updated` snapshot is **not** classified as `UsageLimit` and does not falsely trigger usage-limit fallback.
  - After a Codex disconnect exhausts its retries and the step goes on under Claude, `lf machine login` on that Machine does not show Codex as `refused`.

## Source of Truth & Affected Surfaces

- **Canonical error decode & classification:**
  - `rust/loopflow-harness/src/codex_decode.rs`: decodes `CodexErrorInfo` (both string and object variants) into typed `ConversationEvent::Error` codes (`provider_usage_limit`, `provider_model_unavailable`, `provider_credential_invalidated`, `provider_capacity`, `provider_rate_limit`, `provider_unavailable`, `provider_transport`, or `codex_error`), and tracks the latest observed `account/rateLimits/updated` window saturation on `Notifications` so an untyped failed turn at `100%` emits `provider_usage_limit` — Codex's message kept whole, the window and its `usedPercent` appended as lf's reading — while never failing a turn on the snapshot alone.
  - `rust/loopflow-harness/src/redact.rs`: expose `pub fn sanitize_error_message(&str) -> String` so `loopflow-execution` uses the same credential redactor on logged/printed provider errors.
  - `rust/loopflow-execution/src/agent/mod.rs`:
    - `AgentFailure::from_code` maps all seven codes (see Concepts); `"provider_rate_limited"` is gone from it, from `claude.rs`'s `TurnRejected` emitter and from every test and doc.
    - Add `codex_failure(code, message)` (used by `Codex::classify_failure`): `from_code`, then `"codex_disconnected" => Transport`, then the per-line credential, model and transient words. It is `_failure` with a word list that leaves out `subscription_limit_text`, so `UsageLimit` comes **only** from `provider_usage_limit`.
    - Add one transport phrase to `classify_retryable_agent_failure`: `"stream disconnected"` — Codex's own words on a failed turn it gave no type (`testdata/codex_error.jsonl`, `codexErrorInfo: null`). No phrases for lf's own errors, and none for prose nobody has seen.
    - Update `_run_with_retries`:
      - Transient failures retry the same agent through `retry_delays`; if exhausted and another agent exists in `rungs`, move to `rungs[rung + 1]`, print and log the move with retry count and raw error evidence, write **no** `agent_limit_recoveries` row, and never enter `USAGE_LIMIT_WAITS`.
      - `transient_failures` returns to `0` on every move to another agent, whatever caused the move.
      - Emit distinct structured `tracing::warn!` records for retry-same-agent, fallback-move, capacity-wait, and exhausted-stop, each carrying `agent`, `failure`, and sanitized `error` (plus `next`, `attempt`, `delay_ms` where applicable).
      - Split `_record_agent_move`: the stderr line is printed for every move; the recovery row is written only for `UsageLimit`, `CredentialInvalidated` and `ModelUnavailable`. The stderr line becomes `{agent}: {failure} ({evidence}); continuing on {next}` (or `{agent}: {failure} after {retries} retries ({evidence}); continuing on {next}` for exhausted transient moves; omitting `({evidence})` only if evidence is empty/duplicate).
  - `rust/loopflow-execution/src/harness/codex.rs`:
    - Share the stderr `diagnostic` buffer with `reader_task` so unexpected `codex_disconnected` includes any app-server stderr diagnostic.
    - Point `Codex::classify_failure` at `crate::agent::codex_failure(code, message)`.
    - The startup failures a retry can cure are built with their type: `anyhow::Error::new(AgentFailure::Transport).context("Codex app-server did not open its socket within 15s")`, likewise `"timed out waiting for codex initialize response"`, `"codex initialize channel closed"`, and `codex_rpc.rs`'s `"timed out waiting for Codex app-server response"`.
  - `rust/loopflow-execution/src/harness/drive.rs`:
    - When `harness.start()` or `harness.send_input()` fails and `error.downcast_ref::<AgentFailure>()` is `Some(failure)`, return `Ok(AgentProcessResult)` (exit code 1, stderr `"{message}\n"`, `failure: Some(failure)`) instead of `Err(CoreError::ExecutionFailed)` so `_run_with_retries` retries it. Every other startup error and `process.timeout` stay `Err(CoreError::ExecutionFailed)`. No pseudo-code passes through `classify_failure`.
    - When `event_rx.recv()` yields `None`, `report(&launch, "provider_transport", &format!("{provider} event stream closed"), …)`. The code is typed, so this is `Transport` for every harness: a driver that died cannot retry itself. Assert it across `HarnessKind::ALL`; `a_transient_failure_is_lfs_to_retry_only_where_the_provider_does_not` (provider prose, `fixture_error`) stays as it is.
- **Sibling harnesses & launch modes (parity audit):**
  - **Claude (`claude.rs` / `claude_decode.rs`):** keeps `provider_failure` (structured `rate_limit_event` with `status: "rejected"` -> `provider_usage_limit`, plus `subscription_limit_text` for plain `claude_result` refusals). Gains closed event-stream classification, transient-exhaustion fallback, and raw-error logging/stderr evidence automatically.
  - **Antigravity (`antigravity.rs`), OpenCode (`opencode.rs`), Pi (`pi.rs`):** retain their own client-side transient retry ownership (`classify_failure` returns `None` for transient provider prose, enforced by `conformance_tests::a_transient_failure_is_lfs_to_retry_only_where_the_provider_does_not`). All three gain raw-error logging and stderr fallback evidence when moving on `UsageLimit`, `ModelUnavailable`, or `CredentialInvalidated`, and a retry when their event stream closes under them.
  - **Interactive / work sessions vs headless:** interactive/TUI work sessions run directly in the terminal holder and never pass through `drive::run` or `_run_with_retries`; they still share `CodexDecoder` for history/event recording, so typed `CodexErrorInfo` codes improve stored session history without altering interactive control flow or ever rejecting turns on `account/rateLimits/updated`.
- **Downstream consumers checked (no wire/schema changes):**
  - `agent_limit_recoveries` (`rust/loopflow-storage/src/sqlite/graph_inventory.rs`), `ops/task_execution.rs` (`MOVED_TO`, `STOPPED`) and `ops/task/limit_recovery.rs` take `{reason}; continuing on {next}` as free text; no migration or DTO change. Stored reasons and history written before this change keep their `provider_rate_limited:` prefix; nothing parses it.
  - `machine/login.rs` reads any row of that table as a refusal (`unanswered_refusal` → `Refusal`, `lf machine login <provider> --refused`). That is why a transient move writes none. The cost: `lf task status` says nothing about a step that went on after a disconnect; the graph log and `lf.log` do (questions.md 4).
  - Docs (updated in `write-docs`): `docs/config.md`, `docs/subscriptions.md`, and `docs/troubleshooting.md` (example fallback lines with provider evidence, transient retry-then-fallback behavior without usage-limit wait or refusal recording, and the seven typed error prefixes plus `codex_disconnected:` and `codex_error:` behavior).

## Boundaries & Security

- **Redaction & log bounds:** Every raw provider error printed to stderr or logged to `lf.log` passes through `loopflow_harness::redact::sanitize_error_message`, collapses newlines to single-line separators, and truncates safely on a UTF-8 char boundary at 400 chars (`…`) so multi-line errors cannot pollute logs or leak bearer/API tokens.
- **Non-retryable auth/client errors:** `CodexErrorInfo` object variants (`httpConnectionFailed`, `responseStreamConnectionFailed`, `responseStreamDisconnected`, `responseTooManyFailedAttempts`) with `httpStatusCode` in `400..=499` other than `408` and `429` (notably `401` when never signed in) remain `"codex_error"` and do not spin in retry loops.
- **Process deadlines:** `process.timeout` in `drive::run` stays a hard `Err(CoreError::ExecutionFailed)` and is never retried or fallen back.
- **Security review:** No auth flow, credential forwarding, outbound telemetry, server auth, or release publishing changes; `lf security-review` is not required.

## What Goes

- Remove `subscription_limit_text` matching from Codex's classification path (no longer applied to `"codex_error"`).
- Update legacy test fixture `refused_codex_script()` in `rust/loopflow-execution/tests/support/mod.rs` to emit `"codexErrorInfo": "usageLimitExceeded"` (matching real Codex app-server output instead of `null`).
- Update `codex_decode::tests::each_stated_cause_has_its_code_on_the_error_and_on_the_failed_turn` expectations for `rateLimitExceeded` and `responseStreamDisconnected` (which previously asserted `"codex_error"`).
- The code `provider_rate_limited`, everywhere it is written or matched (`from_code`, `claude.rs`, `codex_decode.rs`, tests, `docs/troubleshooting.md`). The docs table names the old prefix once, for reasons stored before the change.
- Exclusions: no SQLite migrations, no Swift/DTO changes, no changes to Codex's own `logs_2.sqlite` or interactive TUI retry policy.

## Passes

### Pass 1: Strict Codex decoding & failure classification (de-risks classification first)
- Make `loopflow_harness::redact::sanitize_error_message` `pub`.
- In `rust/loopflow-harness/src/codex_decode.rs`:
  - Map all `CodexErrorInfo` string and object variants (including `httpStatusCode` filtering for 4xx vs 408/429/5xx/null).
  - Track `account/rateLimits/updated` `primary`/`secondary` `usedPercent >= 100.0` (sparse-update safe: `null` does not clear prior window state) on `Notifications`; upgrade an untyped failed turn (`codexErrorInfo` absent/`null`/`"other"`) to `"provider_usage_limit"` with snapshot evidence only when a window is at `100%`, never emitting an error on the snapshot itself.
  - Add unit tests covering every `CodexErrorInfo` variant, `401` vs `503`/`null`/`429` object variants, `100%` snapshot + untyped failure -> `provider_usage_limit`, `2%` snapshot + untyped failure -> `codex_error`, and `100%` snapshot on succeeding turn -> no error.
- In `rust/loopflow-execution/src/agent/mod.rs` and `rust/loopflow-execution/src/harness/codex.rs`:
  - Give `AgentFailure::from_code` its seven codes, rename `provider_rate_limited` to `provider_usage_limit` at every writer and reader, and add `codex_failure` (no `subscription_limit_text` for Codex; `codex_disconnected` by code).
  - Add `"stream disconnected"` to `classify_retryable_agent_failure`.
  - Attach stderr `diagnostic` to `codex_disconnected` in `codex.rs`.
  - Update `conformance_tests.rs` and `agent/mod.rs` unit tests (including proving untyped `codex_error` with `"rate_limit_reached"` or `"You’ve hit your usage limit"` is NOT `UsageLimit` on Codex, while real `provider_usage_limit` is, and Claude's untyped lines still work).

### Pass 2: Startup/stream transient retries, fallback-after-retries, and evidence logging
- In `rust/loopflow-execution/src/harness/drive.rs`:
  - Turn a `start()`/`send_input()` error that carries an `AgentFailure` (`downcast_ref`) into an `AgentProcessResult` so `_run_with_retries` retries it; type Codex's startup and RPC timeouts where they are built.
  - Report a closed `event_rx` as `provider_transport`.
- In `rust/loopflow-execution/src/agent/mod.rs`:
  - On exhausted transient retries, fall back to `rungs[rung + 1]` if present (never waiting in `USAGE_LIMIT_WAITS`, writing no recovery row); reset `transient_failures` on every move.
  - Format sanitized single-line evidence helper; include evidence in `_record_agent_move` stderr output (`{agent}: {failure} ({evidence}); continuing on {next}` and `after N retries` for transient fallback) and structured `tracing::warn!` fields (`agent`, `failure`, `error`, `next`/`attempt`/`delay_ms`) across retry, fallback, wait, and stop paths.
  - Add unit tests in `agent/mod.rs` covering: transient retry -> recovery on same provider; transient retry exhaustion -> fallback to next agent with evidence; transient retry exhaustion with no fallback -> returns last failure without capacity wait; fallback stderr evidence formatting & credential redaction; a transient move writes no `agent_limit_recoveries` row while a usage-limit move does; a usage-limit move followed by transient failures on the next agent gets that agent's full four retries.

### Pass 3: End-to-end integration tests & docs
- Update `refused_codex_script()` in `rust/loopflow-execution/tests/support/mod.rs` to set `"codexErrorInfo": "usageLimitExceeded"`.
- Add integration tests in `rust/loopflow/tests/agent_tests.rs`:
  - Codex `usageLimitExceeded` moves to Claude and stderr names the provider evidence.
  - Codex transient disconnect (`codex_disconnected` / `responseStreamDisconnected`) retries Codex and succeeds on retry without falling back.
  - Persistent Codex disconnects exhaust retries on Codex, then fall back to Claude with transport evidence (never labelled `provider usage limit`).
  - Untyped `codex_error` with routine `2%` rate-limit snapshot is not treated as `UsageLimit`.
  - Untyped `codex_error` preceded by a `100%` `account/rateLimits/updated` snapshot IS treated as `UsageLimit` and moves to Claude.
- Verify `docs/config.md`, `docs/subscriptions.md`, and `docs/troubleshooting.md` (drafted in `write-docs`) match the final fallback line format, transient fallback-after-retries behavior, and typed error prefixes.
- Run the focused test suite (`loopflow-harness`, `loopflow-execution`, `agent_tests`, `commit_tests`, `pr_tests`, `session_launch_contract`, `documented_commands`) and `cargo fmt`.
