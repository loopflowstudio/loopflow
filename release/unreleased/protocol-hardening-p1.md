Update Desktop, iPhone, the CLI, and their Machine servers together to protocol
revision 30. This release adds `checkpoint.get`, required-nullable `machine`
pinning on `run.admit`, `creation.get`, and `checkpoint.reply`, atomic draft
fields on `session.reading.handoff` (`machine_id` on `SessionContinuity`),
local-socket-only authority on `server.diagnostics`, and per-page Loopback
capability grants for browser review pages. One additive SQLite migration adds
`creation_dispatches`; no manual data cleanup is required.
