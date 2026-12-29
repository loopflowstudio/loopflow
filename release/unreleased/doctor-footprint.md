Update Loopflow Desktop, Loopflow Mobile, the CLI, and Machine servers together.
Protocol revision 53 requires an exact match. `machine.doctor` and
`lf doctor --json` now include a required `footprint` object with allocated
bytes for stores, WAL files, migration backups, Session captures, and binaries.
The check warns above 10 GiB or when the scan is incomplete. Use
`lf doctor --disk` to inspect checkouts and build output.
