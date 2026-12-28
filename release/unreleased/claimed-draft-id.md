# Protocol revision 47 replaces `claimed_draft_revision` with `claimed_draft_id`

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 47 (`x-revision: 47`,
`x-min-revision: 47`). Older clients receive `incompatible`. No SQLite
migration or manual cleanup is required.

Returning devices now show the same sent-draft notice whether or not the
Machine restarted. Older Chat drafts with `confirmedRevision` load as
unconfirmed. On first reconnect, Chat keeps their text under a new ID if
another device claimed or sent them.

Custom clients must decode `SessionContinuity.claimed_draft_id` as a required
key that accepts null. Ignore a matching marker while you hold the draft.
Otherwise clear only confirmed text and keep local edits under a new ID.
