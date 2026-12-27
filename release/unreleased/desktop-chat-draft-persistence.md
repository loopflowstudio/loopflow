### Update clients together for persistent Chat drafts

Update Loopflow Desktop, Loopflow Mobile, the CLI, and connected Machine
servers together to protocol revision 42. `SessionDraft` now carries a required
`id`, and `session.draft.set` and `session.reading.handoff` carry a required
nullable `draft_id` (non-null whenever draft text is non-empty, `null` when
clearing or omitting a draft).

Clients pass `draft_id` as the `steer.send` envelope `idempotency_key`. Already
admitted draft IDs return `conflict` (`data.reason: "draft_sent"`) on draft
writes and `invalid` (`data.reason: "idempotency_conflict"`) on conflicting
steers. No SQLite migration or manual cleanup is required; existing iPhone draft
files load as-is.
