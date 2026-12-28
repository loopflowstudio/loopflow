### Translucent, higher-contrast text selections

Desktop now paints text selections as a translucent overlay derived from
`loopflow-text-selection-fill` so diff lines, notes, and changed words show
through. The setting still controls the fill on the stage. Loopflow Light
darkens its fill from `#e5e5e2` to `#d3d3d0` for contrast in code blocks and
Chat. Loopflow Dark also darkens its fill from `#5a5c5f` to `#4e5052` so
selected text stays readable over diff words and notes.

Personal themes now require at least 1.25:1 selection contrast on plain
Desktop grounds and Mobile input fields, 1.2:1 on diff lines and words, and
4.5:1 for selected text over every plain and diff ground.

If a saved theme fails, Desktop and Mobile fall back to the preset for that
appearance. In **Settings → Appearance → Customize → Selection**, adjust
**Text selection fill** or **Selected text** until **Apply** is enabled. For a
saved copy of Loopflow Light, use `#d3d3d0`. For Loopflow Dark, use `#4e5052`.
Or remove `loopflow-text-selection-fill` from `~/.lf/themes/<name>` to let
Loopflow choose the fill.
