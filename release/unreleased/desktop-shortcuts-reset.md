Loopflow Desktop replaces its preview shortcut table key and snapshot cache
filename (`desktop-snapshot.json`).

- Any saved custom shortcut from the primary window's section resets all custom
  bindings in **Settings → Shortcuts** (including **Repository** overrides) to
  defaults on first launch after upgrading. Re-record custom bindings in
  **Settings → Shortcuts**.
- First launch after upgrading loads the Work tree from the live server and
  writes `~/.lf/desktop-cache/desktop-snapshot.json`.
