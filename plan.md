# LOO-1003: Classify Pi usage-limit and transient failures so Graph steps fall back and wait

## Outcome & demo

Pi headless workers classify provider usage limits, invalidated/missing credentials, unavailable models, and transient failures from Pi's structured failure channels (`message_end` with `stopReason == "error"`, `auto_retry_end`, `prompt` RPC rejections, startup stderr, and RPC stream disconnects) — never from assistant answer prose. A Task Graph step on Pi now retries transient errors, waits 1m/5m on refusals, moves down its configured `agents` order, and enters the 5m/15m/30m/60m usage-limit wait with the same guarantees Claude and Codex provide.

**Headless acceptance check (demo):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-harness --lib pi_decode < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib harness::pi_tests < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib harness::conformance_tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test agent_tests pi_ < /dev/null
```

The final `agent_tests` check runs a headless Graph / `run_agent` sequence with `agents: [pi:..., claude:...]` against recorded real Pi 1.3.0/1.12.0 RPC payloads (Anthropic 400 credit balance, OpenAI 429 `insufficient_quota`, ChatGPT usage limit, Anthropic 401 / OpenAI 401 / Google 400 `API_KEY_INVALID`, `prompt` missing API key and OAuth expired, CLI `--model` not found, Anthropic/OpenAI 404 model not found, Anthropic 529 / OpenAI 503 / Google 503 / Moonshot 429 overloaded / socket disconnect, and assistant answer prose quoting limit phrases):
- Classified refusals and exhausted transient failures move cleanly to `claude:...` and record the right `fallback_reason` / refusal state in `loopflow.db` and `history.db`.
- Normal assistant prose quoting `"You've hit your usage limit"` or `"503 Service Unavailable"` and unclassified provider errors (`content_filter`, `context_length_exceeded`, `pi_extension_error`, `pi_protocol_error`, `unanswered_question`) never trigger fallback or retry.

## Probe findings (Pi 1.3.0 baseline & Pi 1.12.0 latest)

Probed unpacked `@earendil-works/pi-coding-agent@1.3.0` and `@1.12.0` in `--mode rpc` against a local mock HTTP server across Anthropic, OpenAI, Google Gemini, and Moonshot:

1. **Repo state evolved since brief:** `Capabilities::classifies_failures` was replaced on `main` (PR #2120) by `Launcher::classify_failure(&self, code, message) -> Option<AgentFailure>`, and `rust/loopflow-execution/src/harness/README.md` was compressed (PR #2093) from a matrix table into provider bullets. Pi currently leaves `classify_failure` as a `routing_failure`-only stub that misses real Pi provider payloads and leaves all transient errors unclassified.
2. **`set_auto_retry` RPC command dropped:** In both 1.3.0 and 1.12.0, `set_auto_retry` calls `settingsManager.setRetryEnabled()` → `this.save()`, mutating the global `~/.pi/agent/settings.json` on disk. Loopflow must never edit Pi's settings; leave Pi's internal retry untouched.
3. **Startup `--model <unknown>` exits before `get_state`:** Pi exits 1 and writes `Error: Model "<name>" not found. Use --list-models to see available models.` on line 1 of stderr, followed in 1.12.0 by 3 warning/doc lines. Today `pi.rs::start_process` discards stderr (`spawn_stderr_logger(..., None)`) and fails `get_state` with untyped `"Pi exited before responding"` (no fallback). Keeping only the last stderr line would lose line 1; `Driver` must retain bounded startup stderr lines.
4. **Bare `pi --mode rpc` with no auth succeeds `get_state` and rejects `prompt`:** `get_state` returns `model.id = "unknown"`, then `prompt` returns `{"type":"response","command":"prompt","success":false,"error":"No API key found for the selected model..."}` (or `"No API key found for <provider>..."`, or `"Authentication failed for \"<provider>\". Credentials may have expired..."` for OAuth). Today `pi.rs::send_input` drops the error from `Turn::finish` and returns untyped `Err`, so `drive::launch_failure` aborts without fallback or refusal wait.
5. **Streaming errors (`message_end` with `stopReason == "error"`):** Real `message.errorMessage` payloads are raw provider HTTP+JSON or SDK strings:
   - Usage/quota: Anthropic `400 {"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low..."}}`; OpenAI `OpenAI API error (429): {"type":"insufficient_quota","code":"insufficient_quota",...}`; OpenAI Codex OAuth `"You have hit your ChatGPT usage limit (plus plan)..."` and `subscription_sharing_usage_limit_exceeded` / `subscription_sharing_workplace_individual_usage_limit_exceeded`; Pi's `NON_RETRYABLE_PROVIDER_LIMIT_ERROR_PATTERN` (`GoUsageLimitError`, `FreeUsageLimitError`, `Monthly usage limit reached`, `available balance`, `out of budget`, `Monthly Google AI Ultra allowance reached`).
   - Credentials: Anthropic `401 ... "authentication_error" ... "invalid x-api-key"`; OpenAI `OpenAI API error (401): ... "invalid_api_key"`; Google `{"error":{"code":400,..."reason":"API_KEY_INVALID"}}`; OAuth refresh errors (`token refresh unauthorized/failed/error`, `invalid_grant`).
   - Model unavailable: Anthropic `404 ... "not_found_error" ... "model: ..."`; OpenAI `OpenAI API error (404): ... "model_not_found"`; Google `404 ... "NOT_FOUND"` with `models/`; `"is not available on the Google AI Ultra plan"`.
   - Transient: Anthropic `429 ... "rate_limit_error"`, `529 ... "overloaded_error"`; OpenAI `503 ... "server_error"`, `Connection error.: other side closed (UND_ERR_SOCKET)`; Google `429 ... "RESOURCE_EXHAUSTED"` (without explicit quota-exceeded wording), `503 ... "UNAVAILABLE"`; Moonshot `429: ... "engine_overloaded_error"`.
6. **Decoder & crash ordering bugs found in `pi_decode.rs` / `pi.rs`:**
   - `pi_decode::Turn` currently emits `ConversationEvent::Error` immediately on every `message_end { stopReason: "error" }`, producing duplicate errors during Pi's internal `auto_retry_start`/`auto_retry_end` loop and spurious errors when an internal retry recovers.
   - `pi_decode::Turn` does not call `redact::sanitize_error_message` (unlike OpenCode, Antigravity, and Codex).
   - On stream crash/EOF, `pi.rs`'s reader calls `turn.finish(...)` (emitting `TurnCompleted`) and only *then* sends `ConversationEvent::Error`. Because `drive.rs` breaks out of its select loop on `TurnCompleted`, `drive.rs` never sees or classifies `pi_disconnected`.
   - `pi.rs` currently reuses `"pi_disconnected"` for `extension_error` and malformed JSON; those must be distinct non-retryable codes (`"pi_extension_error"`, `"pi_protocol_error"`) once `"pi_disconnected"` maps to `AgentFailure::Transport`.

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `Capabilities::classifies_failures` | **deleted** | Already superseded on `main` by `Launcher::classify_failure`; do not re-add. |
| `AgentFailure` | **survives** | Canonical 8-variant enum (`UsageLimit`, `CredentialInvalidated`, `SignedOut`, `ModelUnavailable`, `Capacity`, `RateLimit`, `Unavailable`, `Transport`) driving `_run_with_retries`. Unchanged. |
| `pi_decode::error_code(message: &str) -> &'static str` | **survives (new)** | Single classifier in `loopflow-harness` mapping Pi error messages to canonical `provider_*` codes (or `"pi_model_error"`). Lets `loopflow-harness` test real Pi traces without building `loopflow-execution`, and gives `history.db` / `lf work status` canonical `provider_*:` prefixes. |
| `pi_decode::Turn` | **survives (reshaped)** | Stores sanitized latest error from `message_end`/`auto_retry_end`, clears on recovery, emits one `ConversationEvent::Error` right before `TurnCompleted` in `settle()` when `Lifecycle::Failed`. |
| `pi_disconnected` / `pi_extension_error` / `pi_protocol_error` | **survives (split)** | Only true RPC EOF/IO disconnect uses `pi_disconnected` (`Transport`); extension throws (`pi_extension_error`) and invalid JSON (`pi_protocol_error`) stop without retry. |
| `pi::Driver` startup stderr buffer & `prompt` rejection classifier | **survives (reshaped)** | Captures bounded startup stderr (up to 4 KiB) to classify CLI startup exits and `prompt` rejections into `anyhow::Error::new(AgentFailure::...)` matching Codex's `drive::launch_failure` contract. |
| `Pi::classify_failure` | **survives (reshaped)** | Maps `pi_disconnected` → `Transport`, non-routable Pi codes (`pi_extension_error`, `pi_protocol_error`, `pi_empty_turn`, `unanswered_question`) → `None`, missing-key/no-models phrases → `SignedOut`, `AgentFailure::from_code`, else `pi_decode::error_code` + `routing_failure`. |
| `provider_retried` flag on `AgentProcessResult` / `Capabilities` | **collapsed** | Dropped. Pi uses `lf`'s standard `TRANSIENT_RETRY_DELAYS` in fresh processes (matching Codex, which also retries internally on `willRetry: true`), avoiding a new retry mode and recovering from stale connections / brief outages on single-agent Pi runs. |
| `set_auto_retry` RPC call | **deleted** | Dropped after probe showed it mutates `~/.pi/agent/settings.json`. |
| Per-upstream-provider Pi account scoping in `refusal_waits` | **deferred** | Owned by LOO-760; `refusal_waits` stays keyed by `HarnessKind`. |

