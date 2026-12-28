### Text-selection theme keys renamed

Text selection in Desktop uses `loopflow-text-selection-fill` and
`loopflow-text-selection-ink` instead of `loopflow-work-selected-fill` and
`loopflow-work-selected-text`. `loopflow-work-selected-secondary-text` is
retired.

- **Personal themes (`~/.lf/themes`):** Desktop rewrites the two renamed keys in
  place on launch, preserving custom colors. `loopflow-work-selected-secondary-text`
  is left on disk, ignored, and omitted on the next **Apply**.
- **Ghostty themes (`~/.config/ghostty/themes`):** Desktop does not modify files
  in Ghostty's folder. Rename `loopflow-work-selected-fill` to
  `loopflow-text-selection-fill` and `loopflow-work-selected-text` to
  `loopflow-text-selection-ink` by hand to keep custom colors. Otherwise Desktop
  derives text-selection colors. **Import file…** lists the old keys.
- **Downgrading:** If an older Loopflow Desktop reads a migrated file in
  `~/.lf/themes`, it ignores the new keys and derives its text-selection colors
  without error.
