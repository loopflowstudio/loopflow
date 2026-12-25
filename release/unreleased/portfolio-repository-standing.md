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

**Restarting off the tailnet.** Each Machine saves the last live reading from
every peer at `~/.lf/machines/<machine_id>/reading.json`. Restarting the server
— or running `lf machine state`, `lf ready`, or `lf work ls --all` with no
active subscriber — keeps previously read offline peers as `cached` and
preserves `set_aside` until they answer live again. A peer that has never
answered, an SSH identity mismatch, or an upgrade that changes `MachineState`
still reports `unreachable` (`set_aside: unknown`) until the peer answers live.
