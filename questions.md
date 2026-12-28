# Open questions — 4fd6d7

Assumptions taken (all reversible):

1. **The command palette folds too.** The brief names six Desktop fields; `PaletteShell` in
   LoopflowDesign is a seventh magnifier field. Folding it lets `leadingIcon` leave the public
   init, so a hand-made search field stops compiling. Cost: the palette shows a clear button while
   it holds text. If that reads as clutter in the screenshot, the fallback is a private
   palette-only variant inside LoopflowDesign, not a public `leadingIcon`.
2. **`trailingHint` is deleted.** Its only caller is a catalog sample; `InputField.trigger` covers
   the "Search ⌘K" look.
3. **A new `InputField.code` factory** carries the mono face for the YAML editor, rather than a
   public font parameter on every field.
4. **Escape does not clear inside `.search`.** Sheets need Escape to dismiss. Settings keeps its
   own handler.
5. **The memory editor moves from `surface` + `borderStrong` to the standard well.** A small
   visible change; judged the point of the Task.

Unverified, check during implementation:

- Whether a macOS SwiftUI `TextEditor` rewrites straight quotes and `--` in the YAML editor
  (smart quotes and dashes), and whether `.autocorrectionDisabled()` stops it. The raw editor on
  main has the same exposure, so this is not a regression either way. If substitution happens and
  the modifier does not stop it, file a separate Task rather than reaching into `NSTextView` here.
- Whether the 24 pt clear button fits the Compact 24 pt well without growing it. The catalog
  already renders `.search` with text on Desktop; confirm in the PNG.
