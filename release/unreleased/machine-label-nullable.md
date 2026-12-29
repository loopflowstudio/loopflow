# Nullable `MachineReading.label` requires protocol revision 56

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 56 (`x-revision: 56`,
`x-min-revision: 56`). Older clients receive `incompatible` at handshake. No
SQLite migration or manual cleanup is required.

`MachineReading.label` in `machines.state`, `lf machine state --json`, and
`lf ready --json` is now required-nullable (`string | null`). Unnamed Machines
send `"label": null` instead of a raw `MachineId` (`home_…`), and omitting the
`"label"` key fails decoding. Custom clients reading `machines.state` must
handle `null` labels.

Plain `lf machine state` and `lf ready` print `this Machine` for an unnamed
local Machine and `another Machine` for an unnamed peer. `SetAside` sentences
and `lf work ls --all` collapse unnamed peers to `another Machine` (one) or
`<n> other Machines` (two or more). `lf machine ls` continues to show raw IDs
for administrative targeting.
