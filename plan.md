# Align Portfolio scope and standing copy with Repositories

Task `76ee0a`. Follow-up from `8b8381` (PR #2236) ship-review `f2/Q2b` ("align
Portfolio/Repositories naming"). One small PR on the `desktop` flow (~40 code
lines plus tests, fixtures, schema, and docs).

Earlier PRs (`#2212`, `#2230`, `#2236`, `#2243`, `#2248`, `#2249`, `#2251`,
`#2257`) already unified the underlying data model around `FleetState.set_aside`
and verbatim `MachineState.repositories[].sentence`. This is a pure vocabulary
alignment, not a model redesign: two user-visible strings still say "Projects"
and "this Machine's portfolio" after PR `#2236` named the repository window
**Repositories**.

## Outcome & demo

One word per concept across Desktop, CLI, server errors, and docs:
- **Portfolio** means only the Desktop view of all Work (`M`).
- **Repositories** names the active repository set everywhere (both **Go →
  Repositories** and the first segment of Portfolio's scope switch).
- Machine-level standing sentences name the cause in the Repositories window's
  own words instead of overloading "portfolio", and read true under any
  Machine's label (`lf work ls --all` groups several Machines under one
  sentence; Desktop appends `· <Machine>`).

| Surface | Before | After |
|---|---|---|
| Portfolio scope switch (`WorkOutlinerView.swift:99`) | `Projects │ All records` | `Repositories │ All records` |
| `not_selected`, manual mode (`ops/machine_state.rs:130`) | `Not in this Machine's portfolio ({path}).` | `Not in the manual list ({path}).` |
| `not_selected`, removed (`repository/location.rs:154`) | `Removed from this Machine's portfolio ({path}).` | `Removed from Repositories ({path}).` |

### Headless acceptance check

