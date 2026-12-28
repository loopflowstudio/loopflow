# Plan: Polish `lf page` focus-panel URL hashes and multi-map diagnostics

## Outcome & demo

Two rough edges in `lf page` review pages are fixed, and one already-landed item from the brief is verified alongside them:

1. **Prune hidden nested panel keys from the URL hash (`runtime.js`)** — Switching an outer panel hides any nested `data-panel` inside it; `select()` omits non-default keys whose enclosing panel chain is not currently active (`isVisible(key)`), keeping browser URLs and Desktop/Mobile saved visit fragments clean (for example `#view:b&topic:2` instead of `#view:b&topic:2&detail:b`, and clearing the fragment to empty when all visible panels are defaults). In-memory `active` state stays intact so returning to the outer panel restores the nested selection and re-emits its key in the hash.
2. **Preserve panel state on plain `#id` anchor `hashchange` (`runtime.js`)** — Already landed in PR #2332 (`caad76234`, Task `081d67`) and tested by `page_panels.mjs` (`page_runtime_preserves_active_panels_on_anchor_hashchange`). No rewrite needed; extend `page_panels.mjs` to cover the interaction where a hidden nested panel key is pruned from the hash and a subsequent plain `#id` anchor `hashchange` preserves active panels or reveals a hidden nested anchor.
3. **Mention `group` in multi-`<lf-map>` diagnostics (`map.rs`, `panels.rs`)** — `<lf-lens>` and `lens-group` were removed in PR #2166 (`d7dd0afed`), leaving `group` (default `"node"`) as `<lf-map>`'s only group attribute. Track each `<lf-map>`'s `(group, line)` in `Bindings`:
   - When `duplicate data-panel="<group>:<key>"` hits a `group` shared by multiple `<lf-map>` blocks (whether omitted default `"node"` or a repeated explicit `group`), append the colliding `<lf-map>` lines and tell the author to give each `<lf-map>` a distinct `group="..."`.
   - The missing-panel error stays verbatim. It already names the exact `data-panel="<group>:<key>"` to add, and "give each map a distinct group" is the wrong advice for a forgotten section (cut in concept review; the brief asks for the duplicate diagnostic only).
   - Never mention the deleted `lens-group` attribute.

**Headless acceptance check (demo):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --lib commands::page::map::tests < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test page_tests page_runtime_preserves_active_panels_on_anchor_hashchange < /dev/null
```

Both suites pass with:
- `page_panels.mjs` proving hidden nested panel keys are pruned from `location.hash` on outer panel switch (including multi-level nesting, clearing to empty hash, re-emitting on return, and surviving plain `#id` `hashchange` without resetting panel state).
- `commands::page::map::tests` proving single-map duplicate errors stay concise while multi-`<lf-map>` collisions (default `"node"` and repeated explicit `group`) name `group="..."` and the `<lf-map>` source lines, and the missing-panel error is unchanged on a multi-map page (with no mention of `lens-group`).

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
|---|---|---|
| `wirePanels` / `select` / `applyHash` (`runtime.js`) | **survives** | Owns focus-panel selection, `hidden` toggling, URL hash sync, and `hashchange` handling. Add local predicate `isVisible(key)` via existing `panelKeysFor`. |
| `panelKeysFor` (`runtime.js`) | **survives** | Already computes the full enclosing `data-panel` chain for any element; reused directly by `isVisible(key)` with zero new DOM traversal helpers. |
| `lens-group` / `<lf-lens>` (brief) | **deleted** (already in `d7dd0afed`) | Removed in PR #2166. Do not reintroduce or mention in diagnostics. |
| `Map::line` (`map.rs`) | **survives** (field on existing `Map`) | Carries the `<lf-map>` opening tag's source line from `Parser::map` to `Map::bind`, the same way `Edge::line` does, so the duplicate diagnostic cites the exact `<lf-map>` lines. |
| `Bindings::map_groups` (`panels.rs`) | **survives** (field on existing `Bindings`) | `HashMap<String, Vec<usize>>` recording `<lf-map>` source lines per group; read only by the duplicate branch of `Bindings::check`. |
| `page_panels.mjs` | **survives** | Node DOM-stub fixture wired to `cargo test`; extend stub `location.href` / `replaceState` to model hash clearing and test nested-panel pruning alongside plain `#id` anchors. |

No storage tables, migrations, CLI flags, or wire DTOs are added or changed.

## Source of truth & affected surfaces

- **Canonical panel visibility (`runtime.js`):** The DOM hierarchy under `mainEl` plus the `active` group map in `wirePanels`. A panel `key` is visible iff every key in `panelKeysFor(panels.get(key))` is active (`isActive`).
- **Consumers across hosts:**
  - **Browser (loopback or `file://`):** `history.replaceState` writes only visible non-default panel keys to `location.hash`, clearing the fragment when none remain. On `about:blank` or restricted origins, the existing `try/catch` keeps panel switching working without throwing.
  - **Loopflow Desktop (`ReviewPageLinks.observe` in `swift/Loopflow/Views/ReviewPageRules.swift` via `TaskHTMLView.swift`):** Reads `page?.url` after `replaceState` and records the cleaned fragment in `WorkVisitLog.noteTarget`; clearing to empty URL sets `fragment = nil`. No Swift changes needed.
  - **Loopflow Mobile (`MobileReviewPage.swift`):** Uses the same `ReviewPageLinks.observe` path to update the current sheet page's fragment in place. No Swift changes needed.
