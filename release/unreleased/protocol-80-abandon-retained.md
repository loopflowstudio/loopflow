# Update clients and servers together for protocol 80

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol 80 requires an exact match. Older clients receive
`incompatible` at handshake. No database migration is needed.

`work.abandon` replaces `cleaned` with the required field `retained`. It holds
`null` when cleanup finished or there was nothing to remove. Otherwise it holds
the warning shown by the CLI, Desktop, and Mobile for the selected Work.

`lf abandon` and `lf work abandon` print `<label>: canceled` on clean cancellation,
including unstarted Work. When cleanup fails, the CLI prints the warning on
stdout and the cause on stderr.
