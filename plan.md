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
  - A Codex `usageLimitExceeded` refusal moves to Claude immediately and emits `codex:gpt-6.2-astra: provider usage limit (provider_rate_limited: You’ve hit your usage limit. …); continuing on claude:fable`.
  - A Codex disconnect (`codex_disconnected` or `responseStreamDisconnected`) or `rateLimitExceeded` retries Codex first, succeeds if Codex recovers on retry, and falls back to Claude only after retries are exhausted — naming the transport/rate-limit evidence and retry count rather than `provider usage limit`.
  - An untyped `codex_error` mentioning `"rate_limit_reached"` or `"quota exceeded"` alongside a `2%` `account/rateLimits/updated` snapshot is **not** classified as `UsageLimit` and does not falsely trigger usage-limit fallback.

## Source of Truth & Affected Surfaces

- **Canonical error decode & classification:**
  - `rust/loopflow-harness/src/codex_decode.rs`: decodes `CodexErrorInfo` (both string and object variants) into typed `ConversationEvent::Error` codes (`provider_rate_limited`, `provider_model_unavailable`, `provider_credential_invalidated`, `provider_capacity`, `provider_transient_rate_limit`, `provider_unavailable`, `provider_transport`, or `codex_error`), and tracks the latest observed `account/rateLimits/updated` window saturation on `Notifications` so an untyped failed turn at `100%` emits `provider_rate_limited` with snapshot evidence while never failing a turn on the snapshot alone.
  - `rust/loopflow-harness/src/redact.rs`: expose `pub fn sanitize_error_message(&str) -> String` so `loopflow-execution` uses the same credential redactor on logged/printed provider errors.
  - `rust/loopflow-execution/src/agent/mod.rs`:
    - `AgentFailure::from_code` handles `"provider_transient_rate_limit" => RateLimit`, `"provider_unavailable" => Unavailable`, `"provider_transport" => Transport` alongside the existing 4 codes.
    - Add `codex_failure(code, message)` (used by `Codex::classify_failure`) that allows `UsageLimit` **only** via `code == "provider_rate_limited"`, while still classifying `ModelUnavailable`, `CredentialInvalidated`, and transient failures (`Capacity`, `RateLimit`, `Unavailable`, `Transport`, including `"codex_disconnected"` and `"event_stream_closed"`).
    - Expand `classify_retryable_agent_failure` transport phrases with `"stream disconnected"`, `"app-server disconnected"`, `"event stream closed"`, `"connection aborted"`, `"broken pipe"`, `"unexpected eof"`, `"timed out waiting for"`, `"did not open its socket"`, `"initialize channel closed"`.
    - Update `_run_with_retries`:
      - Transient failures retry the same agent through `retry_delays`; if exhausted and another agent exists in `rungs`, move to `rungs[rung + 1]` (resetting `transient_failures = 0`), record/print the move with retry count and raw error evidence, and never enter `USAGE_LIMIT_WAITS`.
      - Emit distinct structured `tracing::warn!` records for retry-same-agent, fallback-move, capacity-wait, and exhausted-stop, each carrying `agent`, `failure`, and sanitized `error` (plus `next`, `attempt`, `delay_ms` where applicable).
      - Update `_record_agent_move` stderr line to `{agent}: {failure} ({evidence}); continuing on {next}` (or `{agent}: {failure} after {retries} retries ({evidence}); continuing on {next}` for exhausted transient moves; omitting `({evidence})` only if evidence is empty/duplicate).
  - `rust/loopflow-execution/src/harness/codex.rs`:
    - Share the stderr `diagnostic` buffer with `reader_task` so unexpected `codex_disconnected` includes any app-server stderr diagnostic.
    - Point `Codex::classify_failure` at `crate::agent::codex_failure(code, message)`.
  - `rust/loopflow-execution/src/harness/drive.rs`:
    - When `harness.start()` or `harness.send_input()` fails and `launch.harness.classify_failure("provider_start", &message)` returns `Some(failure)`, return a classified `Ok(AgentProcessResult)` (exit code 1, stderr `"{provider}_start: {message}\n"`, `failure: Some(failure)`) instead of `Err(CoreError::ExecutionFailed)` so `_run_with_retries` retries transient startup timeouts/disconnects. Preserve `Err(CoreError::ExecutionFailed)` for unclassified startup errors and for `process.timeout`.
    - When `event_rx.recv()` yields `None`, route through `report(&launch, "event_stream_closed", &format!("{provider} event stream closed"), &mut stderr, &mut failure)` so Claude/Codex classify it as `Transport`.