## Source of truth & affected surfaces

**Canonical classifier:** `loopflow_harness::pi_decode::error_code` (for the 7 `provider_*` wire codes) and `Pi::classify_failure` in `rust/loopflow-execution/src/harness/pi.rs` (for `AgentFailure`, including `SignedOut` and `pi_disconnected`).

**Consumers & launch modes:**
- **Headless Flow/Graph steps (`waits_out_refusals: true`):** `agent::run_agent` → `_run_with_retries` → `drive::run` → `pi::Driver`.
  - `UsageLimit` → 1m, 5m fresh-process refusal waits (once per harness), then next `agents` entry; if all entries spent, 5m/15m/30m/60m waits restarting at rung 0.
  - `CredentialInvalidated` (expired OAuth, HTTP 401/400 invalid key) → 1m, 5m waits, then skips remaining `pi:*` entries to next provider (or stops with `run \`pi\` and enter \`/login\``).
  - `SignedOut` (no API key / no models configured) → skips 1m/5m wait, immediately moves to next provider (or stops with sign-in advice).
  - `ModelUnavailable` → moves immediately to next `agents` entry (including another `pi:<model>`).
  - Transient (`Capacity`, `RateLimit`, `Unavailable`, `Transport`) → retries same Pi agent in fresh process (resuming thread if started) after 2s, 5s, 15s, 30s, then moves to next `agents` entry without recording a usage refusal.
  - `None` (unclassified `pi_model_error`, `pi_extension_error`, `pi_protocol_error`, `pi_empty_turn`, `unanswered_question`) → stops immediately with Pi's sanitized error.
