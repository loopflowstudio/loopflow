# Update clients and servers together for protocol 67

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 67 requires an exact match
(`x-revision: 67`, `x-min-revision: 67`). Older clients receive `incompatible`
at handshake. No SQLite migration or manual cleanup is required.

Clients can preview open children and move destinations with
`work.completion { work_ids }`, which omits parents whose recorded active PR
has not merged. In `work.complete`, replace a bare `children` policy string
with `{ policy, seen }`. Send the preview’s `descendants` as `seen` to guard
the choice or `null` to accept whatever is open. Keep sending `children: null`
for no choice.

`work.complete` reconciles a published unmerged PR before checking `children`,
returning a plain `conflict` for a parent with open children instead of asking
about them. `work.complete` and `work.abandon` now identify unhandled open
children with `conflict` and `data.reason = "open_children"`. Preview the
refused Works again before retrying.
