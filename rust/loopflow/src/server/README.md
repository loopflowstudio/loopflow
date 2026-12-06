# Client API Server

Authoritative operation schemas and wire examples live in `lf server describe --json`
(`tests/fixtures/dto/server_schema.json`, verified by `ServerProtocolTests`).

## Quick commands

```bash
lf server status
lf server describe --json
nc -U ~/.lf/machine.sock
```

## Process & supervision model

- One resident server per Machine (`~/.lf/machine.sock`); `machine.sock` stays stable across upgrades.
- macOS: SMAppService (`com.loopflow.server.plist`); Linux: systemd; private `LF_HOME` servers exit after 10 min idle.
- Terminal holders (`lf holder run`) run providers directly and outlive server
  restarts and upgrades. The server resolves the Session under its launch lock
  and keeps the data needed to settle its exit.

## Work read and Run admission

`work.get` and `run.admit` are the first operations speaking the target
`loopflow-model::contract` wire shapes:

```json
{"type":"request","id":"wg-1","operation":{"kind":"work.get","directory":"/repo","work":"LOO-12"},"select":null,"sender":null,"request_id":null}
```

`work.get` returns `WorkDetail` (`work`, root→leaf `lineage`, `brief`,
`memory`, `settings`, `comments`, `spend`). Its planning facts carry no local
path, Workspace, or Run. `lf work get --json` and `work.get` return the same
projection on the same Machine. Spend sums attributed turns for this Work and
its descendants. It uses live history on the answering Machine and cached
daily rollups from the Personal channel for other Machines. If local history is
unreadable, its last rollup is used when available. Cost is `null` when no
turn reported it, and `completeness: "partial"` when only some did.

```json
{"type":"request","id":"ra-1","operation":{"kind":"run.admit","directory":"/repo","request_id":"req-1","work":"LOO-12","graph":null,"from":null,"agent":null,"approve":false},"select":null,"sender":null,"request_id":null}
```

```json
{
  "request_id": "req-1",
  "work_id": "00000000-0000-4000-8000-000000000004",
  "workspace": {"id": "ws_…", "work_id": "00000000-0000-4000-8000-000000000004", "repository_id": "repo_…", "path": "/repo.record-run", "branch": "record-run", "base_commit": "bbbb…", "stack_parent_work_id": null, "stack_parent_branch": null, "pull_request": null, "landing": null, "ci_incident": null, "primary_run_id": "run_…", "ended_at": null},
  "run_id": "run_…",
  "state": "running",
  "sentence": "Running implement on code."
}
```

- **Lost-reply recovery.** `run.admit` records `{workspace_id, run_id}` in
  `creation_receipts` (`kind = "run.admit"`) under the body `request_id` and is
  never cached in `command_answers`. Retrying the exact request after a dropped
  connection or mid-placement crash returns the same `workspace` and `run_id`
  with live `state` and `sentence`, without creating a second checkout or Run.
  The envelope `request_id` only correlates the frame.
- **Conflicts and standing Runs.** Retrying the same `request_id` with any
  changed payload field returns `conflict` and mutates nothing. If a primary
  Run already stands on the Workspace, `run.admit` returns `conflict` naming
  that Run without advancing it. Continuing and `--from` stay on `task.run`
  until checkpoint replies land.
- **Receipt inspection.** `creation.get` recognizes `kind = "run.admit"`. If a
  Run admitted by an earlier receipt was later replaced, recovery reports
  `outcome_unknown` instead of replaying stale state.

## Steer delivery read

`steer.delivery` is a served-only `Read` (no CLI subcommand) that supports both
one-shot `request` and live `subscribe` frames:

```json
{"type":"subscribe","id":"sd-1","operation":{"kind":"steer.delivery","steer":"11111111-1111-4111-8111-111111111111","task":"LOO-12"},"select":null,"resume":null,"sender":null}
```

Each `reading` carries a `SteerDelivery` with a finished, non-empty `sentence`
matching `session.steer`'s `SteerReceipt.delivery.sentence`:

```json
{
  "reached": "owner",
  "runs_on": null,
  "sentence": "Saved 11111111-1111-4111-8111-111111111111 · \"LOO-12\" already received it",
  "sessions": [
    {
      "session": "session_00000000000000000000000000000001",
      "sentence": "\"LOO-12\" already received it"
    }
  ]
}
```

- `task` is required-nullable (`null` for local Session steers, or a Task ID to
  route to the Machine running that Task). When `task` is non-null, a live
  subscription follows Task moves and emits an `unavailable` frame naming the
  peer Machine on outage.
- Readings run with the server's held-terminal registry so idle wake/draft
  readiness matches `session.steer`, and emit a new `reading` when a
  database commit changes the delivery state (for example, from `is set to wake` to
  `already received it`). Unchanged readings are suppressed.

## Client contract invariants

- `session.open` sends startup updates as `progress` frames with the
  request ID, followed by a terminal ID or typed error. Repeating the same
  launch request recovers its terminal ID. The optional `settings` YAML mapping
  applies to the start this open causes. Every start uses the owning Machine
  server's environment.
- Never auto-retry `outcome_unknown` writes; distinguish creation receipts from transport IDs.
- Event sequence numbers are connection-local with no replay cursor: on a gap or reconnect, fetch a fresh baseline (`resume: null`).
- `select` is rejected on writes; local-only operations (`page.url`, `mobile.*`) are refused on remote/loopback carriers; routed operations never fall back locally.
- Loopback HTTP enforces `Host`/`Origin`/CSP/`no-store` and constant-time token comparison.
- iOS Simulator same-device pairing requires opt-in (`touch ~/.lf/mobile-same-device`).
