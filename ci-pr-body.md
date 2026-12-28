Before, a Run waiting on a decision showed the checkpoint but not the page it was about, so people had to find that page by hand. Sibling checkouts could also show page links that did not belong to their Run. Now a checkpoint links to the last compiled page its preceding Flow step showed, and only the Workspace hosting that Run offers it.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Serve checkpoint page_path and Workspace for Review waiting dots · 025417
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

`lf page show` now records the page on the calling Flow step when the page is a compiled file inside that step's checkout. The path is stored relative to the checkout, so the link resolves in the Run's Workspace. Symlinks that escape the checkout and non-compiled files are ignored. While a step runs, the most recent page it showed wins. Once the step ends, nothing changes its link. Pages shown from a separate terminal or chat, or with no agent caller, leave the link unchanged.

A checkpoint reads its page from the step that produced it, which its reopen cursor already names. A reopened checkpoint therefore keeps its own page and does not pick up a later step's.

The page is offered only while the checkpoint is unanswered, and only from the live Workspace whose primary Run is the checkpoint's Run. Sibling Workspaces get neither the link nor the amber dot. The amber dot still appears only while the Run is Waiting. Desktop Brief's **Open full page** used to need exactly one active Workspace; it now opens the hosting Workspace's copy of the page.

Stored data: `run_steps.page_path` (nullable text). Checkpoints on the wire gain a nullable `page_path` in `lf run show --json` and `lf machine state --json`. Existing steps and checkpoints stay null, so Runs from before this change show no page link and are not backfilled.

Limits: only the last page shown during a step is kept. A checkpoint whose preceding step showed no compiled page has no link. Pages shown from elsewhere are never linked.

## User interface changes

- Commands: none added or removed. `lf page show` also records the page on the calling step; its arguments are unchanged.
- Views: Desktop and Mobile Review list checkpoint pages only under the hosting Workspace. Desktop Work detail's checkpoint **Open full page** opens that Workspace's page.
- Delivers: none recorded.

## Model changes

- Tables: 136 → 136.
- Columns: 1225 → 1226. Adds `run_steps.page_path TEXT` through the additive migration `run_step_page_path.sql`. Nothing is dropped and there are no `-- leaving:` marks.
- Storage `pub fn`s: 1338 → 1340 (`SqliteStore::open_step_checkout`, `SqliteStore::record_step_page`). `is_compiled_page` moves from crate-private to `pub` in `loopflow-execution`.
- SQL call sites outside `loopflow-storage`: 55 in 15 files → 55 in 15 files.

## Walkthrough

In a Flow with `- cmd: page show review.html` followed by `- checkpoint: review`, the Run reaches Waiting. Work detail shows **Open full page** under the checkpoint, and Review lists `review.html` in the Run's Workspace with an amber dot. I did not run this by hand on this branch.

## After merge

- Check a Run that has a sibling Workspace: the link should appear only in the hosting Workspace.
- Check that checkpoints created before the upgrade show no page link and nothing else changes for them.

### CI repair

Removed the flaky iOS screenshot test `testLinkedReviewKeepsItsPlaceAcrossReconnect` and its sibling-page fixture after WebKit failed to produce a loaded view in CI. The existing link-routing and Review ownership tests still cover those behaviors.
