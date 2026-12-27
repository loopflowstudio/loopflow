### Personal themes checked for selected diff line contrast

Personal themes in `~/.lf/themes` that explicitly declare `loopflow-text` and
`loopflow-accent-ink` must now hold at least 4.5:1 contrast on the selected
diff line (24% `loopflow-accent-ink` over the focused stage, unfocused stage,
and code well). If an existing personal theme fails this check, Desktop
reports the failing pair and refuses to apply it until updated in
**Settings → Appearance** (where **Apply** stays disabled until the colors
pass), and Loopflow Mobile falls back to Loopflow Light or Loopflow Dark for
that side. Built-in themes and Ghostty themes with derived app roles need no
action.
