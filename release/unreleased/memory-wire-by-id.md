# `memory.ls`, `memory.add`, and `memory.promote` address Work by ID in protocol revision 57

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 57 (`x-revision: 57`,
`x-min-revision: 57`). Older clients receive `incompatible` at handshake. No
SQLite migration is required.

Before rebuilding interactive Review pages, replace any `{"kind":…}` target
objects in `data-lf` with a Work address or ID. Use `work_id` for `memory.add`
and `target` for `memory.promote`. For an ambient target, omit the field to
save to the page's Work or promote one level up. Run `lf page build` so the
browser sends the new protocol revision.

For custom clients:

- `memory.ls` replaces `directory` and nested `args` with flat fields:
  `{ repository, work_id, local, retired }` (`RepositoryId`, `WorkId`, `bool`,
  `bool`), served from the Machine's registered plan even when the checkout
  folder is missing on disk.
- `memory.add` replaces `target` with `work_id` (`WorkId`):
  `{ repository, work_id, body }`.
- `memory.promote` replaces tagged `target` objects with a required-nullable
  `target` (`WorkId` or `null`, where `null` promotes one level up):
  `{ repository, id, target }`.
- A `work_id` or `target` outside `repository`, a changed repository selection,
  or a forwarded peer read/write whose `repository` does not match the peer's
  repository returns `invalid`. A removed or unknown registration returns
  `not_found` with reason `checkout_missing`.
