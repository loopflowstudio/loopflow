# `Work.kind` on the wire requires protocol revision 50

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 50 (`x-revision: 50`,
`x-min-revision: 50`). Older clients receive `incompatible` at handshake. No
SQLite migration or manual cleanup is required.

Every `Work` object in `work.ls`, `work.show`, `lf work ls --all --json`, and
`lf work show --json` now carries a required, non-nullable `kind` field
(`personal_root`, `repository`, `area`, or `task`). Custom clients must decode
`kind` strictly (omitting it or receiving an unknown value fails decoding).

In Desktop **Settings → Project & Wave Config**, **Applies to → Waves** now
includes childless local Areas/Waves alongside tracker Projects and open parent
Work with open children, while keeping childless Tasks excluded.
