# Open questions — 4fd6d7

Assumptions taken (all reversible):

1. **The command palette folds too.** The brief names six Desktop fields; `PaletteShell` in
   LoopflowDesign is a seventh magnifier field. Folding it lets `leadingIcon` leave the public
   init, so a hand-made search field stops compiling. Cost: the palette shows a clear button while
   it holds text. If that reads as clutter in the screenshot, raise it at ship-review as one
   rule for every Desktop `InputField.search`; no palette-only variant (concept-review).
2. **`trailingHint` is deleted.** Its only caller is a catalog sample; `InputField.trigger` covers
   the "Search ⌘K" look.
3. **A new `InputField.code` factory** carries the mono face for the YAML editor, rather than a
   public font parameter on every field.
4. **Escape does not clear inside `.search`.** Sheets (`WorkBindSheet`, `WorkRoutingScopeSheet`)
   and `PaletteShell` need Escape to dismiss. Settings keeps its own `onExitCommand`.
5. **The memory editor moves from `surface` + `borderStrong` to the standard well.** A small
   visible change; judged the point of the Task.

Verified during kickoff probes:

- **Compact 24 pt well height:** `HitTarget.minimum == HitTarget.control == 24`,
  `InterfaceDensity.compact.controlHeight == 24`, `InputWell` sets `flexible = false`,
  `padding(.vertical, 0)`, and `frame(minHeight: 24, maxHeight: 24)` for `.one`, and
  `RexIconButton` is `24×24`. The 124 pt catalog sample fits the text, magnifier and clear button in Compact.
- **Design ratchet baseline:** Deleting `WorkMemoryView.fieldBackground` drops `LoopflowMac` by
  1 `shapeConstructor` (`15 → 14`) and 2 `paletteReference` (`107 → 105`), which
  `DesignRatchetTests` requires updating in `design_ratchet_baseline.json`.
- **Real grounds (`on:`):** `SettingsWindow` sidebar sits on `\.desk`, and both `WorkMemoryView`
  inputs sit on `\.background`.
- **YAML bytes on macOS (probe, 2026-12-28):** a SwiftUI `TextEditor` keeps quote and dash
  substitution on; `.autocorrectionDisabled()` turns off spelling correction only. Same on main,
  so not a regression. Per the earlier direction it stays out of this change; it is the first
  entry under `## Deferred findings` in `plan.md`.
- **Private state is one `role`** (`plain`, `search`, `code`), not `isSearch` plus a stored font
  (concept-review; reversible, private to `Controls.swift`).

Verified during implementation:

- The catalog's Controls page compressed the two-line reply in Comfortable at 720×1152.
  At 720×1240 both lines show. The search sample now exercises the outliner's minimum width
  of 124 pt. The catalog paints its controls on `\.desk`, so the samples name that ground.
- Kept the command palette clear button. The companion captures show it fits alongside
  “resume” across Loopflow Dark, Loopflow Light, and Terracotta without hiding the results.

During compression:

- Both `InputField.trigger` callers open search and pass the same magnifier. Let the trigger own it, as `InputField.search` does. The shortcut and title still come from each caller.
