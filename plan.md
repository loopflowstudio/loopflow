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
5. **A completed turn owns its outcome.** The headless fixture's 2% failure initially spent all four transport retries because the reader queued `codex_disconnected` just after `turn/completed`; `drive.rs` folded that trailing error into the already-settled failure. After the fix, the drain only records history. The same fixture now completes the typed refusal, saturated untyped refusal, 2% untyped stop and HTTP 401 stop cases in about 12 seconds total.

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
  Acceptance cases use the fixture Codex app-server in `rust/loopflow/tests/agent_tests.rs`:
  - A Codex `usageLimitExceeded` refusal moves to Claude immediately and emits `codex:gpt-6.2-astra: provider usage limit (provider_usage_limit: You’ve hit your usage limit. …); continuing on claude:fable`.
  - A Codex disconnect (`codex_disconnected` or `responseStreamDisconnected`) or `rateLimitExceeded` retries Codex first, succeeds if Codex recovers on retry, and falls back to Claude only after retries are exhausted — naming the transport/rate-limit evidence and retry count rather than `provider usage limit`.
  - An untyped `codex_error` mentioning `"rate_limit_reached"` or `"quota exceeded"` alongside a `2%` `account/rateLimits/updated` snapshot is **not** classified as `UsageLimit` and does not falsely trigger usage-limit fallback.
  - After a Codex disconnect exhausts its retries and the step goes on under Claude, `lf machine login` on that Machine does not show Codex as `refused`.

## Source of Truth & Affected Surfaces

- **Canonical error decode & classification:**
  - `rust/loopflow-harness/src/codex_decode.rs`: decodes `CodexErrorInfo` (both string and object variants) into typed `ConversationEvent::Error` codes (`provider_usage_limit`, `provider_model_unavailable`, `provider_credential_invalidated`, `provider_capacity`, `provider_rate_limit`, `provider_unavailable`, `provider_transport`, `codex_typed_error`, or `codex_error`), and tracks the latest observed `account/rateLimits/updated` window saturation on `Notifications` so an untyped failed turn at `100%` emits `provider_usage_limit` — Codex's message kept whole, the window and its `usedPercent` appended as lf's reading — while never failing a turn on the snapshot alone.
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
    - The startup failures a retry can cure are built with their type: `anyhow::Error::new(AgentFailure::Transport).context("Codex app-server did not open its socket within 15s")`, likewise `"timed out waiting for codex initialize response"` and `"codex initialize channel closed"`. Keep the type when attaching the stderr diagnostic (currently rebuilt as a string). The timeout in `codex_rpc.rs` is only for the native interactive `read_inherited_config` probe, so changing its `AuthError` cannot affect the headless demo. Leave that path alone.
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
  - Docs (updated in `write-docs`): `docs/config.md`, `docs/subscriptions.md`, and `docs/troubleshooting.md` (example fallback lines with provider evidence, transient retry-then-fallback behavior without usage-limit wait or refusal recording, and the seven typed error prefixes plus `codex_disconnected:`, `codex_typed_error:`, and `codex_error:` behavior).

## Boundaries & Security

- **Redaction & log bounds:** Every raw provider error printed to stderr or logged to `lf.log` passes through `loopflow_harness::redact::sanitize_error_message`, collapses newlines to single-line separators, and truncates safely on a UTF-8 char boundary at 400 chars (`…`) so multi-line errors cannot pollute logs or leak bearer/API tokens.
- **Non-retryable auth/client errors:** `CodexErrorInfo` object variants (`httpConnectionFailed`, `responseStreamConnectionFailed`, `responseStreamDisconnected`, `responseTooManyFailedAttempts`) with `httpStatusCode` in `400..=499` other than `408` and `429` (notably `401` when never signed in) use `"codex_typed_error"`, so even text like `stream disconnected` cannot send them through a retry.
- **Process deadlines:** `process.timeout` in `drive::run` stays a hard `Err(CoreError::ExecutionFailed)` and is never retried or fallen back.
- **Security review:** No auth flow, credential forwarding, outbound telemetry, server auth, or release publishing changes; `lf security-review` is not required.

## What Goes

- Remove `subscription_limit_text` matching from Codex's classification path (no longer applied to `"codex_error"`).
- Update legacy test fixture `refused_codex_script()` in `rust/loopflow-execution/tests/support/mod.rs` to emit `"codexErrorInfo": "usageLimitExceeded"` (matching real Codex app-server output instead of `null`).
- Update `codex_decode::tests::each_stated_cause_has_its_code_on_the_error_and_on_the_failed_turn` expectations for `rateLimitExceeded` and `responseStreamDisconnected` (which previously asserted `"codex_error"`).
- The code `provider_rate_limited`, everywhere it is written or matched (`from_code`, `claude.rs`, `codex_decode.rs`, tests, `docs/troubleshooting.md`). The docs table names the old prefix once, for reasons stored before the change.
- Exclusions: no SQLite migrations, no Swift/DTO changes, no changes to Codex's own `logs_2.sqlite` or interactive TUI retry policy.

