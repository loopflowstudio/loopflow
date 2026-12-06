# Assumptions made in headless kickoff

1. **Rename the usage-limit code to `provider_usage_limit`; the request rate limit is `provider_rate_limit`.** (Concept review reversed the kickoff choice to keep `provider_rate_limited`.)
   The kept name would have put `provider_rate_limited:` (a usage limit) beside `provider_transient_rate_limit:` (a rate limit) in `lf work status` and the troubleshooting table. Nothing parses the stored prefix: `from_code` reads live events only, and no Swift or Python names the code. Reasons and history stored before the change keep the old prefix. The alternative passed over: keep `provider_rate_limited` and add `provider_transient_rate_limit`. Reversible; a string in five files.

2. **Walk `rungs` in order when transient retries are exhausted.**
   After a provider exhausts `TRANSIENT_RETRY_DELAYS` (4 retries: 2s, 5s, 15s, 30s), move to `rungs[rung + 1]` and reset `transient_failures = 0` (without entering `USAGE_LIMIT_WAITS`). Alternative passed over: skipping remaining models of the same provider on `Transport`/`Unavailable` (would skip a valid second model if no other provider is configured). Reversible.

3. **Drop `subscription_limit_text` substring matching for Codex only.**
   Codex app-server (0.142.5 through 0.174.0) sends typed `codexErrorInfo: "usageLimitExceeded"` on real usage limits, and `CodexDecoder` will also cover untyped failed turns accompanied by a `100%` `account/rateLimits/updated` snapshot. Claude, Pi, OpenCode, and Antigravity keep their existing text-based refusal classifiers because their CLIs can emit untyped refusal text. Reversible.

4. **A move after exhausted transient retries writes no `agent_limit_recoveries` row.**
   `lf machine login` reads every row there as a refusal and `lf machine login codex --refused` would pick a Machine that only lost its connection. The cost: `lf task status` does not say "went on under claude after: …" for a transient move; the graph log line and `lf.log` do. Giving status that sentence needs the row to say what kind of recovery it is (one column, one migration) — a separate outcome if wanted. Reversible.

5. **Keep channel EOF as defensive transport failure.**
   Real drivers retain a sender until shutdown, so this guard does not add an upstream retry path for Pi, OpenCode, or Antigravity.

6. **Keep an unrouted typed Codex error distinct from an untyped one.**
   Use `codex_typed_error` for typed causes without a retry or fallback, including connection variants with HTTP 401. If both used `codex_error`, the observed phrase `stream disconnected` would send a typed 401 back to retry. Both keep the original message. Reversible.

7. **Wait for `turn/completed` before classifying an untyped Codex error notification.**
   An untyped notification beside a full window is not yet evidence of a failed turn, and completion can name a typed cause. Retain the notification's message if the failed completion omits one. Typed notifications still report immediately. Reversible.

8. **An initialize rejection is a hard error, not a transport timeout.**
   The reader used to forward the RPC error to a queue that startup could not read, then time out waiting for initialization. Settle that request with its error so the new timeout classification cannot retry a rejected request. A closed connection without a response remains retryable.

9. **Keep preflight fallback recovery existing behavior.**
   `MachineAgents::for_prompt` records a rejected initial selection before there is a driver or an `AgentFailure`. Keep that record for Graph status and share the bounded move line. Runtime transient moves never write it.

10. **Use the real retry delays in one small Graph fixture.** A retry override would test a different path. Commit the fixture Graph and Skill before running it so Graph's post-step commit-message turn doesn't add a second set of provider launches.

11. **Only the matching thread RPC response settles headless startup.** Codex's thread response contains `thread.id`. A separate `thread/started` notification still records the thread if it arrives first, but does not release startup before the request reports success or rejection.

12. **Keep one retry schedule.** Focused tests capture waits through the existing callback, so they can exercise the production backoff without sleeping. Keep the real Graph fixture for log and refusal-record checks.

13. **Settle the interrupted turn at headless socket EOF.** Live QA showed that native history repairs an open turn on the next Codex resume, but cannot repair the last turn after a move to Claude. Record it as interrupted before reporting transport failure. Leave the native interactive teardown alone.
14. **Keep the live QA runs disposable.** Use the installed client logins without exporting credentials. Check true Codex quota and exact protocol rejections with focused fixtures instead of spending down a subscription or interfering with another Session.
15. **Model a missing native login as an explicit `initialize` rejection in the launch contract fixture.** Closing the socket means transport loss now, and the two Codex cases each spent the 52-second retry schedule proving the wrong behavior. Keep the real disconnect coverage in `agent_tests.rs`.