- **Other headless commands (`lf -b <skill>`, commit/PR copy, sync conflicts; `waits_out_refusals: false`):** Same classification and fallback order; skips refusal/usage-limit waits.
- **Interactive chats (`lf -a pi`) & Work sessions (`lf resume` / Desktop / Mobile terminal):** Launch Pi's native TUI via `Launcher::open()`, NOT RPC `Driver` or `_run_with_retries`. `context_pi.mjs` → `observe_native` → `pi_decode::native` reuses `pi_decode::Turn`, so failed turns record canonical `provider_*` codes and sanitized errors in `history.db`, while never auto-switching harnesses or waiting.
- **Sibling harnesses:**
  - Claude & Codex: unchanged; already classify refusals + transient failures (`provider_failure` / `codex_failure`).
  - OpenCode & Antigravity: unchanged; still classify refusals only (`OpenCode` failure-path work belongs to LOO-518). Update `conformance_tests::a_transient_failure_is_lfs_to_retry_only_where_the_provider_does_not` to expect `Claude | Codex | Pi`, and `agent/mod.rs` test line 1627 to pass `"opencode_error"` when testing `routing_failure`.
- **Docs:** Update `rust/loopflow-execution/src/harness/README.md` (Pi bullet) and `docs/troubleshooting.md` (transient retry sentence + `pi_disconnected:` / `pi_model_error:` rows).

