### Edit status colors in Settings → Appearance → Customize

**Status** replaces **Activity** with three pickers for **Warning**, **Error**,
and **Success**. Theme files now store only those three status inks; the
Working ink and four status fills painted on Review pages and the website are
no longer part of theme files, so they never block **Apply** or cause Mobile to
fall back to a default theme.

Existing themes in `~/.lf/themes` and `~/.config/ghostty/themes` keep loading
without manual edits. Desktop renames `loopflow-waiting-ink` to
`loopflow-warning-ink` in `~/.lf/themes` on launch. **Import file…** flags
`loopflow-available-ink`, `loopflow-available-fill`, `loopflow-stopped-ink`,
`loopflow-stopped-fill`, `loopflow-waiting-fill`, `loopflow-working-ink`,
`loopflow-working-fill`, `loopflow-warning-fill`, `loopflow-failure-fill`, and
`loopflow-success-fill` as retired and leaves the source untouched. **Apply**
omits them when saving a theme in `~/.lf/themes`.
