# Open choices & assumptions (LOO-1095 kickoff)

- **Scope of `relay::attach_with_terminal` hardening:** Included handling `ended_exit` and `registry::Waiting` on initial terminal connect alongside the core `observe_exit` + `reap_in` + `lifetime::Client` fix so a fast-exiting `fail-terminal` or `close-terminal` cannot flake on a loaded CI runner that stalls >2 s between `session.open` and `registry::connect`. Easily reversible if we want initial connect to stay untouched.
- **Restored test assertion strength:** Planned to assert exact exit code `24` and `"codex exited with 24."` (checking stdout+stderr as `codex_startup_failures_preserve_input_and_allow_reconnect` does) in addition to the original `!output.status.success()` and `!stderr.contains("before submitting")` checks.
AgentProcessState.session_id was String on this checkout. Use LfSessionId at row decode so recovery can pass it directly to the registry.
Assume each settled exit has at most one line, since a recorded move supersedes a provider failure. Keep the notice as text until settlement.
