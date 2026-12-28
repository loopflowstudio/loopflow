### Text-selection theme keys renamed

Loopflow Desktop renames two keys in `~/.lf/themes` on launch, preserving
custom colors. For themes in `~/.config/ghostty/themes` or files you import,
rename them by hand to keep your colors.

- `loopflow-work-selected-fill` → `loopflow-text-selection-fill`
- `loopflow-work-selected-text` → `loopflow-text-selection-ink`

Desktop ignores `loopflow-work-selected-secondary-text` and drops it the next
time you save the theme with **Apply**. Older versions ignore the new keys
and derive text-selection colors.
