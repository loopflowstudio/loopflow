# `RepositoryRegistration.launchable` requires protocol revision 51

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 51 (`x-revision: 51`,
`x-min-revision: 51`). Older clients receive `incompatible` at handshake. No
SQLite migration or manual cleanup is required.

Custom clients must decode the required boolean `RepositoryRegistration.launchable`
in `machine.state`, `machines.state`, and `lf machine state --json`. It reports
whether the checkout passes the launch check used by `work.create` and
`run.admit`.

Desktop and Mobile clear a missing-checkout warning when a live report
confirms `launchable: true`. Mobile **New Work** opens from the paired
Machine’s latest reading and shows why each unavailable checkout is greyed
out. **Reconnect** requires a live reading.
