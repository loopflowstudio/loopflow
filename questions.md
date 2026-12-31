# 24ab2c — open questions and assumptions

## Assumed (reversible; say so if wrong)

1. **Replace, not add.** The brief says "Add … endpoints". The plan retires
   `work.diff`/`work.changes` in the same protocol bump, following protocols 63
   and 65 for files. Fallback if the CLI seam (slice 1) is costly: keep
   `work.*` for `lf work diff` only and file its removal as a Task. That
   fallback forces either twin reply types or a nullable `work_id`.
2. **Replies carry no identity.** `identifier` and `work_id` are dropped and no
   `workspace_id` is echoed. No Swift reader uses them; scripts reading
   `lf work diff --json` lose two keys.
3. **Unbound Workspace pages get the Changes mode.** The brief names the turn
   card and "open Changes"; opening Changes on an unbound page needs the mode to
   exist there, so it shows on the strip for every page with a checkout.
4. **Notes stay Work-only.** Line notes in Changes and on cards need a review
   queue, which is keyed by Work. Unbound checkouts are read-only diffs.

## Open

1. **A Work with several live Workspaces on one Machine.** `lf work diff`
   takes the first row today. Plan keeps that. Should it refuse and list them,
   or prefer the one containing the cwd?
2. **Expired snapshots.** After 64 captures or 14 days a card's OIDs are gone
   and the card shows Git's raw `rev-parse` error. Worth a `not_found` with a
   reason the card can word as "This snapshot expired"? Not in this plan.
3. **`parent` equality.** The plan reads `parent` from
   `workspaces.base_commit`; `work.diff` read `tasks.base_commit`. Not verified
   that they always agree for a bound Workspace. Slice 2 should assert it on a
   real store copy before deleting the old path.
4. **Ordering with 03042e.** It changes `WorkDetailView.changes` Machine
   defaulting for Session pages. Whichever lands second rebases a few lines.
