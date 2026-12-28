# Align sidebar tree project vocabulary with repository

## Outcome & demo

Sidebar, **All repositories** / **All Work**, Command Palette (**⌘K**), and Chat `#` completion docs and Swift helpers refer to top-level repositories as `repository` / `repositories` rather than `project` / `projects`, eliminating collision with tracker/Work Projects (`proj_...`).

- **Already settled on `origin/main`:** PR #2281 (`ff0c3332d`) already replaced the `project → area → Work → nested Work` sidebar-tree paragraph in `docs/surfaces.md` with the **Sidebar index** wording (`repository` and `branch`).
- **Remaining drift closed by this Task:**
  - `docs/surfaces.md` lines 297, 301, 465 (`When projects share a name`, `distinguishes the projects in view`, `under current projects`) → `repositories`.
  - `WorkTreeProjection.projectCatalog(attended:)` → `repositoryCatalog(attended:)`, `WorkTreeProjection.projectLabels(attended:alongside:)` → `repositoryLabels(attended:alongside:)`, and local `let projects` inside `disambiguators(for:)` → `let repositories`, plus their two production call sites (`WorkPalette.swift`, `SessionChatCompletions.swift`) and tests (`WorkPortfolioTests.swift`, `OffscreenSnapshotHarnessTests.swift`).

**Headless acceptance check:**
```bash
git grep -n "projectCatalog\|projectLabels\|projects share a name\|distinguishes the projects\|under current projects\|Projects sharing a name" -- docs/ swift/
# Expect: exit code 1 (zero matches)

./scripts/test_desktop.sh --filter "WorkPortfolioTests"
# Expect: all WorkPortfolioTests pass
```

## Noun inventory

No new types, fields, wire keys, or commands are introduced. Existing repository-scoped helpers are renamed in place.

| Noun | Status | Notes |
|---|---|---|
| `projectCatalog(attended:)` (`WorkTreeProjection`) | **deleted** (renamed to `repositoryCatalog(attended:)`) | Distinct behavior: lazily filters `catalog` to entries outside set-aside repository subtrees for **⌘K** and Chat `#` completion. |
| `projectLabels(attended:alongside:)` (`WorkTreeProjection`) | **deleted** (renamed to `repositoryLabels(attended:alongside:)`) | Distinct behavior: computes repository disambiguators across visible top-level roots plus recent visits. |
| `disambiguators(for:)` local `projects` (`WorkTreeProjection`) | **deleted** (renamed to `repositories`) | Local binding filtering `roots` by `\.isRepository`. |
| `PortfolioFixture.project(_:_:_:remote:)` (`WorkPortfolioTests`) | **deleted** (renamed to `repository(_:_:_:remote:)`) | Test fixture builder adding a `kind: "repository"` node and registration record. |
| `Scene.disambiguated` label `"… · Projects sharing a name"` (`OffscreenSnapshotHarnessTests`) | **deleted** (renamed to `"… · Repositories sharing a name"`) | Snapshot catalog scene title for the disambiguated repository palette fixture; filename `work-palette-disambiguated` unchanged. |
| `PortfolioRecords.repositories = "projects"` (`WorkTreeProjection`) | **survives** (live persisted spelling) | Desktop reads and still writes `"portfolioScope":"projects"` in `desktop-preferences.json`. `DesktopPreferencesStore.load` deletes the whole file when decoding fails, so a renamed raw value would erase every saved window, and an older Desktop reading a new spelling would do the same. The spelling never reaches a screen. |
| `WorkReference.Kind.project` (`proj_...`) / tracker `Project` | **survives** (unchanged) | External Linear/Asana Project container linked to Work; distinct concept this Task stops colliding with. |

**Migration-only pieces:** none. `"projects"` is the current on-disk value, not a legacy alias; Pass 1 pins it with a decode test so a later rename fails a test instead of deleting preferences.

## Source of truth & affected surfaces

- **Canonical vocabulary:** `docs/view-ontology.md` §2 defines **Repositories** (`Repository`) for top-level codebases and `docs/glossary.md` defines **Project** exclusively as a linked Linear or Asana container.
- **Canonical projection:** `WorkTreeProjection` (`swift/LoopflowMac/Work/WorkTreeProjection.swift`) owns repository-scope filtering and repository name disambiguation, consuming `FleetState.set_aside` and `MachineState.repositories` from the server without changing any wire DTOs.
- **Consumers updated:**
  - `swift/LoopflowMac/Work/WorkTreeProjection.swift` (`repositoryCatalog`, `repositoryLabels`, `disambiguators(for:)`)
  - `swift/LoopflowMac/Work/WorkPalette.swift` (`WorkPaletteController.open(_:in:)`)
  - `swift/LoopflowMac/SessionChatCompletions.swift` (`SessionChatCompletions.work(matching:projection:attended:pullRequest:)`)
  - `swift/LoopflowTests/WorkPortfolioTests.swift` (test method names, `repositoryLabels` calls, fixture helper `repository(...)`)
  - `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift` (`Scene.disambiguated` title)
  - `docs/surfaces.md` (Desktop table/sidebar disambiguation and Command Palette notes)