## Passes

### Pass 1: Strict Codex decoding and failure classification

Done in `786b65dd25`. Decoder (21), focused classifier (5), and headless agent fixture (4 cases) passed. The headless fixture caught a post-completion disconnect contaminating the retry decision; keep `drive.rs`’s drain history-only.

### Pass 2: Startup/stream transient retries, fallback-after-retries, and evidence logging

Done in `72b109a23`. All 45 focused execution tests and both headless Codex fixture tests passed. Startup closure reaps the first app-server before retrying, while a rejected initialize RPC stops. Event-channel EOF carries `Transport` directly, but actual socket disconnects normally arrive as the harness's terminal error event because drivers keep their channel sender.

### Pass 3: End-to-end integration tests & docs

Done in `39c577c766`. The Graph fixture resumes the same Codex thread after a socket drop and moves to Claude after four persistent transport retries. It verifies both documented fallback lines, the evidence in `lf.log`, and that only the typed usage refusal reaches the lookup used by `lf machine login --refused`. All three focused Codex integration tests and formatting passed. Broader checks are deferred to CI.

## Review targets

1. **Retry headless Codex `thread/start` and `thread/resume` disconnects/timeouts, and fail fast on RPC rejections (`rust/loopflow-execution/src/harness/codex.rs`):**
   - Change `thread_id_tx` / `thread_id_rx` to carry `Result<AgentSessionId>` (mirroring `initialized_tx`).
   - In `reader_task`, when a response frame matches `thread_start_request_id` and carries an `"error"` object, settle `thread_id_tx` immediately with a sanitized untyped error (`codex thread/start rejected: …` / `codex thread/resume rejected: …`) instead of letting `start_inner` wait 10 s and fail later in `send_input` with `"codex thread not started"`.
   - In `start_inner` (headless branch after line 1088), when `thread_id_rx` times out (10 s) or closes (`Ok(Err(_))`), return `anyhow::Error::new(AgentFailure::Transport)` with a descriptive context and sanitized stderr diagnostic (sharing the diagnostic attachment helper with `initialize`) instead of logging a warning and returning `Ok(())`.
   - Add a headless integration test in `rust/loopflow/tests/agent_tests.rs` (mirroring `codex_retries_a_closed_initialize_connection_but_not_a_rejected_request`) proving that a closed connection during `thread/start` or `thread/resume` retries Codex and succeeds, while a JSON-RPC error response to `thread/start` stops immediately with the RPC error message.
2. **Align closed-event-stream documentation with actual driver behavior (`docs/troubleshooting.md`):**
   - Every real `Driver` (`claude.rs`, `codex.rs`, `pi.rs`, `opencode.rs`, `antigravity.rs`) retains `self.events` for the lifetime of `drive::run`, so `event_rx.recv() == None` is an unreachable defensive guard rather than a live retry path for Pi, OpenCode, or Antigravity.
   - Remove the false claim in `docs/troubleshooting.md` (lines 145–146 and table row 169) that Loopflow retries closed event streams for Pi, OpenCode, and Antigravity; state plainly that Pi, OpenCode, and Antigravity own their upstream retries while Loopflow retries transient failures for Claude and Codex (including Codex app-server disconnects and startup timeouts). Keep the defensive `event_rx.recv() == None` arm in `drive.rs`.

## Deferred findings

- **Stale test naming in `rust/loopflow-execution/src/agent/mod.rs:1731-1739`:** `codex_usage_limit_with_a_typographic_apostrophe_is_a_usage_limit` still calls `provider_failure("codex_error", message)` even though Codex now routes through `codex_failure` and ignores prose usage-limit phrases. Retarget to `claude_result` / `subscription_limit_text` when convenient.
- **HTTP 429 / 5xx on Codex connection object variants (`rust/loopflow-harness/src/codex_decode.rs:1037-1050`):** `httpConnectionFailed`, `responseStreamConnectionFailed`, `responseStreamDisconnected`, and `responseTooManyFailedAttempts` with `httpStatusCode` `429` or `500..=599` emit `provider_transport` instead of `provider_rate_limit` / `provider_unavailable`. Behavior is identical (4 retries, then fallback); only the log code prefix differs.
- **Untyped disconnect prose under a 100% snapshot (`codex_decode.rs:1007-1015`):** If an older Codex emits an untyped `codexErrorInfo: null` disconnect while a cached usage window is at 100%, `failed_turn_error` classifies it as `provider_usage_limit`. Codex 0.174.0 types disconnects as `responseStreamDisconnected`, which bypasses the snapshot fallback.
- **Local WebSocket handshake error in `codex.rs:790`:** `connect_upstream(socket).await?` remains untyped; rare compared to socket-open, `initialize`, and `thread/start` timeouts/disconnects.
- **Task status for transient moves (separate outcome if desired):** Transient moves intentionally write no `agent_limit_recoveries` row so `lf machine logins` never flags a disconnect as `refused`; surfacing transient moves in `lf work status` would require a recovery-kind column, one migration, and filtering `unanswered_refusal` on refusals only.
