### Retired unused theme keys and simplified status color editing

Built-in themes and exported personal themes no longer include four unused
status keys:

- `loopflow-available-ink`
- `loopflow-available-fill`
- `loopflow-stopped-ink`
- `loopflow-stopped-fill`

Existing personal themes in `~/.lf/themes` and Ghostty themes that still set
these keys continue to load without manual edits. **Import file…** lists each
retired key under the theme name (`was retired; not applied.`), and clicking
**Apply** in **Settings → Appearance → Customize** writes the theme with
current keys only. Older Loopflow versions ignore the missing keys and derive
them automatically.

In **Settings → Appearance → Customize**, the **Activity** color group is now
**Status** with three pickers (**Warning**, **Error**, and **Success**) that
match the status inks Desktop and Mobile paint. Web-only keys
(`loopflow-working-ink`, `loopflow-working-fill`, `loopflow-warning-fill`,
`loopflow-failure-fill`, and `loopflow-success-fill`) remain in theme files for
Review pages and the website. Their contrast no longer blocks **Apply** on
Desktop or causes Mobile to fall back to a default theme.
