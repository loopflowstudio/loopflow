# Assumptions (headless kickoff)

1. **Drop `lens-group` from multi-map diagnostics:** PR #2166 (`d7dd0afed`) removed `<lf-lens>` and `lens-group`, leaving `group` as the only grouping attribute on `<lf-map>`. Diagnostics therefore recommend `group="..."` only, never `lens-group`.
2. **Keep in-memory `active` state when pruning hidden nested keys from the URL hash:** `select()` filters hidden nested panels out of `location.hash` via `isVisible(key)` without resetting `active`, so switching away hides the key from the URL and switching back restores the nested view and re-emits its hash key.
3. **Hint on duplicates only; do not ban shared `group`:** The `group="..."` guidance is appended only to a duplicate `data-panel` whose group is shared by two or more `<lf-map>` blocks, so two arrangements sharing one detail pane stay valid. The missing-panel error is left verbatim (concept review cut that hint: the error already names the exact key, the brief asks for the duplicate diagnostic only, and no multi-map page exists locally to justify a heuristic).
4. **Plain `#id` anchor preservation on `hashchange` already shipped:** PR #2332 (`caad76234`, Task `081d67`) already landed this in `runtime.js` and `page_panels.mjs`; this Task keeps that implementation and extends `page_panels.mjs` to test its interaction with hidden-panel hash pruning.
5. **Docs follow the hash change:** `docs/orchestration.md` and `docs/surfaces.md` say non-default selections sync to the hash; this Task rewords both to "selections currently shown".

6. Pass the opening line from tag.site directly to Map::bind. The caller already has the tag, so Map needs no extra field.

7. Keep map groups and lines in source order and scan them only on the first duplicate. Rendering first lets binding reuse the owned group string.
