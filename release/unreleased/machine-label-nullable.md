# Nullable `MachineReading.label` requires protocol revision 57

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Revision 57 requires an exact match. Older clients receive
`incompatible` at handshake. No SQLite migration or manual cleanup is required.

Clients of `machines.state`, `lf machine state --json`, and `lf ready --json`
must accept `"label": null` for unnamed Machines. The key remains required.
Use `machine` for the ID. In the CLI, `lf machine ls` still shows IDs for
administrative commands.
