Update Desktop, iPhone, the CLI, and their Machine servers together to Protocol
v2 (revision 31 ships in the same release as the follow-up cutover to revision
32 so installed Machines, Desktop, and iPhone make one exact-match move). This
change unifies client RPCs under `<noun>.<verb>` names matching the CLI
(`work.*`, `workspace.*`, `run.*`, `session.*`, `steer.send`, `flow.*`,
`skill.*`, `memory.*`, `machine.*`, `config.*`, `server.*`, and
`server.mobile.*`), removes client `directory` parameters in favor of typed IDs
(`work_id`, `workspace_id`, `run_id`, `session_id`, `steer_id`), separates
envelope `idempotency_key` from body `creation_id` with explicit per-operation
replay rules, renames `WorkExecution.watching` to `attended` with crash-safe
`work.attend` receipts and `MachineState.read_at` owner fences, and drives
dispatch authority and `lf server describe --json` metadata from a single
checked operation catalog. One additive SQLite migration adds
`work_attend_receipts`; no manual data cleanup is required.

A client of its own moves these calls:

- `task.steer` and `session.steer` are `steer.send`.
- `graph.list`, `graph.run` and `graph.customize` are `flow.ls`, `flow.run` and
  `flow.customize`.
- `checkout.commit` and `checkout.sync` are `workspace.commit` and
  `workspace.sync`.
- `work.tree`, `work.get`, `work.open`, `checkpoint.reply`, `run.get` and
  `session.get` are `work.ls`, `work.show`, `work.attend`, `run.answer`,
  `run.show` and `session.show`.

A request with a property its operation does not take, or without a nullable one
it does, is refused.

Rebuild any review page made with `lf page build` before this release: the old page script sends `request_id`, which revision 31 refuses.
