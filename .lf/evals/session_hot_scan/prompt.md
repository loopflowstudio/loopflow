Every Session read (`lf session list`, served `session.list`, Desktop's board) first collects what it must ask the OS about plus the deadlines when quiet agents turn available.

On a real store with ~22,000 historical Sessions and ~20,000 `session_activity` rows but only ~35 running agents, that projection-input step takes >5 ms because it scans all of `session_activity` and visits every open Session twice per read. It also probes/schedules wakeups for agents whose end is already recorded.

Fix the all-Sessions projection-input read so that:
- It scales with currently running (unended) agents rather than historical `session_activity` or all open Sessions, without adding a write-amplifying index on `session_activity(observed_at)`.
- Agents whose end is recorded read as Dead from their row instead of being probed or scheduling availability wakeups.
- Quiet-availability deadlines and availability checks agree on the same rows.
- `session_activity` is protected against full table scans in the query-plan suite.
- No Session reads differently for callers.
