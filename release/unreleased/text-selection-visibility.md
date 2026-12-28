### Personal themes checked for text selection visibility

`loopflow-text-selection-fill` now requires at least 1.25:1 contrast across all
six plain grounds: `desk`, `stage`, `unfocused stage`, `surface`, `code well`,
and `request tint`. **Loopflow Light** moves its built-in fill from `#e5e5e2`
to `#d3d3d0` so selections stay visible in code blocks and Chat messages.

If a theme in `~/.lf/themes` (including a copy previously saved from
**Customize** on Loopflow Light) fails the check, darken **Selection → Text
selection fill** in **Settings → Appearance → Customize**, or remove the
`loopflow-text-selection-fill` line from `~/.lf/themes/<name>` so Loopflow
derives a readable fill automatically. Desktop names each failing ground and
disables **Apply** until it passes. Loopflow Mobile falls back to Loopflow
Light or Loopflow Dark for that side. Built-in and fully derived themes need no
changes.
