# 1166e2 open assumptions

- **Sample ground: desk underlay (assumed).** The sample paints `selectionFill` over `desk`, not straight over the card's `background`. Desk is the sidebar's ground and the only one of the two with a checked contrast. The alternative (no underlay) is one line shorter and matches selection inside a pane in dark themes; in light themes with `background != surface` it is unaudited.
- **Editor relabel included (assumed).** "Work selection / Selected fill / File selection tint" → "Selection / Text selection fill / Row selection tint". Not in the brief; included because after the preview moves, "Selected fill" names something no row uses. Drop slice 2 if those labels are deliberate wording.
- **A whisper sample may be too faint to sell a theme.** At 11–13% opacity the sample is far quieter than today's solid block. That is the truth of the sidebar, but if the card reads empty in screenshots, the question is whether the real selection is too faint, not whether the preview should lie.
- **Unused role.** `workSelectedSecondaryText` paints nothing. Removing it is a theme-file format change; left as an unfiled follow-up.
