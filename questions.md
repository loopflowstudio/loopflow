# LOO-1003 Headless Assumptions

1. **Transient retry budget on Pi (no new `provider_retried` flag):**
   - Pi internally retries transient errors up to 3 times (~14s default) before emitting `agent_settled`, and its `set_auto_retry` RPC command mutates global `~/.pi/agent/settings.json` on disk (so `lf` cannot disable it).
   - **Assumption:** Let `lf` run its standard `TRANSIENT_RETRY_DELAYS` (2s, 5s, 15s, 30s) in fresh Pi processes after Pi settles a transient failure, matching Codex (which also retries internally on `willRetry: true`). This avoids adding a `provider_retried` flag to `AgentProcessResult` / `_run_with_retries`, recovers from stale connections and brief outages on single-agent Pi runs, and caps worst-case fallback time at ~2m. Easily reversible if 2m proves too slow in practice.

2. **`SignedOut` vs `CredentialInvalidated` for missing API keys, and Google 429 `RESOURCE_EXHAUSTED`:**
   - **Assumption:** Classify `"No API key found for ..."` / `"No API key for ..."` / `"No models available"` as `AgentFailure::SignedOut` (immediate skip to the next provider without waiting 1m + 5m, matching signed-out Claude/Codex), while HTTP 401 (`authentication_error`, `invalid_api_key`), Google 400 `API_KEY_INVALID`, and OAuth `"Authentication failed for ..."` classify as `AgentFailure::CredentialInvalidated` (1m + 5m refusal wait before moving on).
   - **Assumption:** Classify bare Google 429 `RESOURCE_EXHAUSTED` (without explicit `quota exceeded` / `Monthly ... allowance reached` wording) as `AgentFailure::RateLimit` (matching Pi's own `RETRYABLE_PROVIDER_ERROR_PATTERN` vs `NON_RETRYABLE_PROVIDER_LIMIT_ERROR_PATTERN`), and explicit quota/allowance exhaustion as `AgentFailure::UsageLimit`. Both are single-line changes if live usage shows otherwise.

3. The saved probe has failure RPC events only. The successful answer quoting errors in pi_prose_not_error.jsonl is synthetic. The failure traces retain the probe's provider text and omit timestamps, usage and other unrelated fields.

4. For Pi and OpenCode, unqualified models share one unknown credential within their harness. An explicitly named upstream remains eligible after an unqualified model fails. A specific RPC error takes precedence over startup stderr warnings, which supply the cause when Pi disconnects before get_state answers.