Run all of the following with zero failures and empty grep output:

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::machine_state:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib repository::location:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::schema:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::service::tests::portfolio < /dev/null
swift test --package-path swift --filter 'WorkPortfolioTests|ContractFixtureTests|ServerProtocolTests'
uv run python -c "
import pathlib, re, subprocess, sys
pat = re.compile(r\"(?:machine['\u2019]s|its)\s+portfolio\", re.I)
hits = []
for f in subprocess.check_output(['git', 'ls-files'], text=True).splitlines():
    if f.startswith('release/') or not pathlib.Path(f).is_file():
        continue
    try:
        t = pathlib.Path(f).read_text(encoding='utf-8')
    except UnicodeDecodeError:
        continue
    for m in pat.finditer(t):
        hits.append(f'{f}:{t.count(chr(10), 0, m.start()) + 1}: {m.group(0)!r}')
sys.exit('\n'.join(hits) if hits else 0)
"
git grep -n '"Projects"' -- swift/LoopflowMac
```

Interactive demo (manual or QA):
1. `lf config set --global portfolio '{mode: manual, paths: [~/src/loopflow]}'`
   on a Machine with a second registered checkout.
2. In Desktop, press `M`. The scope switch reads **Repositories │ All records**,
   and **Repositories** lists the same set as **Go → Repositories**.
3. Switch to **All records**. The second repository's State column reads
   `Not in the manual list (~/src/other) · <Machine>`.
4. `lf work ls --all` prints the same sentence under `Set aside (1)`.

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `Projects` (Portfolio scope label) | **collapsed** | Into `Repositories` — same set as **Go → Repositories** (`WorkTreeProjection.portfolioRows` filtered to `isRepository`). |
| `PortfolioScope.projects` (Swift enum case) | **collapsed** | Renamed to `PortfolioScope.repositories` (same filtering semantics). |
| `"this Machine's portfolio"` (standing copy & prose) | **deleted** | Replaced by `"the manual list"` (manual-mode exclusion) and `"Repositories"` (removed registration), matching **Go → Repositories** wording. No "this Machine's": every reader shows the sentence under the reporting Machine's label, and sibling sentences (`Checkout at …`, `Checkout missing at …`) name no Machine. |
| `set aside` (`FleetState.set_aside`, `Set aside (N)`, **N set aside**) | **survives** | The concept the scope switch filters on. **Repositories** is its complement; **All records** adds it back. One word already shared by CLI, Desktop, Mobile, and the wire. |
| `Portfolio` (Desktop entry Place, `M`) | **survives** | Distinct top-level Desktop view of all Work across repositories; now the sole user-visible meaning of "Portfolio". |
| `Repositories` (window & scope) | **survives** | Names the active repository set in both **Go → Repositories** and **Portfolio → Repositories**. |
| `All records` (Portfolio scope) | **survives** | Distinct scope that includes set-aside repositories and their per-Machine standing sentences. |
| `portfolio` (config key), `portfolio.get` / `portfolio.set` (RPCs), Rust `Portfolio` / `PortfolioMode` / `PortfolioCommand` | **survives** | Released config and wire identifiers; `~/.lf/config.yaml` and clients depend on them. |
| `project` / `projectCatalog` / `projectLabels` (sidebar tree vocabulary) | **survives** (out of scope) | Tree vocabulary (`project → area → Work`) across code, docs, and snapshots; separate naming decision noted in `.lf/scratch/questions.md`. |

**Migration-only piece:**
- `PortfolioScope.repositories` keeps raw value `= "projects"` in
  `swift/LoopflowMac/Work/WorkTreeProjection.swift`. `DesktopPreferencesStore.load`
  deletes `desktop-preferences.json` on any decode failure, so pinning the raw
  value preserves existing saved layouts, expanded branches, and split ratios
  across upgrades with zero migration code.

## Source of truth & affected surfaces

Canonical sources (unchanged wire shapes):
- **Manual-mode standing sentence:** `checkout_standing` in
  `rust/loopflow-execution/src/ops/machine_state.rs:130`.
- **Removed-registration standing sentence:** `removed_sentence` in
  `rust/loopflow-execution/src/repository/location.rs:153-155`.
- **Portfolio scope preference:** `DesktopPreferences.portfolioScope`
  (`PortfolioScope`) in `swift/LoopflowMac/Work/WorkTreeProjection.swift:283` and
  `DesktopPreferencesStore.swift:13,41`.

Consumers traced across every sibling surface:
- **Desktop Portfolio (`WorkOutlinerView.swift`, `WorkOutlinerTable.swift`):**
  Renders the scope switch (`Repositories │ All records`) and displays each
  reporting Machine's `sentence` verbatim in the **State** column on set-aside
  rows. Never rewrites `sentence` client-side.
- **Desktop Sidebar (`WorkSidebarView.swift`, `WorkStore.sidebarQuery`) &
  Repositories window (`RepositoriesStore.swift`, `RepositoriesWindowView.swift`):**
  Both query `WorkTreeProjection.portfolioRows` with default scope
  (`.repositories`). Repositories window already uses `"Repositories"`,
  `"Use a manual list"`, `"Showing a manual list."`, and `"Remove from this Mac"`.
- **Desktop ⌘K & Chat `#` (`WorkPalette.swift`, `WorkTreeProjection.swift`):**
  Skip set-aside roots via `projectCatalog`; `setAsideMatchLabel` checks
  `query.scope == .repositories` (updated from `.projects`). Comment at
  `WorkTreeProjection.swift:787` updated from `Projects` to `Repositories`.
- **Mobile (`swift/LoopflowMobile/MobileTaskList.swift`):**
  Consumes `FleetState.setAside` directly to hide set-aside repositories. Has no
  Portfolio scope switch and does not render per-Machine standing sentences. No
  Mobile code change; `.lf/qa/iphone-simulator.md:81` prose updated.
- **CLI (`rust/loopflow/src/lf/commands/work.rs:437-468`,
  `rust/loopflow-execution/src/engine/mod.rs:104-125`):**
  `lf work ls --all` prints `registration.sentence` verbatim under
  `Set aside (N)`. `engine::Error::checkout_missing` leads with
  `removed_sentence(path)` followed by
  `"Choose Add repo in Repositories or run \`lf repo --relocate <id>\`..."`.
  Both pick up the new Rust sentences automatically.
- **Server schema & DTO fixtures (`rust/loopflow-model/src/contract/machine_state.rs:73`,
  `rust/loopflow-execution/src/portfolio.rs:49`,
  `rust/loopflow-execution/tests/fixtures/dto/server/machine_stated.json:25`,
  `tests/fixtures/dto/contract_machine_state.json:21`,
  `tests/fixtures/dto/server_schema.json`):**
  Schema descriptions and example sentences update and regenerate via
  `cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json`.
- **Docs:** `docs/surfaces.md` (lines 179, 188, 229–245, 252, 321, 654, 873),
  `docs/server.md` (762), `docs/config.md` (467, 785), `docs/ops.md` (463),
  `docs/troubleshooting.md` (301–302, wrapped across newline),
  `docs/view-ontology.md` (144, 163–164), `.lf/qa/iphone-simulator.md` (81).

Absent / error / version-skew states:
- `FleetState.set_aside == unknown` continues to show all repositories and the
  unreported-Machine callout unchanged.
- Wire DTO keys, `standing` enum values (`not_selected`, etc.), and RPC names
  are untouched. An older Desktop displays the newer server's sentences
  verbatim; a newer Desktop displays an older peer's old sentence until that
  peer upgrades. No skew shim needed.

## Boundaries & security

- **Layout budget:** Widening the first `SegmentedSwitch` segment from
  `"Projects"` (8 chars) to `"Repositories"` (12 chars) adds ~25 pt. In
  `WorkOutlinerView.controls`, `ViewThatFits` collapses the 5 status
  `FilterChip`s to `DropdownMenu` before `InputField` can compress below its
  `124 pt` minimum (`~170 + 8 + 65 + 8 + 124 = 375 pt` total collapsed width,
  comfortably under narrow Desktop canvases).
- **Preferences recovery:** `DesktopPreferencesStore.load` discards the whole
  file if decoding fails. Keeping `case repositories = "projects"` ensures zero
  existing `desktop-preferences.json` files fail to decode; verified by a unit
  test decoding `{"portfolioScope":"projects"}`.
- **Latency / scale:** Zero extra queries, allocations, or I/O.
- **Security and privacy:** No changes to auth, secrets, credentials,
  Modal/Daytona forwarding, telemetry, outbound data, mobile/Tailscale auth,
  install/release publishing, or untrusted input handling. `lf security-review`
  is not required.

## What goes

Replaced / removed in the same change:
- Every user-visible occurrence of `"Not in this Machine's portfolio"` and
  `"Removed from this Machine's portfolio"` in Rust code, tests, DTO fixtures,
  generated `server_schema.json`, and docs.
- Every prose occurrence of `"this Machine's portfolio"` / `"Machine’s portfolio"`
  / `"its portfolio"` outside `release/` (preserving `"repository portfolio"`
  where it names the `portfolio` config key in `docs/config.md` and
  `docs/lf-reference.md`).
- `"Projects"` as the Portfolio scope label in `WorkOutlinerView.swift` and in
  docs/comments describing that scope.
- `PortfolioScope.projects` symbol (replaced by `PortfolioScope.repositories`
  with raw value `"projects"`).

Explicitly excluded:
- `release/` notes (shipped historical records).
- `portfolio` config key, `portfolio.get` / `portfolio.set` RPCs, and Rust
  `Portfolio*` types.
- Sidebar tree `"project"` vocabulary (`project → area → Work`,
  `projectCatalog`, `projectLabels`, `"Projects sharing a name"` snapshot).

## Visual Intent

- **Chrome budget.** Zero chrome added, folded, or removed. The scope switch
  keeps its slot at the leading edge of Portfolio's single control row (no
  `WindowHeader` or `PaneHeader` changes; 0 trailing controls added). One
  segment widens from 8 to 12 characters (`Projects` → `Repositories`).
