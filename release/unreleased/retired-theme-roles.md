### Edit status colors in Settings → Appearance → Customize

**Status** replaces **Activity** with pickers for **Warning**, **Error**,
and **Success**. Theme files keep only those three status inks. The Working
ink and status fills used on the web can no longer block **Apply** or make
Mobile fall back to a default theme.

Personal and Ghostty themes still load without manual edits. On launch,
Desktop renames `loopflow-waiting-ink` to `loopflow-warning-ink` in `~/.lf/themes`.
**Import file…** flags the retired Available, Stopped, and Working inks and
all status fills, including Waiting. **Apply** drops them from the saved theme.
