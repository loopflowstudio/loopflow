# Update clients and servers together for protocol 70

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 70 requires an exact match
(`x-revision: 70`, `x-min-revision: 70`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `work.completion` adds a required `ending` field (`"complete"` or
  `"abandon"`). `"complete"` omits parents whose active PR is recorded as
  unmerged; `"abandon"` includes them so a parent with an open PR can still
  preview and settle its open children.
- `work.abandon` adds a required-nullable `children` field (`null` or
  `{ policy, seen }`), matching `work.complete`. The Machine checks `seen` and
  settles children inside the parent abandonment transaction, refusing with
  `conflict` (`data.reason = "open_children"`) and writing nothing when unseen
  open children exist. Children abandoned under an abandoned parent record
  `"parent Task abandoned"`.
- Loopflow Mobile previews open children before completing or abandoning a
  parent, names the direct children and move destination, sends `seen`, and
  reopens the dialog without posting a refusal Notice if `open_children`
  arrives mid-flight.
