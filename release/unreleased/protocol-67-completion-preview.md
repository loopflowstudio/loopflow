# Update clients and servers together for protocol 67

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 67 requires an exact match
(`x-revision: 67`, `x-min-revision: 67`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

- `work.completion` (`{ work_ids }`) is added as a one-shot local read
  (`Runs::Here`) returning `CompletionPreview` (`parents`, `descendants`,
  `all_merged`, `open_grandchildren`) so clients preview open children, rehome
  destinations, and merged-descendant state from the Machine.
- `work.complete` changes its required-nullable `children` field from a bare
  policy string to `ChildChoice`
  (`{ policy: "rehome" | "abandon", seen: WorkId[] | null }`). Passing a
  non-null `seen` list refuses atomically if any open child the policy would
  touch was not shown; passing `seen: null` answers for whatever is open.
- `work.complete` and `work.abandon` return `conflict` with
  `data: { "reason": "open_children" }` whenever open children are unhandled
  or unseen.
