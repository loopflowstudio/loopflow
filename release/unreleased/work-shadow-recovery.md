Machines that read a unified-Work hub before upgrading can carry placeholder
Work shadows that block the schema upgrade. Run `lf install`, then exchange
with the hub in each affected repository:

```text
$ lf install
$ lf work sync
nothing unsent
$ lf repo tracker
Hub mini.
```

`lf install` tests the repair on a copy of the store first, backs up
`~/.lf/loopflow.db`, removes only verified shadows, and keeps existing Tasks,
parent links, and unsent local edits. It resets only the affected repository's
hub cursor to the start; other repositories and unaffected Machines upgrade
without resetting their cursor.

If a colliding row holds local Task data or references that cannot be verified
as a shadow, `lf install` refuses the upgrade before modifying the store,
prints each conflicting Work ID and reason, and leaves the installed `lf`
working so the row can be reconciled first.

After a clean upgrade, the first exchange (`lf work sync` or background server
sync) re-reads that repository's plan from the hub from the start and holds
local uploads until the final page commits cleanly. Unsent local edits take
precedence during replay and upload once the replay finishes. If the hub is
unreachable or a replayed record is refused, uploads stay held across restarts
and `lf repo tracker` shows the pending count and any `not taken` reason.
