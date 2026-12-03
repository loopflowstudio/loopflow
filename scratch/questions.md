# Reviewable choices made during kickoff (LOO-1225)

1. **Delete `lf pr reconcile` and switch `lf task complete` to `PrReadFreshness::Fresh` when `pr.phase() != PrPhase::Merged`.**
   - `reconcile_repository` has zero automated callers (`lf server`, Desktop, Graphs, Skills never invoke it).
   - Alternative passed over: keeping `lf pr reconcile` for manual/cron settlement.

2. **Collapse `lf pr open` into `lf pr publish --draft` and delete `ops/present.rs`.**
   - `lf pr open` differed from `publish` only by `draft: true` plus `open_url_checked` (which server `pr.open` skipped anyway). Browser opening moves to `gh pr view --web`.
   - Alternative passed over: removing draft PR creation entirely, or keeping `lf pr open` as a browser-launching verb.

3. **Collapse `lf pr arm` into bare `lf pr land` (`lf land`), keeping bare `lf land` alongside `lf land --wait-and-fix`.**
   - `lf pr arm` was identical to bare `lf pr land`. Bare `lf land` remains necessary so `ci-fix` (launched inside `--wait-and-fix`) can re-arm exact-head auto-merge and update `requested_head_sha` without spawning a second watcher.
   - Alternative passed over: making `lf land` always wait-and-fix (would require another non-watching command for `ci-fix`).

4. **Bump server protocol `REVISION` from `11` to `12`, keeping `MIN_REVISION = 10`.**
   - 8 operations are removed and `pr.publish` gains required `draft: bool`; Desktop/iOS never invoke any of them, so keeping `MIN_REVISION = 10` avoids forcing a simultaneous client upgrade while advertising the new schema.
   - Alternative passed over: bumping `MIN_REVISION` to `12`.