- **Canonical map binding check (`rust/loopflow/src/lf/commands/page/{map.rs,panels.rs}`):** `map::expand_and_check_panels` runs during `lf page build` (and `commands::page::map::tests`). Absent/error states:
  - Duplicate `data-panel` on a single-map or non-map group keeps the existing error verbatim (`<site> duplicate data-panel="..." (first declared on line N)`).
  - Duplicate `data-panel` whose group is shared by `>= 2` `<lf-map>` blocks appends the shared group name, `<lf-map>` lines, and `group="..."` hint.
  - Missing `data-panel` targeted by `<lf-node>` keeps the existing error verbatim on any page.
  - Valid pages with two `<lf-map>` blocks sharing one `group` and one shared set of non-duplicate `data-panel` sections remain allowed.

## Boundaries & security

- **Latency / scale:** `isVisible` walks `parentElement` up to `mainEl` per active group on click (typically < 20 groups, nesting depth 1–3); `map_groups` holds one `usize` per `<lf-map>` tag during compile. Sub-millisecond.
- **Recovery / compatibility:** Purely additive error wording (preserves existing error prefixes) and cleaner URL hashes; old bookmarks with extra hidden keys still load cleanly through `applyHash`.
- **Security:** No auth, secrets, outbound data, server endpoints, or new untrusted input parsing paths change. `lf security-review` is not needed.

## What goes

- No files, symbols, tests, or fixtures are deleted.
- **Explicit exclusions:**
  - Do not mention `lens-group` or `<lf-lens>` anywhere (deleted in `d7dd0afed`).
  - Do not reject multiple `<lf-map>` blocks sharing a `group` when their `data-panel`s do not collide (preserves two-arrangement maps sharing one detail pane).
  - Do not modify Swift code (`ReviewPageLinks` already observes `replaceState` URLs and empty fragments cleanly).

## Passes

This is a small, localized change across two independent surfaces (`runtime.js` + `map.rs`/`panels.rs`) — **1 pass**:

1. **Pass 1 (end-to-end runtime + compiler + tests):**
   - `rust/loopflow-definitions/src/builtins/page/runtime.js`: add `const isVisible = (key) => panelKeysFor(panels.get(key)).every(isActive);` in `wirePanels` and filter `hash` in `select(keys)` with `isVisible(key)`.
   - `rust/loopflow/tests/fixtures/page_panels.mjs`: model `window.location.href` in `replaceState` so clearing to `""` is exercised; add assertions for pruning hidden nested panel keys (single- and multi-level nesting, clearing to `""`, re-emitting on return to parent, and preserving state on subsequent plain `#id` `hashchange`).
   - `rust/loopflow/src/lf/commands/page/map.rs` & `rust/loopflow/src/lf/commands/page/panels.rs`: store `line` on `Map`, record `bindings.map_group(&self.group, self.line)` in `Map::bind`, and append the `group="..."` hint to the duplicate diagnostic in `Bindings::check` when `>= 2` `<lf-map>` blocks share the duplicate key's group.
   - `rust/loopflow/src/lf/commands/page/map/tests.rs`: add unit tests covering duplicate `data-panel` across two default `<lf-map>` blocks, duplicate `data-panel` across two repeated explicit `group="..."` maps, missing `data-panel` on a multi-map page staying unchanged, single-map duplicate staying unchanged, and two `<lf-map>` blocks sharing one `group` over one shared pane still succeeding.
   - `docs/orchestration.md` (focus-panel bullet near "Non-default selections sync to the URL hash") and `docs/surfaces.md` (same sentence): updated in `write-docs` to document that the hash carries non-default selections currently shown (pruning hidden nested panels until their parent is shown again and clearing the hash when visible groups are at defaults) and that plain `#id` anchor jumps preserve active panels.
   - Verify with the acceptance check commands plus `cargo fmt --check`.

## Updated docs

- `docs/orchestration.md`
- `docs/surfaces.md`

## Deferred findings

For `ship-review`; none blocks this pass.

- **Anchor and panel state cannot share one hash (separate outcome, small-medium).** After an in-page `#id` link the hash holds only the anchor, so a Desktop revisit (`ReviewPageLinks.arrive` sets `location.hash`) restores defaults plus the anchor's enclosing panels and drops unrelated selections such as `view:b`. Fixing it needs a hash grammar carrying both, which changes saved visit fragments.
- **Remembered nested selection lives only in memory (held tension, not a fix).** After pruning, switching back to the outer panel restores the nested tab, but a reload or Desktop revisit does not. The alternative, resetting hidden nested groups to their defaults so `active` always equals the hash, costs code and loses the restore; keep assumption 2 unless someone reports the difference.
- **Zero real multi-map pages found.** 19 `*.page.html` files across local workspaces, none with two `<lf-map>` blocks; `docs/orchestration.md` already says to give each map its own `group`. The duplicate hint is cheap and matches the docs; anything larger (banning shared groups, a missing-panel hint) has no case behind it.
- **Note (speculative):** a `data-show` that names only a nested key while its parent is hidden now changes neither the page nor the hash. Authors name the whole chain (`data-show="topic:1 detail:b"`); no fix proposed.
- **Note:** `page_runtime_preserves_active_panels_on_anchor_hashchange` will also prove pruning; rename only if the name misleads a reader of a failure.
