# `RepositoryRegistration.launchable` requires protocol revision 51

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 51 (`x-revision: 51`,
`x-min-revision: 51`). Older clients receive `incompatible` at handshake. No
SQLite migration or manual cleanup is required.

Every `RepositoryRegistration` in `machine.state`, `machines.state`, and
`lf machine state --json` now carries a required, non-nullable `launchable`
boolean computed by the same checkout check used by `work.create` and
`run.admit`. Custom clients must decode `launchable` strictly (omitting it
fails decoding).

On Desktop and Mobile, the missing-checkout callout now hides when a live
report confirms `launchable: true` instead of `standing: "current"`. On
Loopflow Mobile, **New Work** reads destinations from the paired Machine’s
latest fleet reading instead of probing each repository on open, showing
unavailable checkouts greyed out with their verbatim reason and enabling
**Reconnect** only on live readings.
