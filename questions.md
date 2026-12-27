# Kickoff assumptions (headless)

1. **`PlanField::Follows(WorkFollows)` (omitted when absent) vs `Option<WorkFollows>` (always emitted):**
   Chose non-null `PlanField::Follows(WorkFollows)` on `PlanRecordKind::Work`, matching `PlanField::PullRequest(PublishedPullRequest)`. Follow-up/revert links are creation-time facts with no unlink operation; omitting the field when absent avoids sending `"follows": null` on every Work record and lets bootstrap preserve local v5 follow-ups on re-pairing via `preserve_follows`.

2. **Closed landing order in `work.review` when both `merged_at` and `planning_completed_at` exist:**
   Chose `COALESCE(synced merged_at, planning_completed_at_if_closed, 0)` under `(is_open DESC, rank DESC, id DESC)` so both open and completed landings sort consistently by merge time (newest merge first), with open landings staying pinned above completed ones and `planning_completed_at` serving as fallback for legacy merged PRs that lack `merged_at`.

3. **Frozen v5 `pull_request` page at upgrade (changed in concept review):**
   Convert instead of block. The migration adds `"merged_at": null` to a frozen v5 `pull_request` value and keeps its sequence, so a laptop that published a PR while the Hub was unreachable can still upgrade. The Hub answers a retried sequence from its saved receipt without re-applying, and the non-null backfill ships on the next sequence. The earlier choice (refuse the upgrade and ask for a v5 sync first) is kept here as the alternative; it needs the old build to still be installed.

4. Late evidence for a replaced PR stays on its local pull_requests row. Only refresh the published summary if the current merged PR still matches the number and URL, so an old observation cannot undo a later publication from another Machine.

5. Combined the two unreleased Review upgrade notes into work-follows-and-pr-merged-at.md because both describe the same revision 41 rollout.
