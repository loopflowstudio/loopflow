### Update clients together for Review

Upgrade the Hub, spokes, Loopflow Desktop, Loopflow Mobile, the CLI and
connected Machine servers together to plan protocol v6 and server revision 45.
Older clients and peers receive `incompatible` until upgraded.

- Decode the required `open` boolean and `pages` array on each landed row in
  `work.review`. Use `work.review.page` on the same Machine to read a retained
  page and `work.review.pr` to request a missing summary on demand.
- Decode `merged_at` on every published PR in Review and planning rows.
  It holds Unix seconds or `null` when unknown. Review groups open merged Work
  ahead of completed Landed Work, newest merge first in each group. Completion
  time stands in for missing merge times on completed Work.
- Send `"follows": null` in `work.create` for ordinary Work. To link a follow-up
  to a landing, send `"follows": {"work_id": "<landed Work ID>", "kind": "follow_up"}`.
  Use `"kind": "revert"` for a revert. Both links sync through the Hub.

The store upgrade backfills known merge times and queues existing links for
sync, keeping the latest link per Work. Pending v5 uploads keep their sequence
and gain `"merged_at": null` on PRs so offline spokes can upgrade.
