Update Desktop, iPhone, the CLI, and their Machine servers together to Protocol
v2 (exact-match revision 32: `x-revision: 32`, `x-min-revision: 32`; clients on
revision 31 or earlier receive `incompatible`). This release unifies client RPCs
under `<noun>.<verb>` names matching the CLI (`work.*`, `workspace.*`, `run.*`,
`session.*`, `steer.*`, `flow.*`, `skill.*`, `memory.*`, `machine.*`, `config.*`,
`server.*`, and `server.mobile.*`), deletes all ~75 legacy wire RPCs, removes
client `directory` parameters in favor of typed IDs (`work_id`, `workspace_id`,
`run_id`, `session_id`, `steer_id`), and drops `select` and `sender` from client
`request` and `subscribe` frames (`sender` moves onto SSH peer-only
`peer_request` / `peer_subscribe` frames, and `--select` stays at the CLI output
edge).

Every Session-, Run-, and Steer-addressed operation (`session.*`, `run.show`,
`steer.{get,retract}`) now carries its typed ID inline alongside
required-nullable `work_id` and `machine` (`run.pause` and `run.answer` stay
Work-addressed). Frame `id`, envelope `idempotency_key`, and body `creation_id`
follow explicit per-operation replay rules, `WorkExecution.watching` is renamed
to `attended` with crash-safe `work.attend` receipts and `MachineState.read_at`
owner fences, `run.answer` makes `generation` optional (atomic CAS by default,
exact-generation fence when passed; `addressee` is routing-only and
`answered_by` is provenance-only), and a single checked operation catalog drives
dispatch authority, routing (`x-runs`), and `lf server describe --json`
metadata. One additive SQLite migration adds `work_attend_receipts`; no manual
data cleanup is required.

The iPhone's saved New Task drafts and unconfirmed requests from the previous
build are not carried over: they named a checkout path that `work.create` does
not take. Open or check them before updating.

Custom clients must move off removed legacy operations:

- `task.steer` and `session.steer` are `steer.send`.
- `run.continue` (`{ work_id, flow, from, agent, machine }`) continues a standing
  Run or restarts it from a step.
- `task.auto.on` and `task.auto.off` are `work.auto` (`{ work_id, auto, reason, machine }`).
- `task.changes`, `task.diff`, `task.file`, `task.files*`, and `task.shell.*` are `work.changes`, `work.diff`, `workspace.file.*`, `workspace.files.*`, and `workspace.shell.*`.
- `task.{detail,get,status,list,create,update,complete,reopen,abandon,claim,unassign,move,run,pause}` are `work.*` and `run.*`.
- `graph.list`, `graph.run`, `graph.customize`, and `graph.run.get` are `flow.ls`, `flow.run`, `flow.customize`, and `run.show`.
- `checkout.commit` and `checkout.sync` are `workspace.commit` and `workspace.sync`.
- `work.tree`, `work.get`, `work.open`, `checkpoint.reply`, `run.get`, and `session.get` are `work.ls`, `work.show`, `work.attend`, `run.answer`, `run.show`, and `session.show`.
- `config.scope` and `config.promote` replace `wave` with `work_id`; `config.settings`, `desktop.*`, `view.select`, `wave.*`, `plan.list`, `plan.board`, `sync.status`, `machine.self`, `machine.status`, and legacy `session.{list,card,history*,usage,retention,resume,new,move,switch}` are removed.

Subscriptions send no `event` messages: `task.shipped`, `task.steer` and
`graph.step_finished` are removed. Read the current state from the subscribed
reading.

A `session.ls` subscription with a `work_id` now reads from the Machine that
runs the Work, as the request does. It previously listed only this Machine's
Sessions.

A request with a property its operation does not take (including `select` or
`sender` on `request` / `subscribe`), or missing a required-nullable property,
is refused with `invalid`.

Rebuild any review page made with `lf page build` before this release: older
page scripts speak an incompatible protocol revision and send dropped envelope
fields (`request_id`, `select`, `sender`).
