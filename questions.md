# Assumptions made in headless kickoff

1. **Keep `"provider_rate_limited"` as the wire/history code for `AgentFailure::UsageLimit`.**
   Renaming it to `"provider_usage_limit"` would break existing `docs/troubleshooting.md` prefixes, Claude's emitter, stored `agent_limit_recoveries` history, and test assertions. Instead, keep `"provider_rate_limited"` for `UsageLimit` and add distinct `"provider_transient_rate_limit"`, `"provider_unavailable"`, and `"provider_transport"` codes for transient failures. Reversible if a broader rename is desired later.

2. **Walk `rungs` in order when transient retries are exhausted.**
   After a provider exhausts `TRANSIENT_RETRY_DELAYS` (4 retries: 2s, 5s, 15s, 30s), move to `rungs[rung + 1]` and reset `transient_failures = 0` (without entering `USAGE_LIMIT_WAITS`). Alternative passed over: skipping remaining models of the same provider on `Transport`/`Unavailable` (would skip a valid second model if no other provider is configured). Reversible.

3. **Drop `subscription_limit_text` substring matching for Codex only.**
   Codex app-server (0.142.5 through 0.174.0) sends typed `codexErrorInfo: "usageLimitExceeded"` on real usage limits, and `CodexDecoder` will also cover untyped failed turns accompanied by a `100%` `account/rateLimits/updated` snapshot. Claude, Pi, OpenCode, and Antigravity keep their existing text-based refusal classifiers because their CLIs can emit untyped refusal text. Reversible.
