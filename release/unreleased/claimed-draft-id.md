# Protocol revision 47 replaces `claimed_draft_revision` with `claimed_draft_id`

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 47 (`x-revision: 47`,
`x-min-revision: 47`). Older clients receive `incompatible`. No SQLite
migration or manual cleanup is required.

- `SessionContinuity.claimed_draft_revision` is replaced by the
  required-nullable key `claimed_draft_id`. On `steer.send`, the Machine clears
  the live draft and claim marker independently when their IDs match the
  sent draft. A returning device shows the same sent-draft notice whether
  or not the server restarted.
- Existing saved local Chat draft files carrying `confirmedRevision` load
  cleanly as unconfirmed without a warning; on the first reconnect after
  upgrade, a draft that was claimed or sent elsewhere keeps its text under a
  fresh draft ID rather than clearing automatically.
- Custom clients must read `claimed_draft_id` instead of
  `claimed_draft_revision`, skip relinquishment while holding that draft ID,
  and clear text only when their local copy is confirmed saved.
