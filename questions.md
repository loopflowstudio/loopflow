# LOO-1302 Kickoff Assumptions & Passed-Over Options

1. **Keeping `planning_refresh_lock`:**
   - *Choice:* Keep `ops/linear.rs::planning_refresh_lock`.
   - *Why:* The brief said "dropping `planning_refresh_lock` if nothing else needs it." Probing all callers of `resolve_planning_token` / `renewed_planning_token` showed that concurrent async tasks inside the Machine server (`watch_trackers`, `watch_owned_work`, `boundary::turn_end`, `after_reply`, `tracker.sync`) AND cross-process callers (`machine/credentials.rs::renewed_planning_token`, `lf repo tracker connect`, CLI `sync_after_save`, Graph `watch_owned_work`) still rotate single-use OAuth refresh tokens against the same store. Dropping the lock would risk burning refresh grants.

2. **Requiring a running Machine server for CLI `lf work link sync` on tracker-bound hubs (no in-process CLI fallback):**
   - *Choice:* Mirror `ops/plan_hub.rs::sync`: when a hub repository has a configured tracker and an existing store, CLI `lf work link sync` dials the local Machine server via `ServerOperation::TrackerSync` and fails with an actionable error (`only the Machine server syncs with the tracker; run lf server status or lf server start`) if the server is stopped. Fresh homes (no `loopflow.db`), corrupt stores, and repositories without a local tracker still resolve before dialing the server so PR #2259's fresh-home behavior and offline single-Machine use stay intact.
   - *Passed over:* Silent in-process fallback when the socket is absent (reintroduces dual tracker clients whenever the server restarts or is slow) and auto-spawning `lf server` on every CLI sync (differs from `plan_hub::sync` and would spin up background servers in unit/CLI tests unexpectedly).

3. **Adding local-only `ServerOperation::TrackerSync` instead of modifying public `Write::WorkLinkSync`:**
   - *Choice:* Add `ServerOperation::TrackerSync` (`Callers::LOCAL`, `Audience::Internal`) with `TrackerSyncTarget::Work { selector }` and `TrackerSyncTarget::Admitted { work_id }`, bumping `REVISION`/`MIN_REVISION` 54 → 55 in Rust and `ServerProtocol.swift`.
   - *Passed over:* Changing `Write::WorkLinkSync` to accept arbitrary string selectors and checkout paths (would widen a public Desktop/Mobile/peer write away from canonical `WorkId` and mix post-create `sync_admitted` into a public write).

4. **Handling `tracker_actions.error` on `confirmed` rows and in-flight advances:**
   - *Finding:* In current code (`HEAD`), `resolve_in(Confirmed)` and `attempt_tracker_action` already set `error=NULL`, and `tracker_action_error` already restricts updates to `phase IN ('queued','sent')`. The live code gaps are `look_tracker_action` (successful looks that hold keep stale errors) and `rebase_tracker_action` (partial order progress keeps stale errors).
   - *Choice:* Clear `error=NULL` in `look_tracker_action` (when the look succeeds) and `rebase_tracker_action`, AND add one additive data-cleanup migration (`UPDATE tracker_actions SET error=NULL WHERE phase='confirmed' AND error IS NOT NULL;`) so existing stores like `mini-heart` clear their historical confirmed rows automatically on upgrade without rebuilding the table.

5. **Out of scope: short planning saves (`sync_after_save`):**
   - *Choice:* Keep `ops/planning_sync.rs::sync_after_save` (5s bounded attempt for `work update`, `complete`, `abandon`, etc.) out of scope for LOO-1302; the brief specifically targets `ops/task.rs::task_sync` and `sync_admitted`.