- **Sibling surfaces audited (already aligned):** `swift/LoopflowMobile/`, `swift/LoopflowiOS/`, `swift/LoopflowDesign/`, and `swift/Loopflow/Models/WorkScopes.swift` already use `repository` for top-level repository roots; iOS test fixtures using `project_delivery` / `project_flow` represent Linear-Project-linked Areas (`kind: .area`, `tracker.kind == "project"`).
- **Absent/error states:** Unchanged. Unknown fleet readings (`SetAside.unknown`) still keep all repositories visible in `repositoryCatalog` and `repositoryLabels`.
- **UI / Visual Intent note:** Zero SwiftUI views, layout primitives, design tokens, or user-visible rendered chrome strings change (`WorkPalette.swift` edits are strictly inside non-view `WorkPaletteController`). No `Visual Intent` block or screenshot diff is required.

## Boundaries & security

- Pure rename + documentation alignment. Zero changes to wire protocol, SQLite schema, persistence format, runtime complexity, auth, secrets, or outbound data. `lf security-review` is not needed.

## What goes

- **Deleted / renamed symbols:**
  - `WorkTreeProjection.projectCatalog(attended:)` → `repositoryCatalog(attended:)`
  - `WorkTreeProjection.projectLabels(attended:alongside:)` → `repositoryLabels(attended:alongside:)`
  - `WorkPortfolioTests.projectLabelsIncludeRecentProjectsOnceAndStayOutOfSearch` → `repositoryLabelsIncludeRecentRepositoriesOnceAndStayOutOfSearch`
  - `WorkPortfolioTests.paletteLabelsCurrentAndRecentProjectsWithoutSearchingTheLabels` → `paletteLabelsCurrentAndRecentRepositoriesWithoutSearchingTheLabels`
  - `WorkPortfolioTests.paletteKeepsEveryProjectWhenAMachineHasNotReported` → `paletteKeepsEveryRepositoryWhenAMachineHasNotReported`
  - `PortfolioFixture.project(_:_:_:remote:)` → `repository(_:_:_:remote:)`
- **Explicit exclusions:**
  - `PortfolioRecords.repositories = "projects"` raw value (preference backward compatibility).
  - Internal `Portfolio*` type names (`PortfolioRecords`, `PortfolioQuery`, `PortfolioRow`, `portfolioRows`, `WorkPortfolioTests`), which `docs/view-ontology.md` intentionally retains for the root Work view.
  - Settings **Project & Wave Config** (`SettingsPane.project`, `SettingsProjects.swift`, `docs/config.md:326`, `docs/surfaces.md:1322,1344`), which is a separate Settings UI surface outside sidebar tree / portfolio vocabulary.
  - Tracker/Work `Project` (`proj_...`) types, docs, and fixtures (`WorkReference.Kind.project`, `docs/work.md`, `docs/glossary.md`, `TaskFeedTests.swift`, `SessionChatTests.swift`).

## Passes

### Pass 1: Rename helpers, callers, tests, and remaining docs

1. Rename `projectCatalog` → `repositoryCatalog`, `projectLabels` → `repositoryLabels`, and `let projects` → `let repositories` in `swift/LoopflowMac/Work/WorkTreeProjection.swift`.
2. Update the two production call sites in `swift/LoopflowMac/Work/WorkPalette.swift` and `swift/LoopflowMac/SessionChatCompletions.swift`.
3. Update test names, `repositoryLabels` calls, and `PortfolioFixture.repository(...)` in `swift/LoopflowTests/WorkPortfolioTests.swift`, and update `Scene.disambiguated` in `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift`.
4. Verify the three repository-as-project phrases in `docs/surfaces.md` (already updated in `write-docs`).
5. Pin the saved spelling: in `swift/LoopflowTests/WorkDesktopNavigationTests.swift`, beside the existing `"portfolioScope":"allRecords"` decode test, decode a window state with `"portfolioScope":"projects"` and expect `.repositories`, and expect encoding `.repositories` to write `"projects"`.
6. Run the grep verification and focused Desktop test suite (`./scripts/test_desktop.sh --filter "WorkPortfolioTests"`).

## Docs edited

- `docs/surfaces.md` — replaced the three remaining repository-as-project phrases in Desktop **Names and disambiguation** and **Command Palette** (`repositories`).

## Review targets

Checked by the built review after Pass 1.

1. The acceptance grep in **Outcome & demo** exits 1.
2. `git diff origin/main -- swift/LoopflowMac` touches only `WorkTreeProjection.swift`, `WorkPalette.swift` and `SessionChatCompletions.swift`, and no line inside a SwiftUI `body`.
3. `PortfolioRecords.repositories` still encodes as `"projects"`, and a test decodes `"portfolioScope":"projects"` to `.repositories`.
4. `./scripts/test_desktop.sh --filter "WorkPortfolioTests"` passes.

## Deferred findings

For `ship-review`.

- **`SettingsProjects` is the last repository-as-project type (separate outcome, small).** `swift/LoopflowMac/Services/SettingsProjects.swift` stores `repositories: [String: [Wave]]` and `docs/view-ontology.md:325` already calls it the "Settings repository/area index". Renaming the type and its `projects` bindings in `SettingsWindow.swift` / `ScopedSettings.swift` changes nothing on screen and could run on the `code` flow. Only the pane label **Project & Wave Config** (`SettingsPane.project`, `docs/config.md:326`, `docs/surfaces.md:1322,1344`) is visible chrome that needs the `desktop` flow, and it needs a wording decision first: the pane configures a repository checkout, so "Project" there is the same collision this Task removes from the sidebar.
- **`"portfolioScope"` / `"projects"` on disk (note).** Retiring both spellings needs a decoder that accepts old and new values plus one release where both are read before the new one is written. Nothing visible improves; leave until the preferences file changes shape for another reason.
