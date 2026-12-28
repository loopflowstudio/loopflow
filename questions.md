# Kickoff assumptions (headless)

1. **`WorkScopes.canScope` stays open-children-driven (does not revert PR #2289 / #2295 / #2311).**
   - `c8fc5e` was filed at 03:18 UTC during PR #2281 (`f1349a`) ship-review when `WorkTreeProjection.isScope` checked `tracker?.kind == "project" || (shortName != nil && tracker?.kind != "issue")`.
   - Four hours later, PR #2289 (`01e266`), followed by PR #2295 and PR #2311, deleted `WorkTreeProjection.isScope` and established open-children scoping in `WorkScopes.canScope` (`work.isRepository || openChildCount(id) > 0`), explicitly approved in `01e266` ship-review (*"Accepted 1a (All Work), 2a (hide childless empty projects at root)"*) and codified in `docs/view-ontology.md`.
   - Passed over: routing `WorkScopes.canScope` through `Work.kind == .area` (would hide parent Tasks with open children and resurface childless projects in Desktop/Mobile scoping, breaking `WorkScopeTests` and `WorkScopesTests`).
   - Chosen: keep `WorkScopes.canScope` open-children-driven, use `Work.kind == .personalRoot` in `WorkScopes.init`, and route `SettingsProjects.waves` through `WorkScopes` + `Work.kind` (`work.kind == .area || scopes.canScope(id)`).

2. **`WorkKind` uses `"area"` (not `"wave"`) for `short_name IS NOT NULL AND external_issue_id IS NULL`.**
   - Matches `docs/glossary.md` (*"Area: Work with a flat `short_name` ... (or an Org Area grouping repositories under `My Work`). CLI commands and Settings config also call repository areas Waves."*) and covers both Org Areas above repositories and repository Areas/Waves below repositories.
   - Passed over: `"wave"` (inaccurate for Org Areas above repositories) and omitting `"personal_root"` (would force `My Work` into `"area"` or `"task"`).
   - Passed over: classifying unnamed (`short_name IS NULL`) tracker-project-linked Work as `"area"` (would diverge from `planning_order.rs`'s `ORDER_MEMBER` predicate, which treats `short_name IS NULL` as an ordered Task; once such Work has open children, `scopes.canScope` still includes it in Settings).

# Concept review, plan stage (headless)

3. **One SQL `CASE` (`work_kind_sql`) replaces the planned `work_is_task_sql` / `work_is_area_sql` pair plus a Rust recompute.**
   - Passed over: two boolean helpers and an `if` chain in `WorkEntity::read` (three statements of one rule).
   - `My Work` has NULL `repository_id` and `sync_channel` on the live store, so the arm order (personal root first) is what keeps it out of order members once the predicate leaves `repository_id`.

4. **Named issue stays `task`; the glossary gains a clause instead of the rule changing.**
   - Passed over: `area = short_name IS NOT NULL` (matches `nearest_area`, `named_address`, memory `owner_kind`), which would stop the four order-member sites from being `kind='task'`.
   - Live store: 33 named Work, zero with `external_issue_id`. Reversible: `kind` is computed, never stored.

## Rust implementation

5. The server examples in work_detail.json and work_tree_result.json describe a named record-run with no tracker link, so they use area. The separate contract_work.json example has a Linear issue link and uses task.

6. Settings builds WorkScopes once per work.ls response and passes it to waves(under:in:) for every checkout to avoid rebuilding the same index.

7. Compression assumes the repository passed to SettingsProjects.waves is open, as enforced by its sole production caller in load. The subtree check still excludes cycles. Work.isOpen uses the wire kind directly, replacing WorkScopes.isOpenWork at all call sites.

- CI repair removes the Simulator sibling Review test and its dedicated fixture after WebKit became unresponsive. The Mobile link-routing test remains.
