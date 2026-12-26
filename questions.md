# Kickoff decisions (headless)

1. **Migration vs. runtime conversion for `project_adoption_<wave>_<linear_id>`**
   - Chosen: one forward SQLite migration (`rewrite_adoption_project_ids.sql`) converting `projects.id LIKE 'project_adoption_%'` and `work_links.id LIKE 'link_project_adoption_%'` deterministically to `proj_<wave_hex>` / `link_proj_<wave_hex>` (with random 32-hex fallback on collision or non-UUID Wave).
   - Passed over: widening `ProjectId::parse` / `WorkLinkId::parse` or converting lazily inside `accept_project` / `work_records`. That would leave `work_links` poisoned for Hub sync until each Wave happened to be touched, and would keep permanent runtime special-casing for a one-time `0.12.29` migration bug.

2. **CLI surface (`lf wave connect --all` vs. current `lf work link`)**
   - Chosen: keep the current CLI surface (`lf repo tracker claim`, `lf work link add`, `lf work link sync`) established in LOO-1266, and test both those paths (Linear + Asana) and `ops::linear::connect` against an upgraded `0.12.29` store.
   - Passed over: re-adding the retired `lf wave connect --all` subcommand.

3. **Stale stored Project revisions (`pm_projects` / `tracker_projects`)**
   - Verified: PR #1898 (`5fa278608`, LOO-857) already replaced `acceptance.rs`'s conflict rejection with `(revision, observed_at)` ordering in `sqlite::linear_events::put_project`, and `remove_chapters.sql` retired `krs`/`metric_targets`. No production change is needed for Issue 1; Pass 2 pins end-to-end regression coverage over an upgraded `0.12.29` store so it cannot regress.

# Concept review (headless, 2026-12-26)

4. **Does any store still hold placeholder rows?** (not blocking; reversible)
   - The live store on this Machine holds none (kata and hootro were repaired by hand on 2026-10-27, before `work_links` existed). The always-on Machine was not read.
   - Check there: `sqlite3 ~/.lf/loopflow.db "SELECT count(*) FROM projects WHERE id LIKE 'project_adoption_%'; SELECT count(*) FROM work_links WHERE id LIKE 'link_project_adoption_%'"`.
   - Assumed: stores that have not upgraded yet may hold them, so the migration ships. If Pass 1's failing-before test cannot make the exchange fail without the migration, stop instead of shipping a repair nobody can observe.

5. **Convert `projects.id`, or only the link IDs?**
   - Chosen: convert both, in place (foreign keys are off during a migration). `save_project_link` derives a link ID from the Project ID, so leaving the placeholder leaves a producer of invalid link IDs.
   - Passed over: rewriting only `work_links` and the Hub queue (3 tables). Smaller, but needs a runtime rule to stop deriving link IDs from Project IDs.

6. **Erase a frozen upload page?**
   - Chosen: erase only a page whose JSON names a placeholder link; the Hub cannot decode such a page, so it applied none of it.
   - Passed over: erasing every frozen page for an affected repository. `check_pending_plan_sync` refuses upgrades for exactly that hazard (a resend under a new sequence can overwrite a newer Hub edit).

7. **Which of two snapshot Projects survives the upgrade?**
   - The released remove_chapters migration collapses them before this repair, retaining the second in the fixture and moving the first's Task there. The test checks that choice before and after repair. It seeds pm_snapshots because 0.12.30 creates pm_projects from them.
   - Link IDs reuse the owner rewrite directly. Absent owners and collisions use a fresh link_proj_ ID, so independent convergence is only asserted for intact UUID Wave/Project pairs. Frozen uploads are checked by record kind and ID to keep ordinary text untouched.

8. Asana has no released Linear snapshot or Project inventory scan in task_sync. Exercise the same upgraded database, accept the same Asana gid twice at unchanged modified_at via link_work_project, then check task_sync refreshes planning and retains the binding. Linear exercises the original stale snapshot and explicit inventory scan.

# Built concept review (headless, 2026-12-26)

9. **Link ID from the owner rewrite or from the old ID string?** Kept as built: the link follows its owner through `adoption_project_rewrites`. A link without its placeholder Project row takes a random ID; no such store is known. Decision: advance.

10. Compression keeps the repair scope and fallback IDs unchanged. Use SQLite UPDATE FROM throughout, already required by the tracker action updates, and seed the actual repo path in the shared fixture.