- **Sibling harnesses & launch modes (parity audit):**
  - **Claude (`claude.rs` / `claude_decode.rs`):** keeps `provider_failure` (structured `rate_limit_event` with `status: "rejected"` -> `provider_rate_limited`, plus `subscription_limit_text` for plain `claude_result` refusals). Gains the new transient transport phrases, closed event-stream classification, transient-exhaustion fallback, and raw-error logging/stderr evidence automatically.
  - **Antigravity (`antigravity.rs`), OpenCode (`opencode.rs`), Pi (`pi.rs`):** retain their own client-side transient retry ownership (`classify_failure` returns `None` for transient failures, enforced by `conformance_tests::a_transient_failure_is_lfs_to_retry_only_where_the_provider_does_not`). All three automatically gain raw-error logging and stderr fallback evidence when moving on `UsageLimit`, `ModelUnavailable`, or `CredentialInvalidated`.
  - **Interactive / work sessions vs headless:** interactive/TUI work sessions run directly in the terminal holder and never pass through `drive::run` or `_run_with_retries`; they still share `CodexDecoder` for history/event recording, so typed `CodexErrorInfo` codes improve stored session history without altering interactive control flow or ever rejecting turns on `account/rateLimits/updated`.
- **Downstream consumers checked (no wire/schema changes):**
  - `agent_limit_recoveries` (`rust/loopflow-storage/src/sqlite/graph_inventory.rs`), `ops/task_execution.rs` (`MOVED_TO`, `STOPPED`), `machine/login.rs` (`unanswered_refusal`), and `ops/task/limit_recovery.rs` already accept arbitrary `{reason}; continuing on {next}` strings and require no schema migration or DTO change.
  - Docs: `docs/config.md`, `docs/subscriptions.md`, and `docs/troubleshooting.md` (update example fallback lines and the reason-prefix table for the new transient codes and fallback-after-retry behavior).

## Boundaries & Security

- **Redaction & log bounds:** Every raw provider error printed to stderr or logged to `lf.log` passes through `loopflow_harness::redact::sanitize_error_message`, collapses newlines to single-line separators, and truncates safely on a UTF-8 char boundary at 400 chars (`…`) so multi-line errors cannot pollute logs or leak bearer/API tokens.
- **Non-retryable auth/client errors:** `CodexErrorInfo` object variants (`httpConnectionFailed`, `responseStreamConnectionFailed`, `responseStreamDisconnected`, `responseTooManyFailedAttempts`) with `httpStatusCode` in `400..=499` other than `408` and `429` (notably `401` when never signed in) remain `"codex_error"` and do not spin in retry loops.
- **Process deadlines:** `process.timeout` in `drive::run` stays a hard `Err(CoreError::ExecutionFailed)` and is never retried or fallen back.
- **Security review:** No auth flow, credential forwarding, outbound telemetry, server auth, or release publishing changes; `lf security-review` is not required.

## What Goes

- Remove `subscription_limit_text` matching from Codex's classification path (no longer applied to `"codex_error"`).
- Update legacy test fixture `refused_codex_script()` in `rust/loopflow-execution/tests/support/mod.rs` to emit `"codexErrorInfo": "usageLimitExceeded"` (matching real Codex app-server output instead of `null`).
- Update `codex_decode::tests::each_stated_cause_has_its_code_on_the_error_and_on_the_failed_turn` expectations for `rateLimitExceeded` and `responseStreamDisconnected` (which previously asserted `"codex_error"`).
- Exclusions: no SQLite migrations, no Swift/DTO changes, no changes to Codex's own `logs_2.sqlite` or interactive TUI retry policy.

## Passes

