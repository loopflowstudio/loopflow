# Open questions — Task 686629

## Assumed (reversible)

- **The Composer publishes its well as the ground.** The brief asks only for a rename. A rename alone fails `surfacesPublishTheirGround` at the picker, so the modifier is the smallest passing change, and it changes the Mobile Chat selection tint inside a focused Composer. Assumed wanted, since #2361 set that rule. To keep the old tint, the Composer would need an exemption in the discipline test instead.
- **Spelling `codeWell(edgeToEdge:)`.** Chosen over flipping `.codeWell()` to unshaped (which would mirror `.ground(_:)` but changes four rounded-row callers).

## Not verified

- Whether the Composer actually reaches the bottom safe area on iPhone today. The design preserves the bleed either way; the Simulator capture settles it.

## Left out of scope

- `surfacesPublishTheirGround` does not see through a ternary. `ChatComposerView.swift:74` (`stageFocused ? palette.stage : Color.clear`) and `RepositoryCard.swift:45` paint grounds unpublished. Tightening the regex would flag both.
- The Busy send mode picker is a well on a well (about 10% ink) when the pane is focused and a single well when it is not. `WorkPaletteTests` checks `textTertiary` on one well only.
