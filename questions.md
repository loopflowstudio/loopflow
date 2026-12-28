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
