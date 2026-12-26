# Kickoff decisions (headless)

1. **Migration vs. runtime conversion for `project_adoption_<wave>_<linear_id>`**
   - Chosen: one forward SQLite migration (`rewrite_adoption_project_ids.sql`) converting `projects.id LIKE 'project_adoption_%'` and `work_links.id LIKE 'link_project_adoption_%'` deterministically to `proj_<wave_hex>` / `link_proj_<wave_hex>` (with random 32-hex fallback on collision or non-UUID Wave).
   - Passed over: widening `ProjectId::parse` / `WorkLinkId::parse` or converting lazily inside `accept_project` / `work_records`. That would leave `work_links` poisoned for Hub sync until each Wave happened to be touched, and would keep permanent runtime special-casing for a one-time `0.12.29` migration bug.

2. **CLI surface (`lf wave connect --all` vs. current `lf work link`)**
   - Chosen: keep the current CLI surface (`lf repo tracker claim`, `lf work link add`, `lf work link sync`) established in LOO-1266, and test both those paths (Linear + Asana) and `ops::linear::connect` against an upgraded `0.12.29` store.
   - Passed over: re-adding the retired `lf wave connect --all` subcommand.

3. **Stale stored Project revisions (`pm_projects` / `tracker_projects`)**
   - Verified: PR #1898 (`5fa278608`, LOO-857) already replaced `acceptance.rs`'s conflict rejection with `(revision, observed_at)` ordering in `sqlite::linear_events::put_project`, and `remove_chapters.sql` retired `krs`/`metric_targets`. No production change is needed for Issue 1; Pass 2 pins end-to-end regression coverage over an upgraded `0.12.29` store so it cannot regress.
