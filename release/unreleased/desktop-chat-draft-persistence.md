### Update clients together for persistent Chat drafts

Update Loopflow Desktop, Loopflow Mobile, the CLI, and connected Machine
servers together to protocol revision 44. Existing iPhone draft files load
as-is. No SQLite migration or manual cleanup is required.

Custom clients must preserve `SessionDraft.id` across claims, include
`draft_id` on saves and handoffs (`null` for empty or omitted text), and use
the same ID as the `steer.send` idempotency key.
