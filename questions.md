# Assumptions (headless kickoff)

1. **Drop `lens-group` from multi-map diagnostics:** PR #2166 (`d7dd0afed`) removed `<lf-lens>` and `lens-group`, leaving `group` as the only grouping attribute on `<lf-map>`. Diagnostics therefore recommend `group="..."` only, never `lens-group`.
2. **Keep in-memory `active` state when pruning hidden nested keys from the URL hash:** `select()` filters hidden nested panels out of `location.hash` via `isVisible(key)` without resetting `active`, so switching away hides the key from the URL and switching back restores the nested view and re-emits its hash key.
3. **Do not ban shared `group` across `<lf-map>` blocks outright:** Warn with `group="..."` guidance only when panels collide (duplicate `data-panel`) or an `<lf-node>` misses its panel on a multi-map page, so two `<lf-map>` arrangements sharing a single detail pane remain valid.
4. **Plain `#id` anchor preservation on `hashchange` already shipped:** PR #2332 (`caad76234`, Task `081d67`) already landed this in `runtime.js` and `page_panels.mjs`; this Task keeps that implementation and extends `page_panels.mjs` to test its interaction with hidden-panel hash pruning.