- **Hierarchy.** Unchanged: the outliner `DataTable` dominates in a one-second
  squint; the control row recedes at `11 pt` control scale beneath the header
  and table content. `sidebarFirstControl.minY == topRowStage.minY` is
  unaffected. At narrow widths, `ViewThatFits` collapses the status chips to
  `DropdownMenu` so the longer segment neither clips nor shrinks the filter
  `InputField` below `124 pt`.
- **Surfaces and themes.** Reuses existing `LoopflowDesign` primitives only:
  compact `SegmentedSwitch`, `FilterChip`, `DropdownMenu`, `InputField`, and
  `MetaLine` (for the State column sentence). Single stage level, no new colors,
  borders, pills, or marks; healthy/idle/Working rows remain neutral across all
  24 built-in themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots`
  and inspect the rendered PNGs directly for `portfolio`,
  `portfolio-all-records`, and `portfolio-unread` at both narrow and wide
  viewports across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`. Confirm
  `Repositories │ All records` fits unclipped without crowding the filter field,
  and the All records set-aside State column renders cleanly.

## Passes

One indivisible pass landing as a single PR:

1. **Rust sentences, doc comments, tests, fixtures, and schema:**
   - Update `rust/loopflow-execution/src/ops/machine_state.rs:130` to
     `format!("Not in the manual list ({path}).")` and assert that
     exact sentence in `registration_observes_manual_membership_and_symlink_changes`
     alongside updating line `450` for the removed sentence.
   - Update `rust/loopflow-execution/src/repository/location.rs:154` to
     `format!("Removed from Repositories ({path}).")` and update
     its test at line `619`.
   - Update `rust/loopflow/src/server/service.rs:3584` test assertion.
   - Update schema-exported doc comments in
     `rust/loopflow-execution/src/portfolio.rs:49` ("outside the manual
     list") and `rust/loopflow-model/src/contract/machine_state.rs:73`
     (define it without a Desktop label, since Mobile and `lf work ls` read
     it too: "The fleet's conclusion about which repositories are set aside:
     no Machine reports a current checkout or execution under them.").
   - Update `rust/loopflow-execution/tests/fixtures/dto/server/machine_stated.json:25`
     and `tests/fixtures/dto/contract_machine_state.json:21`, then regenerate
     `tests/fixtures/dto/server_schema.json` with
     `cargo run -p loopflow --bin lf -- server describe --json > tests/fixtures/dto/server_schema.json`.
2. **Swift scope rename, preference compatibility test, and screenshots:**
   - Rename `PortfolioScope.projects` → `case repositories = "projects"` in
     `swift/LoopflowMac/Work/WorkTreeProjection.swift:283-288`, update line
     `877` (`setAsideMatchLabel`) and comment at line `787`.
   - Update `swift/LoopflowMac/Work/DesktopPreferencesStore.swift:13,41` and
     `swift/LoopflowMac/Work/WorkOutlinerView.swift:99` (`"Repositories"`).
   - Update `swift/LoopflowTests/WorkPortfolioTests.swift:326` and add a
     preference-decoding check proving `{"portfolioScope":"projects"}` decodes
     to `.repositories`.
   - Run Swift tests and `uv run python scripts/loopflow-dev.py screenshots`,
     then inspect `portfolio`, `portfolio-all-records`, and `portfolio-unread`
     PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.
3. **Docs (written in `write-docs`; keep aligned in `implement`):**
   - Edited in place:
     - `docs/surfaces.md`
     - `docs/server.md`
     - `docs/config.md`
     - `docs/ops.md`
     - `docs/troubleshooting.md`
     - `docs/view-ontology.md`
     - `.lf/qa/iphone-simulator.md`

## Deferred findings

Plan review, 2026-12-26 (`.lf/scratch/concept-review.html`). None blocks this
Task; each is for `ship-review` to keep, file, or drop.

- **`portfolio` still names two things in code.** After this Task, prose has
  one meaning (the Desktop view of Work), but the config key `portfolio`, RPCs
  `portfolio.get` / `portfolio.set`, Rust `Portfolio*` types, and the
  `docs/config.md` heading "Repository portfolio" still name the repository
  list. Separate outcome: rename to `repositories` (config key staged because
  released `lf` reads `~/.lf/config.yaml`; RPC, Swift mirror, fixtures, docs).
  Roughly one medium PR plus a later contract step.
- **Scope label reads as two kinds, not subset and superset.**
  `Repositories │ All records` follows recorded direction (match the window).
  The domain pair is "set aside" and its complement; an alternative is a single
  **Show set aside** toggle. Reversible string and control choice.
- **Top-level "project" in the sidebar tree and docs means repository**, and
  collides with the Project a Task belongs to (`proj_…`). Already question 5.
- **`case repositories = "projects"`** keeps one stored word that disagrees
  with its meaning. Accepted: the alternative deletes every saved Desktop
  layout once. Drop the alias whenever `desktop-preferences.json` next changes
  shape for another reason.
- **Note (unverified):** `NotSelected` carries two causes (manual-list
  exclusion, removed registration) told apart only by sentence. Whether any
  reader needs to branch on the cause was not checked.
