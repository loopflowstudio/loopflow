Before this, a headless Pi step that hit a usage limit, a revoked key, or a rate limit could stop the step, or be lumped in with unrelated failures. A missing key on one Pi model could also block other models that never needed that key. Now Pi failures are classified from structured RPC errors, rejected prompts, and startup stderr, and they follow the same retry and fallback rules as Claude and Codex.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** [Classify Pi usage-limit and transient failures so Graph steps fall back and wait · LOO-1003](https://linear.app/loopflow/issue/LOO-1003/classify-pi-usage-limit-and-transient-failures-so-graph-steps-fall)
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

- Pi failures get explicit codes: `provider_usage_limit`, `provider_credential_invalidated`, `pi_signed_out`, `provider_model_unavailable`, `provider_rate_limit`, `provider_capacity`, `provider_unavailable`, `provider_transport`, `pi_disconnected`, `pi_protocol_error`, `pi_extension_error`, and `pi_model_error`. Classification reads error fields and stderr only, never assistant text.
- Transient failures retry the same agent after 2, 5, 15, and 30 seconds, then move on. Refusals use the existing usage-limit wait. Loopflow does not call `set_auto_retry`, because that rewrites `~/.pi/agent/settings.json`, so Pi's own internal retries stay as configured.
- A revoked or missing credential skips the remaining entries on the same upstream provider (`pi:provider/model` and `opencode:provider/model`). Entries on other upstream providers, such as `pi:openai/gpt-5` after `pi:anthropic/...`, still run.
- Pi startup reads stderr while waiting for `get_state`, so a model rejection that Pi prints before the RPC error is reported as that error.
- A Pi thread is recorded only once its session file exists. A failed first prompt is replayed on retry instead of resuming a file that was never written. Failed launches keep the harness-resolved thread, so a fallback resumes the file recorded for a bare UUID.
- Turn and launch errors are recorded and displayed through one path, so each failure is retained and shown once, followed by `TurnCompleted`.
- `docs/config.md`, `docs/subscriptions.md`, and `docs/troubleshooting.md` describe the new codes and upstream-provider skipping. The sentence saying Pi lacks cross-harness history transfer is removed.

## Limits and risks

- Classification matches known provider wording. A new wording falls through to an untyped error, which stops the step, until a pattern is added. Unknown Pi errors stop rather than guess.
- Pi's own retries run before Loopflow sees a failure, so a transient error can take longer than the Loopflow schedule suggests.
- Tests use recorded Pi RPC fixtures. They have not been run against live Pi providers.

## Model changes

None. The diff adds no migrations and changes no storage tables, columns, or storage functions.

## User interface changes

- Commands: None.
- Views: None.
- Docs: the three pages above.

## Post-merge checks

- In a Flow step with `agents` set to `pi:anthropic/...,pi:openai/...,claude`, exhaust or revoke the first key and confirm the step continues on the next upstream provider. The Run log should show the `pi_signed_out` or `provider_credential_invalidated` line, and `~/.lf/logs/lf.log` should show the classification.
- Confirm a Pi transient failure produces the 2, 5, 15, 30 second retries and no duplicate error in the Run log.

## Merge-queue CI repair

The Graph worker interrupt test intermittently lost Pi's interrupted turn receipt because the worker could exit before the stdout reader handled EOF. Pi now settles the open turn during signal cleanup, so the existing test can verify the receipt after exit without depending on reader scheduling.
