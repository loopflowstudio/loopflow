# Update clients and servers together for protocol 70

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 70 requires an exact match
(`x-revision: 70`, `x-min-revision: 70`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `work.completion` requires `ending` (`"complete"` or `"abandon"`). Only
  completion skips parents with an unmerged PR.
- `work.abandon` requires `children` (`null` or `{ policy, seen }`), matching
  `work.complete`. Both settle the parent and children atomically. Children
  abandoned with a canceled parent now record `"parent Task abandoned"`.
- Loopflow Mobile previews open children for both actions. If a new child
  blocks the write (`conflict` with `data.reason = "open_children"`), Mobile
  checks again and shows the updated choices.
