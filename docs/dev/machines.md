# Machines & Processes

## Boundary contracts

- A Machine is one OS user + one data directory (`LF_HOME`); its identity is stable while its SSH route is mutable.
- Reads are local by default with no implicit fan-out; peer observation grants no routing or execution authority.
- Wave→Machine placement is personal (never committed to the repo), selects future placement only, and never moves existing Tasks.
- Another Machine's ownership claim never locally cancels this Machine's open claim (report `superseded_by` and steer); when the later claimant unassigns, `superseded_by` clears and this Machine re-asserts its claim (and its Linear assignee on open Linear Tasks where the claim's person is known to Linear).
- Task execution never knows a Machine is rented; hard deadlines rely on provider TTL or on-host guardian, never the laptop. Owned machines are never deleted.

## One main Machine

- `~/.lf` is the main Machine; private `LF_HOME` instances never register launchd/systemd services and exit after 10 min idle.
- `~/.lf-machine/install` and `~/.lf/promotion.lock` paths are pinned because released entry gates and cron jobs depend on them.
- macOS uses `.Loopflow.app.noindex` to prevent Spotlight duplicate display names.
- Promotion refuses candidates whose migrations lag `~/.lf/loopflow.db`; `open_sqlite` tolerates additive supersets.
- The planning epoch is `PLAN_PROTOCOL_VERSION`. When pending migrations cross an epoch, promotion fences the prior server before the store advances (`server_fence` in `switch.json`, holding `machine.install-lock` and `machine.lock`), commits the candidate selection before starting the replacement server, and never revives the prior server once the store has crossed.
- If a promotion from v0.16.1 stops after the migration commits but before selection commits, run `lf install` to recover before starting the server. That prior release cannot read the fence in the receipt, so the receipt alone cannot block it from starting.
