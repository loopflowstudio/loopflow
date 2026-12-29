# `memory.*` writes take `repository` in protocol revision 56

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 56 (`x-revision: 56`,
`x-min-revision: 56`). Older clients receive `incompatible` at handshake. No
SQLite migration is required.

Rebuild existing Review pages that contain `memory.*` action buttons with
`lf page build`. Pre-revision-56 pages stamp a Machine-local `directory` path on
`memory.*` operations and return `invalid` on click until rebuilt.

For custom clients:

- `memory.add`, `memory.edit`, `memory.promote`, and `memory.retire` replace
  `directory` with `repository` (`RepositoryId`), resolved on the serving
  Machine against its registered repository plan. Forwarded peer writes whose
  `repository` does not match the sender's repository return `invalid`.
- Compiled `#lf-page` stamps omit `directory`; browser loopback derives the
  checkout root and repository from the served file's canonical path on disk.
