# Assumptions & open questions

1. **`project → area → Work` already replaced on `origin/main`.** PR #2281 (`ff0c3332d`) rewrote the Desktop sidebar-tree section of `docs/surfaces.md` into **Sidebar index** using `repository` and `branch`. Only three nearby references in `docs/surfaces.md` (lines 297, 301, 465) still called repositories "projects"; the plan updates those three.
2. **Keep Settings `Project & Wave Config` and internal `Portfolio*` names out of scope.** `SettingsPane.project` / `SettingsProjects.swift` are a separate Settings UI surface (changing visible Settings chrome belongs in its own `desktop`-flow Task), and `docs/view-ontology.md` explicitly retains `Portfolio` for internal root-view types.
3. **Keep `PortfolioRecords.repositories = "projects"` raw value.** Preserves decoding of saved Desktop preferences.
4. **Update `OffscreenSnapshotHarnessTests.Scene.disambiguated` title.** Renamed `"… · Projects sharing a name"` to `"… · Repositories sharing a name"` to match `docs/surfaces.md` and `WorkPortfolioTests`; snapshot filename (`work-palette-disambiguated`) is unchanged.
5. **Pin `"projects"` with a test (concept-review).** The raw value is what Desktop writes today, and a failed decode deletes `desktop-preferences.json`. Added a decode/encode expectation to Pass 1 rather than leaving the constraint as a code comment.