**Absent / error states:**
- Missing `errorMessage` on `stopReason == "error"` falls back to `"Pi model request failed"` → `"pi_model_error"` (`None`, never guessed).
- Empty stderr on startup exit falls back to `AgentFailure::Transport` (`"Pi exited before responding"`).
- HTTP status numbers (`429`, `500`, `502`, `503`, `504`, `520`, `524`, `525`, `529`) match only in structured HTTP status positions (`^429 `, `^429:`, `(503)`, `"code":503`, `status 503`, `status code 503`, `http 503`) — never arbitrary numbers inside prose.
- Google `429 RESOURCE_EXHAUSTED` without explicit quota-exceeded wording maps to `RateLimit` (matching Pi's own `RETRYABLE_PROVIDER_ERROR_PATTERN`), while explicit quota-exceeded / monthly-allowance wording maps to `UsageLimit`.

## Boundaries & security

- **Latency / retry bound:** On a persistently down upstream, Pi runs up to 3 internal retries (~14s default) per `lf` attempt and `lf` runs up to 4 retries (52s delays) before moving to the next agent (~2m worst case, comparable to Codex with internal `willRetry`). Startup `get_state` timeout remains 15s; startup stderr drain is bounded to 1s and 4 KiB.
- **Recovery / history hygiene:** `pi_decode::Turn` emits at most one `ConversationEvent::Error` per failed turn (before `TurnCompleted`), and `send_input` records `prompt` rejection errors in `Turn::finish` so `history.db` retains the cause.
- **Security & privacy:** All Pi error messages in `pi_decode::Turn`, startup stderr, and `prompt` rejections pass through `loopflow_harness::redact::sanitize_error_message` before entering events, stderr, logs, or SQLite (scrubbing leaked API keys / Bearer tokens in provider 401/OAuth error payloads). No auth storage, credential forwarding, outbound telemetry, server auth, or release/install paths change; `lf security-review` is not needed.

## What goes

- `rust/loopflow-execution/src/harness/pi.rs`: replace the `routing_failure`-only `Pi::classify_failure` stub, discard-only startup stderr wiring, and overloaded `"pi_disconnected"` on `extension_error` / malformed JSON.
- `rust/loopflow-execution/src/harness/README.md`: replace the stale `retries handled by Pi (classify_failure → None)` note on the Pi bullet.
- `rust/loopflow-execution/src/harness/conformance_tests.rs`: replace synthetic Pi refusal strings (`"Usage limit reached"`, `"Model is not available"`) with real recorded Pi provider payloads, and remove Pi from the non-transient-retry exclusion.
- **Exclusions (do not touch):** OpenCode / Antigravity transient classification (LOO-518), Pi multi-provider account/login management and `refusal_waits` keying (LOO-760), Pi `context_pi.mjs` extension (no changes needed), SQLite schema/migrations (none), Wire DTOs (none), Swift UI (none).

## Passes

### Pass 1: Record real Pi RPC traces and implement `pi_decode` classification + error settlement
- Add trimmed real Pi 1.3/1.12 RPC `.jsonl` traces under `rust/loopflow-harness/src/testdata/` (`pi_usage_limit.jsonl`, `pi_transient_retry_exhausted.jsonl`, `pi_auth_error.jsonl`, `pi_model_not_found.jsonl`, `pi_prose_not_error.jsonl`).
- Implement `pi_decode::error_code(message: &str) -> &'static str` with strict priority (`CredentialInvalidated` > `UsageLimit` > `ModelUnavailable` > `Capacity` > `RateLimit` > `Unavailable` > `Transport` > `"pi_model_error"`), line-scoped phrase matching, and structured HTTP-status matching.
- Update `pi_decode::Turn` to sanitize errors with `crate::redact::sanitize_error_message`, track `auto_retry_end { success: false, finalError }`, and emit one `ConversationEvent::Error` inside `settle()` when `status == Lifecycle::Failed` (right before `TurnCompleted`).
- Add thorough unit tests in `rust/loopflow-harness/src/pi_decode.rs` covering every recorded trace, multi-provider error format, retry recovery (zero spurious errors), and prose/unclassified non-matching.
- Verify: `cargo test -p loopflow-harness --lib pi_decode`.

### Pass 2: Wire `pi::Driver` startup/preflight/disconnect classification and `Pi::classify_failure`
- In `rust/loopflow-execution/src/harness/pi.rs`:
  - Capture bounded startup stderr lines (up to 4 KiB) in `Driver`, drain up to 1s on `get_state` exit, and classify startup failures (`Model "..." not found` / `Unknown provider` / ambiguous model → `ModelUnavailable`, `No models available` → `SignedOut`, timeout / crash without deterministic CLI error → `Transport`, extension/session errors → plain `Err`).
  - Classify `prompt` RPC rejections (`No API key...` → `SignedOut`, `Authentication failed...` → `CredentialInvalidated`, `Model not found...` → `ModelUnavailable`, RPC timeout/disconnect → `Transport`), record the sanitized error on `turn.finish(Lifecycle::Failed, Some(...))`, and wrap classified errors in `anyhow::Error::new(AgentFailure::...)`.
  - Split reader error codes: `"pi_extension_error"` for `extension_error`, `"pi_protocol_error"` for invalid JSON, `"pi_disconnected"` for real stream EOF/IO error; emit trailing `ConversationEvent::Error` only when no active turn already emitted it via `turn.finish`.
  - Update `Pi::classify_failure` to delegate to `pi_decode::error_code` + `SignedOut` missing-key check + `"pi_disconnected" => Transport` + non-routable Pi codes → `None`.
- Update `pi_tests.rs`, `conformance_tests.rs`, and `agent/mod.rs` (line 1627 test) to match real Pi payloads and new error codes.
- Verify: `cargo test -p loopflow-execution --lib harness::pi_tests` and `harness::conformance_tests::` and `agent::tests::`.

### Pass 3: End-to-end Graph fallthrough tests and docs
- Extend `rust/loopflow-execution/src/harness/testdata/pi_rpc.py` (or targeted fixtures in `rust/loopflow/tests/agent_tests.rs`) with real recorded Pi failure payloads (usage limit, revoked auth, missing API key, unknown `--model`, 529/503/disconnect, prose quoting limit phrases, unclassified error).
- Add integration tests in `rust/loopflow/tests/agent_tests.rs` proving:
  - Pi usage limit, revoked auth, missing key, and unavailable model move to the next configured agent (and record `fallback_reason` / refusal state cleanly).
  - Pi transient failure / `pi_disconnected` retries Pi in a fresh process and falls back when persistent without recording a usage refusal.
  - Pi assistant prose quoting usage-limit/503 text and unclassified errors (`content_filter`, `extension_error`) never trigger fallback.
- Update `rust/loopflow-execution/src/harness/README.md` and `docs/troubleshooting.md`.
- Run focused checks + `cargo fmt --check` + `scripts/check_repo_rules.py` / `scripts/check_architecture.py`.
