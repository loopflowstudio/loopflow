# Kickoff assumptions (headless)

1. **`PlanField::Follows(WorkFollows)` (omitted when absent) vs `Option<WorkFollows>` (always emitted):**
   Chose non-null `PlanField::Follows(WorkFollows)` on `PlanRecordKind::Work`, matching `PlanField::PullRequest(PublishedPullRequest)`. Follow-up/revert links are creation-time facts with no unlink operation; omitting the field when absent avoids sending `"follows": null` on every Work record and lets bootstrap preserve local v5 follow-ups on re-pairing via `preserve_follows`.

2. **Closed landing order in `work.review` when both `merged_at` and `planning_completed_at` exist:**
   Chose `COALESCE(synced merged_at, planning_completed_at_if_closed, 0)` under `(is_open DESC, rank DESC, id DESC)` so both open and completed landings sort consistently by merge time (newest merge first), with open landings staying pinned above completed ones and `planning_completed_at` serving as fallback for legacy merged PRs that lack `merged_at`.

3. **v5 → v6 upgrade check for frozen `plan_outgoing.page`:**
   Chose to block preview/upgrade in `check_pending_plan_sync` only when a non-null `plan_outgoing.page` carries a v5 `pull_request` field lacking `merged_at` (or unreadable JSON), rather than blocking every non-null `plan_outgoing.page`. Unrelated frozen pages (`title`, `description`, etc.) have unchanged wire shapes and continue upgrading intact with their original sequence.
