# Plan: Unify ThemeChoice fallback and single-name rules in LoopflowDesign

Task `638dab` (follow-up from PR #2287 ship-review f1). One indivisible PR; no wire-shape or schema changes. One small Rust change: the Machine also sends personal files named `Loopflow Light` / `Loopflow Dark` (concept-review f1).
Flow: `desktop` (touches `swift/`; no new views or controls).

## Outcome & demo

Given the same `theme:` declaration and theme files, Loopflow Desktop and Loopflow Mobile draw the exact same colors across every edge case: unknown single names, unknown pair sides, unreadable personal or Ghostty files (single or pair side), single readable names, and absent/blank declarations. Desktop keeps surfacing declaration problems in its window banner and Settings → Appearance; Mobile stays silent.

**User-visible demo.** On Desktop with system appearance dark, hand-edit `~/.lf/config.yaml` to `theme: light:Folio,dark:Onxy`. Within a second Desktop draws Loopflow Dark and shows the notice naming “Onxy”. Switch system appearance to light: Desktop draws Folio while keeping the notice visible. Open Loopflow Mobile paired to that Machine: Loopflow Dark in dark appearance, Folio in light appearance. (On main at `96b6abc7b2`, Desktop rejects the whole declaration and ignores Folio.)

**Headless acceptance check.**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  swift test --package-path swift --filter 'ThemeChoiceTests|MachineThemeAnswerTests|ThemeTests' < /dev/null
```
Includes a parity test that runs both `AppearanceStore` and `MachineThemeAnswer` against the same `withThemeServer` across `Onxy`, `light:Folio,dark:Onxy`, an unreadable personal file (single dark, single light, and pair side), `Fig`, and an absent `theme:` alongside a personal `Loopflow Light` override, plus `light:Folio,dark:Onxy` alongside a personal `Loopflow Dark` override, checking `effectiveTheme == answer.resolved().theme(dark:)` for `systemDark` false and true.

## Divergence observed at `96b6abc7b2`

| Declaration | Desktop today (`AppearanceStore`) | Mobile today (`MachineThemeAnswer`) | Unified rule |
| --- | --- | --- | --- |
| `Onxy` (unknown single) | Rejects whole declaration; keeps previous theme until relaunch; notice | Loopflow Light/Dark following system | Loopflow's default for each side, following system; Desktop notice |
| `light:Folio,dark:Onxy` | Rejects whole declaration; ignores valid `Folio`; keeps previous theme | Folio in light, Loopflow Dark in dark | Folio in light, Loopflow Dark in dark; Desktop notice |
| Unreadable single dark file | Selection adopts name; keeps previous theme; after relaunch draws system-side Loopflow default even in light mode | Loopflow default for phone's current side (follows phone) | Loopflow's dark default in both appearances (`followsSystem == false`); Desktop keeps name in selection for editing + notice |
| Unreadable single light file | Same history-dependent drift | Follows phone | Loopflow's light default in both appearances (`followsSystem == false`); Desktop keeps name in selection for editing + notice |
| Unreadable pair side (`light:Broken,dark:Fig`) | Selection adopts `Broken`; keeps previous theme in light | Loopflow Light in light, Fig in dark | Loopflow Light in light, Fig in dark; Desktop keeps `Broken` on light side for editing + notice |
| `Fig` (readable single) | Pins Fig in both appearances via `.dark` mode | Pins Fig in both appearances | Pins Fig in both appearances (`followsSystem == false`) |
| `nil` / blank with personal `Loopflow Light` file | Draws personal override via `AppearanceSelection()` | Draws built-in `Loopflow Light` (server sends no files for `nil`) | Draws the personal override on both: an unstated side is the name `Loopflow Light` / `Loopflow Dark` looked up like any other, and the Machine sends those files (`followsSystem == true`, no problem) |

**Loopflow's default for a side** is one notion everywhere below: the name `Loopflow Light` (or `Loopflow Dark`) resolved through the library like any declared name, so a personal override draws; the bundled built-in draws only when that override is itself unreadable. Unstated sides and failed sides both use it.

## Noun inventory

| Noun | Location | Disposition | Role |
| --- | --- | --- | --- |
| `ThemeChoice` | `swift/LoopflowDesign/Tokens/ThemeChoice.swift` | **survives** | Parses Ghostty `theme:` syntax (`single` / `pair`); Rust's `names()` mirrors it via `tests/fixtures/dto/theme_choices.json`. Gains `resolve(_:in:)`. |
| `ThemeChoice.Resolved` | `swift/LoopflowDesign/Tokens/ThemeChoice.swift` | **survives** (new) | Pure result of resolving a raw `theme:` declaration against a `ThemeLibrary`: drawn `light`/`dark`, `followsSystem`, `declaredLight`/`declaredDark`, `problems`, and `theme(dark:)`. Eliminates `ThemeChoice` switches in both Desktop and Mobile. |
| `ThemeChoice.Problem` | `swift/LoopflowDesign/Tokens/ThemeChoice.swift` | **survives** (new) | Typed problem list (`.unknown(String)`, `.unreadable(String, [String])`) in light-before-dark deduplicated order. Desktop formats into `notice`; Mobile ignores. |
| `ThemeLibrary` | `swift/LoopflowDesign/Tokens/ThemeLibrary.swift` | **survives** | Holds `yours`, `ghostty`, and parse `problems`; resolves precedence (`yours` → built-in → `ghostty`) without filtering unreadable themes so Desktop's editor can open and fix them. |
| `AppearanceSelection` | `swift/LoopflowMac/Design/AppearanceStore.swift` | **survives** | Desktop Settings UI state: `mode`, in-session memory of both sides' names, and `configValue` when saving. |
| `AppearanceStore.resolved` (stored `ThemeChoice.Resolved`) | `swift/LoopflowMac/Design/AppearanceStore.swift` | **collapsed** (replaces `resolved(_:in:)` & `theme(_:dark:in:)`) | Stores the exact `ThemeChoice.Resolved` from `answer.file.text` (and `choice.configValue` on save) so Desktop draws the same theme as Mobile even when a personal `Loopflow Light`/`Dark` override exists alongside an absent or unknown `theme:`. |
| `AppearanceStore.selection(from:)` | `swift/LoopflowMac/Design/AppearanceStore.swift` | **deleted** | Desktop-only `Result<AppearanceSelection, ThemeError>` switch that rejected whole declarations and kept session history. |
| `AppearanceStore.notice` (stored string) + `update(_:keepingNotice:)` flag | `swift/LoopflowMac/Design/AppearanceStore.swift` | **collapsed** to derived | `notice` becomes computed: the transient `failure` (import, publish, save, unreadable draft) if any, else declaration problems formatted from `resolved.problems + library.problems`. The `keepingNotice` parameter and every `notice = library.problems…` assignment go. Declaration problems show exactly while they hold. |
| "Loopflow's default for a side" | `ThemeChoice.resolve` (private helper) | **survives** (one definition) | The default name through the library, built-in only if that override is unreadable. Replaces three spellings: `AppearanceSelection()` names, `?? .light/.dark` in Mobile, and `theme(_:dark:in:)`'s fallback. |
| `chosen_files(None)` early return | `rust/loopflow-execution/src/engine/config/theme.rs` | **deleted** | The Machine always looks for the two default names next to the declared ones, so Mobile's library can hold the same override Desktop reads from disk. |
| `AppearanceStore.draft` & `update(_:)` readability guard | `swift/LoopflowMac/Design/AppearanceStore.swift` | **survives** | Live editor preview keeps the last readable appearance and disables Apply while editing an unreadable draft. |
| `MachineThemeAnswer.resolved()` local `readable` + `switch` | `swift/LoopflowMobile/MachineThemeAnswer.swift` | **deleted** | Replaced by `ThemeChoice.resolve(file.text, in: library)`. |
| `MachineConnection.themes` tuple `(light:dark:)` | `swift/LoopflowiOS/MachineConnectionView.swift` | **collapsed** | Replaced by `ThemeChoice.Resolved`. |

**Migration-only pieces:** None. No database, wire, or config format migration.

## Shared resolution rule & data structures

In `swift/LoopflowDesign/Tokens/ThemeChoice.swift`:

```swift
public extension ThemeChoice {
    /// A declared name that is not what draws.
    enum Problem: Equatable, Sendable {
        case unknown(String)
        case unreadable(String, [String])
    }

    /// What a declaration draws. Pure in the declaration and the library.
    struct Resolved: Equatable, Sendable {
        public let light: ThemeDefinition
        public let dark: ThemeDefinition
        /// False when one name pins both appearances.
        public let followsSystem: Bool
        /// Declared names that resolved in the library (unreadable included, so Desktop's editor
        /// can open and fix them). Nil when absent, unknown, or the unstated side of a single name.
        public let declaredLight: String?
        public let declaredDark: String?
        public let problems: [Problem]
        public func theme(dark: Bool) -> ThemeDefinition { dark ? self.dark : light }
    }

    /// The raw `theme:` text, nil or blank included.
    static func resolve(_ declaration: String?, in library: ThemeLibrary) -> Resolved
}
```

Resolution rules:
1. A name draws its theme when `library.resolve(name)` finds it (`yours` → built-in → `ghostty`) and `theme.readabilityErrors.isEmpty`.
2. **Default for a side** is the name `ThemeDefinition.light.name` / `ThemeDefinition.dark.name` under rule 1. If a personal override of that name is unreadable, the bundled `ThemeDefinition.light` / `.dark` draws and `.unreadable(name, errors)` is recorded. There is no other fallback.
3. Absent, blank, `,`, and every pair (`light:A,dark:B`, partial pairs) resolve each side independently with `followsSystem == true`: a stated name under rule 1; an unstated side is the default for that side; a stated name that is unknown or unreadable draws the default for that side and records its `Problem`. `declaredLight`/`declaredDark` hold a stated name that resolved in `library` (even if unreadable) and are `nil` when unstated or unknown.
4. A single name found in `library` pins its side (`followsSystem == false`), setting `declaredDark` if `theme.isDark` else `declaredLight`. Readable: it draws in both appearances. Unreadable: the default for its side draws in both and `.unreadable(name, errors)` is recorded.
5. An unknown single name has no side: it resolves as absent (rule 3) and records `.unknown(name)`.
6. `problems` is ordered light before dark and deduplicated (so `light:Onxy,dark:Onxy` or `light:Broken,dark:Broken` reports the name once).

Invariant the rules buy (assert it in `ThemeChoiceTests`): with `problems == []`, each side draws exactly the library theme Desktop's Settings selects for that side. Settings never highlights a theme the window is silently not drawing.

## Source of truth & affected surfaces

- **Canonical source:** Machine's `config.theme` response (wire fixtures `tests/fixtures/dto/theme_declaration.json` and `tests/fixtures/dto/theme_choices.json`, unchanged; `names()` keeps mirroring `ThemeChoice.parse`).
- **Machine (`rust/loopflow-execution/src/engine/config/theme.rs`):** `chosen_files` looks for `Loopflow Light` and `Loopflow Dark` in addition to `names(value)` (deduplicated), for an absent `theme:` too; the `None` and empty-names early returns go. Response shape is unchanged. A Rust test pins the two names against `swift/LoopflowDesign/Themes/Catalogue/` filenames and covers absent `theme:` with a personal `Loopflow Light` file. A Machine on an older server sends no default-named files, so Mobile draws the bundled default there until the server updates; no compatibility code.
- **Shared resolver:** `ThemeChoice.resolve(_:in:)` in `LoopflowDesign`.
- **LoopflowMobile (`swift/LoopflowMobile/MachineThemeAnswer.swift`):** `resolved()` returns `ThemeChoice.Resolved` by populating `ThemeLibrary` from `themes` and calling `ThemeChoice.resolve(file.text, in: library)`.
- **LoopflowiOS (`swift/LoopflowiOS/MachineConnectionView.swift`):** `MachineConnection` stores `private var themes = ThemeChoice.resolve(nil, in: ThemeLibrary())`, uses `themes.theme(dark: dark)` in `theme(dark:)`, resets to `ThemeChoice.resolve(nil, in: ThemeLibrary())` on cache miss or `forget(_:)`. Stays silent on `problems`.
- **LoopflowMac (`swift/LoopflowMac/Design/AppearanceStore.swift`):**
  - Stores `private var resolved = ThemeChoice.resolve(nil, in: ThemeLibrary())`.
  - `init`: loads `library`, sets `resolved = ThemeChoice.resolve(nil, in: library)`, `effectiveTheme = resolved.theme(dark: systemDark)`.
  - `reload()`: sets `resolved = ThemeChoice.resolve(answer.file.text, in: library)`. Updates `selection` directly from `resolved` with zero `switch` over `ThemeChoice`:
    - If `resolved.followsSystem`: `selection = AppearanceSelection(mode: .system, light: resolved.declaredLight ?? ThemeDefinition.light.name, dark: resolved.declaredDark ?? ThemeDefinition.dark.name)`.
    - Else: `selection.mode = resolved.light.isDark ? .dark : .light`; sets `selection.light` if `declaredLight != nil` and `selection.dark` if `declaredDark != nil` (preserving the other side's in-session memory).
  - `notice` is computed, never assigned from declaration state: `failure ?? declarationNotice`, where `private var failure: String?` holds transient errors (import, publish, save, unreadable draft preview) and `declarationNotice` formats `resolved.problems` then `library.problems`:
    - `.unknown(name)` → `No theme named “\(name)”: using Loopflow’s default. Fix theme: in \(config) with a built-in name or a file in \(paths.themes.path).`
    - `.unreadable(name, errors)` → `errors.map { "\(name): \($0)" }` (matches `draftErrors`).
  - `choose(_:...)` and `apply()`: set `resolved = ThemeChoice.resolve(selection.configValue, in: library)` after saving `selection.configValue`.
  - `setSystemDark(_:)`: calls `update(resolved.theme(dark: dark))`.
  - `update(_:)`: loses `keepingNotice`; a successful update clears `failure`, a failed one sets it. Keeps its readability guard for live draft previews and publishes `retaining: resolved.theme(dark: systemDark).id`. Declaration problems therefore survive mode toggles, appearance switches, and cancel without any call site remembering to keep them.
- **Absent / error states:**
  - Server read failure (`config.theme` fails): unchanged — Desktop sets `readFailure` and keeps `effectiveTheme`; Mobile keeps its cached `themes`.
  - Unparseable file in `~/.lf/themes` or Ghostty directory: skipped during library load (`ThemeLibrary.load` appends parse error to `library.problems`; Mobile skips malformed personal files so built-in/Ghostty fallback stays available).
- **Docs (written in place):**
  - `swift/LoopflowDesign/Themes/README.md` — added shared `Theme resolution` section above `Loopflow Mobile` and updated `Loopflow Mobile` to note `Loopflow Light` / `Loopflow Dark` files are sent even when `theme:` is unset.
  - `docs/surfaces.md` — pointed Mobile's missing-theme link at `swift/LoopflowDesign/Themes/README.md#theme-resolution`.
  - `docs/server.md` — updated `config.theme` description to include `Loopflow Light` and `Loopflow Dark`.

## Boundaries & security

- Pure in-memory resolution over an already-loaded `ThemeLibrary` (24 built-ins plus local/sent theme files); no I/O, network, or persistence changes.
- Built-in themes are asserted `readabilityErrors.isEmpty` at load (`ThemeDefinition.builtins`), so the last fallback always renders and passes Ghostty config validation.
- The Machine opens two more fixed, exact filenames under the same bounds as declared names; nothing caller-controlled is added.
- No changes to auth, secrets, outbound data, file-size/symlink bounds (256 KiB regular UTF-8 files in Rust and Swift), or install/release publishing. `lf security-review` is not needed.

## What goes

- Delete `AppearanceStore.selection(from:)` and its `Result<AppearanceSelection, ThemeError>` / "keeps the last good choice" doc comment.
- Delete `AppearanceStore.resolved(_:in:)` and `AppearanceStore.theme(_:dark:in:)` (`selectedTheme` falls back through the shared default instead).
- Delete `update`'s `keepingNotice` parameter and the stored-`notice` assignments from `library.problems`.
- Delete `chosen_files`'s `None` early return and `files`'s empty-names return in `theme.rs`.
- Delete the `readable` closure and `switch` in `MachineThemeAnswer.resolved()`.
- Delete the `(light: ThemeDefinition, dark: ThemeDefinition)` tuple in `MachineConnection` and in `MachineThemeAnswerTests.resolved(_:_:)`.
- Replace `ThemeTests.outsideEditsReloadAndUnknownNamesKeepTheLastGoodTheme`'s last-good expectation with Loopflow Dark at `systemDark: true`, notice naming “Onxy” and `configPath`, and recovery on the next valid edit.
- Rewrite the Mobile-only fallback sentence in `swift/LoopflowDesign/Themes/README.md`.
- **Exclusions:** No wire DTO shape changes, no Rust beyond `theme.rs`, no `release/unreleased/` note, no new SwiftUI views/controls, no Mobile problem notice UI, no changes to `ThemeChoice.parse` or `tests/fixtures/dto/theme_choices.json`, and no changes to draft-preview behavior.

## Passes

1. **Shared resolver & unit table (`LoopflowDesign` + `ThemeChoiceTests`).**
   Implement `ThemeChoice.Problem`, `ThemeChoice.Resolved`, and `ThemeChoice.resolve(_:in:)` in `swift/LoopflowDesign/Tokens/ThemeChoice.swift`. Add pure table-driven `swift/LoopflowTests/ThemeChoiceTests.swift` covering rules 1–7: `nil`/blank/`,`, readable single light/dark, unknown single, unreadable single dark/light, full & partial pairs, dark theme in light slot, unknown/unreadable pair sides, duplicate failing names (`light:Onxy,dark:Onxy`, `light:Broken,dark:Broken`), personal `Loopflow Light` override drawing for `nil`, `dark:Fig`, `Onxy`, and the explicit name alike, an unreadable personal `Loopflow Dark` (bundled built-in + problem), and the no-problem invariant across the table. Run `ThemeChoiceTests`.
   Same pass, Machine: `theme.rs` sends default-named files; run `cargo test -p loopflow-execution --lib engine::config::theme::`.
2. **Mobile & Desktop onto `ThemeChoice.resolve` + parity tests.**
   - Update `swift/LoopflowMobile/MachineThemeAnswer.swift`, `swift/LoopflowiOS/MachineConnectionView.swift`, `swift/LoopflowTests/MachineThemeAnswerTests.swift` (private helper return type → `ThemeChoice.Resolved`), and add a single-name unreadable check in `swift/LoopflowiOSTests/MachineThemeTests.swift`.
   - Update `swift/LoopflowMac/Design/AppearanceStore.swift` per **Source of truth & affected surfaces**, deleting `selection(from:)`, `resolved(_:in:)`, and `theme(_:dark:in:)`.
   - Update `swift/LoopflowTests/ThemeTests.swift`: update the unknown-name reload test and add the Desktop/Mobile parity test against `withThemeServer` across all divergent declarations in both appearances, plus verifying the declaration notice persists across `setSystemDark`, `applyMode`, and customize → cancel.
   - Run `ThemeChoiceTests|MachineThemeAnswerTests|ThemeTests|ThemeWorkflowTests|AppAppearanceTests`.
3. **Docs & visual verification.**
   - Update `swift/LoopflowDesign/Themes/README.md` with one shared fallback rule.
   - Render and inspect Settings → Appearance screenshots (`uv run python scripts/loopflow-dev.py screenshots` / offscreen capture for `theme: light:Folio,dark:Onxy` in both system dark and light appearances, plus `Loopflow Dark`, `Loopflow Light`, and `Terracotta` per `DESIGN.md`) before publishing.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed. Settings → Appearance and window header/banner geometry are unchanged.
- **Hierarchy.** Unchanged; the notice remains one line of existing `Text` above the chooser in Settings → Appearance and the existing top banner in `AppAppearance`.
- **Surfaces and themes.** Reuses existing `LoopflowDesign` themes and `ThemeChooser` / `AppAppearance` primitives. The only visible change is which bundled theme draws when a declared name is unknown or unreadable, and that the notice remains visible when toggling system Light/Dark.
- **Visual verification.** Render real screenshots (`uv run python scripts/loopflow-dev.py screenshots`) and inspect Settings → Appearance with `theme: light:Folio,dark:Onxy` in both system appearances (Loopflow Dark + notice; Folio + notice) alongside `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing.

## Deferred findings

For `ship-review`; none blocks this work.

- **`Resolved` carries Desktop's selection.** `followsSystem`, `declaredLight`, `declaredDark` are `AppearanceSelection` minus in-session memory; Mobile reads only `theme(dark:)`. Kept because the alternative is Desktop re-parsing the declaration, which is the duplicate switch this work deletes. Revisit if a third reader appears.
- **Unreadable single name keeps its side** (rule 4) while an unknown one follows the system (rule 5). Deliberate: the file still states a side and Desktop needs a mode to open it in the editor.
- **Mobile is silent about problems.** `Resolved.problems` makes a notice cheap; none designed. Separate outcome, small.
- **Dark theme in the light slot** (`light:Fig,dark:Fig`) draws correctly but Settings' light list has no highlighted row. Unchanged from main; note only.
- **Rust and Swift each spell the two default names.** Pinned by the catalogue-filename test rather than a shared fixture.
