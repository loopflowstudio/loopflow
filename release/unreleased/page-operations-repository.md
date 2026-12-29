# `memory.*` writes take `repository` in protocol revision 56

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 56 (`x-revision: 56`,
`x-min-revision: 56`). Older clients receive `incompatible` at handshake. No
SQLite migration is required.

Run `lf page build` again for interactive browser pages. The browser sends
the revision stored at build time, so older pages cannot connect to the
updated server. On Desktop and Mobile, rebuild pages with `memory.*` buttons.
The server rejects older buttons that send a Machine-local `directory` path.

For custom clients:

- `memory.add`, `memory.edit`, `memory.promote`, and `memory.retire` replace
  `directory` with `repository` (`RepositoryId`), resolved on the serving
  Machine against its registered repository plan. Forwarded peer writes whose
  `repository` does not match the sender's repository return `invalid`.
- Compiled `#lf-page` stamps omit `directory`; browser loopback derives the
  checkout root and repository from the served file's canonical path on disk.
