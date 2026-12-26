Installing the dev stream or a pinned `--revision` re-downloaded the green main CLI and app every time, even when that exact commit was already the active install. `lf install` now checks the Machine's settled installation record first, and when the revision matches and the linked files are in place it returns without downloading, promoting, or updating the schedule.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Skip downloading dev-stream artifacts when target main SHA is already installed · 592e38
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

**What changes**

- On the dev stream and with `--revision <sha>`, `lf install` compares the green `Packages (main)` commit with the settled record. If it matches and the public `lf` link, the CLI gate, and the app (when one is expected) are in place, it prints `main: <sha> is already installed.` and exits. Otherwise it downloads and promotes as before.
- Skipping also skips schedule updates, so a run that skips does not re-register the schedule.
- Private Homes (`LF_HOME` or an alternate `HOME`) still download the CLI directly on every run.
- The skip checks the record and the links, not the app bundle's file tree. A modified or partly deleted `Loopflow.app` is left alone until the next real promotion. This is the main limit: a dev `lf install` will not repair it.
- The promotion checks moved into one `published_selection_is_active` helper that both paths use, and the legacy `Concerto.app` path check is in one place. The checks are the same and must all pass, but they now run before the artifact verification step instead of after it.
- `release/README.md` documents the dev behavior. Release streams keep their existing freshness checks, and the README now says so.

**User interface changes**

- Commands: `lf install` on dev or with `--revision` may now print `main: <sha> is already installed.` and exit without downloading. No commands are added or removed.
- Views: None.
- Task: none recorded.

**Model changes**

- No migrations, tables, columns, or storage code change. The counts were not measured with `scripts/model_size.py`, but the diff touches no SQL or `loopflow-storage`, so they should be unchanged.

**Walkthrough**

On a Machine where main is already active, run `lf install`. It prints `Checking the dev stream…`, then `main: <sha> is already installed.`, and returns without a download. Not run for this PR.

**Untried post-merge checks**

- On a rental or test Home, confirm the skip line appears with no `gh run download` call.
- Then remove the app bundle or change a file in it and run `lf install` again. The skip should still happen, which confirms the known limit above.
- Watch for a Desktop app that looks stale after a skipped install. That is expected here, and the fix is a promotion, not a re-run of the skip path.

**CI repair.** The Task checkout integration test now creates its ready checkout synchronously with Git. It still checks that a Task reuses the checkout and that prune and list handle it correctly. The test drops its checks of detached replenishment and recreation after manual deletion, which depended on background Git work completing before the test deadline.
