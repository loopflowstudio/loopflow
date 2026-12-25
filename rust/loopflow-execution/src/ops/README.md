# Operations

`ops` holds the commands' work: Tasks, worktrees, PRs, Graph runs and planning
synchronization. Most modules explain themselves; this file documents the
contracts that span processes, crash boundaries, and shared request budgets.

## Workspace and Run admission

`run.admit` and hidden `lf work admit` recover a Run under a request ID.
`lf run` and `run.continue` can also continue a standing Run. Both paths use
`admit_workspace_and_run` to reserve the Workspace and save the primary Run.
`work.create --run` shares the same `admit_run_in` store writer.

```text
Phase A  validate Work, fingerprint the request, prepare Git placement (no DB write lock)
Phase B  one BEGIN IMMEDIATE commit: reserve task_checkouts, save task_graphs, write IDs-only receipt if requested
Phase C  realize Git worktree if absent, start the Graph if needed
```

- **No external I/O under the write lock.** Git ref/worktree calls and tracker
  fetches stay outside `BEGIN IMMEDIATE`. If a crash occurs after Phase B and
  before worktree creation or carrier launch, retrying the same `request_id`
  resumes Phase C without a second checkout or Run.
- **IDs-only results.** The `run.admit` receipt stores `{workspace_id, run_id}`
  as its result, never a reply snapshot. Retries project live `Workspace`,
  `RunState`, and `sentence` from SQLite. If the Run was replaced, recovery
  returns `outcome_unknown`. The receipt separately names the carrier that
  must register the Graph. Registration checks that carrier atomically, so
  a late child cannot start after recovery reattaches the Run.
- **Standing-Run policy.** `Refuse` (`run.admit`, hidden `lf work admit`) only
  returns a Run it created and rejects any standing primary Run with `conflict`.
  `Continue` (`lf run`, `run.continue`) preserves existing continue, `--from`,
  and auto-join semantics without writing a receipt.
- **Module seams (`OPS_SEAMS`).** `ops/work.rs` reads SQLite/model only (no
  `git/`, no `linear/`). `ops::task::admit_task_run` fetches unknown Work from
  the tracker only if no receipt exists, before `ops::run::admit` takes the
  request lock. Run admission resolves Work from the store and checks the
  receipt again under the lock. It never consults the tracker.

## Tracker queue

Every save a tracker carries leaves one `tracker_actions` row (storage
`sqlite/tracker_actions.rs`); `tracker/drain.rs` is the only code that sends
them, through the repository's tracker in `tracker.rs`.

```text
any save                  queue the action → one pass, the saved owner first
lf repo tracker           list unconfirmed actions: owner, kind, phase, error
lf work link sync ISSUE        drain that owner now, looking for lost replies at once
```

**Pass cost.** A pass sends at most 20 requests or runs 5 s, four owners at a
time. With nothing unconfirmed it sends none and builds no client. Only a queued
`create` builds the Team-validated Linear client; the repository's Team claim
is validated once per process (`ops/linear.rs`, `VALIDATED_TEAM_CLAIMS`), so
queued-response fixtures (`linear::test_server::spawn`) answer one Team
validation per repository, however many sends follow.

**Lost replies.** A send whose reply never came leaves its action `sent`.
Before anything else on that subject goes, a pass looks for it in the tracker,
at most once per `max(600, delta_fresh_secs())` seconds (`looked_at`): ten
minutes while the budget is healthy, one pacing interval while it is paced.
Linear comments and every link are sent again instead, since repeating them
cannot duplicate. `lf work link sync ISSUE` ignores the window.

**Deadline.** Each request has its own five-second deadline; the pass bound
counts requests, so one slow creation cannot starve every later owner. No scope
freshness check runs inside a send (`LinearClient::graphql` sends what it is
given); freshness belongs to work boundaries (`tracker_events::sync_scope`,
`team_current`).

Request accounting lives in `logs/linear-requests.jsonl` when
`logs.linear_requests` is on (`lf repo tracker --requests`).