### Pass 1: Strict Codex decoding & failure classification (de-risks classification first)
- Make `loopflow_harness::redact::sanitize_error_message` `pub`.
- In `rust/loopflow-harness/src/codex_decode.rs`:
  - Map all `CodexErrorInfo` string and object variants (including `httpStatusCode` filtering for 4xx vs 408/429/5xx/null).
  - Track `account/rateLimits/updated` `primary`/`secondary` `usedPercent >= 100.0` (sparse-update safe: `null` does not clear prior window state) on `Notifications`; upgrade an untyped failed turn (`codexErrorInfo` absent/`null`/`"other"`) to `"provider_rate_limited"` with snapshot evidence only when a window is at `100%`, never emitting an error on the snapshot itself.
  - Add unit tests covering every `CodexErrorInfo` variant, `401` vs `503`/`null`/`429` object variants, `100%` snapshot + untyped failure -> `provider_rate_limited`, `2%` snapshot + untyped failure -> `codex_error`, and `100%` snapshot on succeeding turn -> no error.
- In `rust/loopflow-execution/src/agent/mod.rs` and `rust/loopflow-execution/src/harness/codex.rs`:
  - Extend `AgentFailure::from_code` for `provider_transient_rate_limit`, `provider_unavailable`, `provider_transport`, and add `codex_failure` (no `subscription_limit_text` fallback for Codex; handles `codex_disconnected` and `event_stream_closed`).
  - Expand `classify_retryable_agent_failure` transport/timeout phrases.
  - Attach stderr `diagnostic` to `codex_disconnected` in `codex.rs`.
  - Update `conformance_tests.rs` and `agent/mod.rs` unit tests (including proving untyped `codex_error` with `"rate_limit_reached"` or `"You’ve hit your usage limit"` is NOT `UsageLimit` on Codex, while real `provider_rate_limited` is, and Claude's untyped lines still work).

### Pass 2: Startup/stream transient retries, fallback-after-retries, and evidence logging
- In `rust/loopflow-execution/src/harness/drive.rs`:
  - Classify transient `start()`/`send_input()` errors via `launch.harness.classify_failure("provider_start", ...)` into `AgentProcessResult` so `_run_with_retries` retries them.
  - Classify closed `event_rx` via `report(..., "event_stream_closed", ...)`.
- In `rust/loopflow-execution/src/agent/mod.rs`:
  - On exhausted transient retries, fall back to `rungs[rung + 1]` if present (resetting `transient_failures = 0`, never waiting in `USAGE_LIMIT_WAITS`).
  - Format sanitized single-line evidence helper; include evidence in `_record_agent_move` stderr output (`{agent}: {failure} ({evidence}); continuing on {next}` and `after N retries` for transient fallback) and structured `tracing::warn!` fields (`agent`, `failure`, `error`, `next`/`attempt`/`delay_ms`) across retry, fallback, wait, and stop paths.
  - Add unit tests in `agent/mod.rs` covering: transient retry -> recovery on same provider; transient retry exhaustion -> fallback to next agent with evidence; transient retry exhaustion with no fallback -> returns last failure without capacity wait; fallback stderr evidence formatting & credential redaction.

### Pass 3: End-to-end integration tests & docs
- Update `refused_codex_script()` in `rust/loopflow-execution/tests/support/mod.rs` to set `"codexErrorInfo": "usageLimitExceeded"`.
- Add integration tests in `rust/loopflow/tests/agent_tests.rs`:
  - Codex `usageLimitExceeded` moves to Claude and stderr names the provider evidence.
  - Codex transient disconnect (`codex_disconnected` / `responseStreamDisconnected`) retries Codex and succeeds on retry without falling back.
  - Persistent Codex disconnects exhaust retries on Codex, then fall back to Claude with transport evidence (never labelled `provider usage limit`).
  - Untyped `codex_error` with routine `2%` rate-limit snapshot is not treated as `UsageLimit`.
  - Untyped `codex_error` preceded by a `100%` `account/rateLimits/updated` snapshot IS treated as `UsageLimit` and moves to Claude.
- Update `docs/config.md`, `docs/subscriptions.md`, and `docs/troubleshooting.md` to match the new fallback line format, transient fallback-after-retries behavior, and new typed error prefixes.
- Run the focused test suite (`loopflow-harness`, `loopflow-execution`, `agent_tests`, `commit_tests`, `pr_tests`, `session_launch_contract`, `documented_commands`) and `cargo fmt`.
