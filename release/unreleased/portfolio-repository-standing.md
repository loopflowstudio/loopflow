# Repository visibility across Machines

Update Loopflow Desktop, Loopflow Mobile, the CLI and every connected Machine
server together. Protocol revision 37 requires an exact match. Older clients
receive `incompatible`.

**Update scripts that read Machine state.** `lf machine state --json` and
`lf ready --json` now return a `FleetState` object with `machines` and
`set_aside`. In `jq`, change `.[]` to `.machines[]`. Each Machine reports its
registered checkouts in `reading.value.repositories`.

Desktop Projects, the sidebar, ⌘K, Chat `#` completions and Mobile's Work list
omit repositories the fleet has set aside. Find them in **Portfolio → All
records** or at the end of `lf work ls --all`, with each Machine's reasons.
Use `lf work ls --all --json` for the saved tree without waiting on peers.

**Restarting off the tailnet.** Loopflow saves the last live reading from
each peer. Repositories stay set aside across restarts while a peer is
offline. If a reading is missing, incompatible after an upgrade, or rejected
because the SSH route reaches a different Machine, all repositories reappear.
