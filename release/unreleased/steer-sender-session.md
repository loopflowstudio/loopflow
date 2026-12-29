# `steer.send` `sender_session_id` requires protocol revision 54

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 54 (`x-revision: 54`,
`x-min-revision: 54`). Older clients receive `incompatible` at handshake.

`steer.send` now carries a required-nullable `sender_session_id` (`LfSessionId`
or `null`). Clients outside a Session (including Desktop, Mobile, and browser
review pages) send `null`. The SQLite migration adds nullable
`steers.sender_session_id` and is safe under running older `lf` builds.
