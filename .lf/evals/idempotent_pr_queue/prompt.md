Every push or refresh of a Task's pull request re-queues a Linear PR link action, even when Linear already shows that PR in the same state (such as Open or Merged). That causes unnecessary tracker writes and slow drains that delay unrelated work.

Make PR link queueing idempotent by PR state at the single owner (`enqueue_pr_link`):
- Re-queueing the same PR (same number and state) when a link action for it is already queued, sent, or confirmed should reuse that existing action without queueing a new one.
- Transitioning to a new state (e.g. Open → Merged) must still queue a new link action.
- A link that previously failed to send should still be re-queued on retry.
- Remove caller-side skip flags (such as `linked_open` in `attach_task_github_pr`) so callers don't maintain a second copy of link state.
