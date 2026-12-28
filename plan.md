# Preserve Active Review Panels on In-Page Anchor Navigation

## Outcome & demo

Clicking an in-page `#anchor` link on a compiled Review page keeps every currently open `data-panel` active instead of resetting panel groups back to their defaults. If the `#anchor` targets an element inside a hidden panel (on a live click or on initial load/rebuild), that panel and its ancestor panels open while unrelated panel groups stay untouched and `location.hash` remains `#anchor`. Explicit panel hashes (`#topic:2`, `#view:api&node:run`) and empty hashes (`""`, from Browser Back or Desktop/Mobile clearing `fragment = nil`) still resolve from group defaults.

**Headless acceptance check (demo):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test integration page_tests::page_runtime_preserves_active_panels_on_anchor_hashchange < /dev/null
```

This builds a multi-group Review page with `lf page build`, extracts the compiled runtime script, executes it in `node` (verified available locally at v24.9.0, on `ubuntu-latest` CI, and under `scripts/test_network.py`), and asserts all 9 panel/hash transitions.

## Noun inventory

| Noun | Disposition | Role / reason |
| --- | --- | --- |
| `panels` (`Map<string, Element>`) | survives | Canonical map of authored `data-panel` keys to elements inside `mainEl`. |
| `defaults` (`Map<string, string>`) | survives | First `data-panel` key per group in source order; used on initial load, panel hashes, and empty hash. |
| `active` (`Map<string, string>`) | survives | Currently displayed `data-panel` key per group; preserved across non-panel `hashchange`. |
| `panelKeysFor(target)` | collapsed (extracted from `revealElement`) | Shared ancestor-panel walk used by both `revealElement(target)` and `applyHash(initial)`. |
| `hashTarget(hash)` | survives (helper inside `wirePanels`) | Resolves a non-panel fragment (`decodeURIComponent` with raw fallback) to an element contained in `mainEl`, or `null`. |
| `applyHash(initial)` | survives (reshaped) | Single hash-to-panel handler distinguishing empty/panel hashes from in-page anchor hashes. |
| Separate panel persistence store / Swift hash filter | deleted (not added) | Rejected: rewriting `location.hash` breaks `:target` and browser history; adding Swift-side state duplicates URL fragment ownership from PR #2330. |

No storage tables, migrations, CLI flags, or wire DTOs change.

## Mechanism

In `rust/loopflow-definitions/src/builtins/page/runtime.js`:

1. Extract `panelKeysFor(target)` from `revealElement(target)` (lines 175–181):
   ```js
   function panelKeysFor(target) {
     const keys = [];
     for (let scope = panelScope(target); scope !== mainEl; scope = panelScope(scope.parentElement)) {
       keys.unshift(scope.getAttribute("data-panel"));
     }
     return keys;
   }

   function revealElement(target) {
     const keys = panelKeysFor(target);
     if (keys.length) selectPanels(keys);
   }
   ```
2. Inside `wirePanels(redrawMaps)`, replace the 3-line `applyHash()` with:
   ```js
   function hashTarget(hash) {
     let decoded = hash;
     try {
       decoded = decodeURIComponent(hash);
     } catch (_) {}
     const target = document.getElementById(decoded) || document.getElementById(hash);
     return target && mainEl.contains(target) ? target : null;
   }

   function applyHash(initial) {
     const hash = window.location.hash.slice(1);
     const keys = hash ? hash.split("&").filter((key) => panels.has(key)) : [];
     if (!hash || keys.length) {
       apply([...defaults.values(), ...keys]);
       return;
     }
     const target = hashTarget(hash);
     const enclosing = target ? panelKeysFor(target) : [];
     const revealed = enclosing.some(
       (key) => (initial ? defaults.get(groupOf(key)) : active.get(groupOf(key))) !== key
     );
     if (initial) apply([...defaults.values(), ...enclosing]);
     else if (revealed) apply(enclosing);
     if (revealed) {
       try { target.scrollIntoView(); } catch (_) {}
     }
   }
   window.addEventListener("hashchange", () => applyHash(false));
   applyHash(true);
   ```

**Transition matrix:**
- **Initial load, `""` or `#topic:2` / `#view:b&topic:2`**: applies `[...defaults.values(), ...keys]` (unchanged).
- **Initial load, `#outside` or `#inside-1` (inside default panel)**: applies `defaults`, no extra `scrollIntoView`.
- **Initial load, `#inside-2` (inside non-default panel, e.g. deep link or rebuild)**: applies `[...defaults.values(), "topic:2"]` and calls `target.scrollIntoView()`.
- **`hashchange`, `""`** (Browser Back to bare URL, or Desktop/Mobile `fragment = nil` running `location.hash = ''`): resets to `defaults`.
- **`hashchange`, `#topic:2`** (panel link or host `ReviewPageLinks.show`): applies `[...defaults.values(), "topic:2"]`.
- **`hashchange`, `#outside` or `#missing`** (non-panel anchor outside panels or unmatched): no-op; every active panel stays open and `location.hash` stays intact.
- **`hashchange`, `#inside-2`** while `topic:2` is already active: no-op; `topic:2` stays open and browser handles scroll.
- **`hashchange`, `#inside-1`** while `view:b` + `topic:2` are active: `apply(["topic:1"])` reveals `topic:1` without resetting `view:b`, calls `target.scrollIntoView()`, and keeps `location.hash` as `#inside-1`.

## Source of truth & affected surfaces

- **Canonical implementation:** `rust/loopflow-definitions/src/builtins/page/runtime.js` (compiled into `PAGE_RUNTIME_JS` via `include_str!` in `rust/loopflow-definitions/src/builtins.rs` and embedded into `.html` by `rust/loopflow/src/lf/commands/page/build.rs`).
- **Consumers (all three hosts share this single runtime):**
  - **Browser (loopback `lf page show` and static file):** runs `runtime.js` directly. Clicking `<a href="#anchor">` fires `hashchange` natively.
  - **Loopflow Desktop (`TaskHTMLView` + `ReviewPageLinks`):** `ReviewPageLinks` lets `#...` clicks stay in WebKit, applies `fragment` changes via `location.hash = fragment ? '#' + fragment : ''`, and restores scroll offset on rewrites after `applyFragment`. No Swift changes needed.
  - **Loopflow Mobile (`MobileReviewPage` + `ReviewPageLinks`):** same `ReviewPageLinks` contract (`location.hash = ...` on fragment updates, native in-page `#...` handling). No Swift changes needed.
- **Docs:** `docs/surfaces.md` already documents "`#section` scrolls in place" and active non-default panels syncing to `#group:key`; no doc edits required.
- **Absent / error states:** malformed percent-encoding in `hash` falls back to raw `hash` in `hashTarget`; unknown IDs or elements outside `mainEl` (such as `<script id="lf-page">` or runtime chrome) resolve to `null` and leave active panels untouched.

## Boundaries & security

- **Security:** `lf security-review` is not needed. No auth, secrets, outbound data, loopback grants, or trust boundaries change. `hashTarget` checks `mainEl.contains(target)` so fragments matching runtime/stamp IDs outside `<main class="lf-page">` cannot trigger panel switches or scrolling, and `decodeURIComponent` is wrapped in `try/catch`.
- **Known limitation (kept deliberate):** if an anchor lives *outside* all `data-panel` elements and a Desktop/Mobile host later reloads the page from `fragment = "outside"` (PR #2330), the rebuilt document has only `#outside` in its URL and opens group defaults. Anchors *inside* a panel do restore their enclosing panel on rebuild because `applyHash` resolves `hashTarget` on both initial load and `hashchange`.
- **CI scope:** editing only `rust/loopflow-definitions/src/builtins/page/runtime.js` and `rust/loopflow/tests/page_tests.rs` triggers `architecture` and `rust` suites in `scripts/test.py` (no Swift/iOS/website suites).

## What goes

- Nothing deleted; no obsolete files, symbols, tests, or fixtures.
- Exclusions: no Swift host changes (`ReviewPageRules.swift`, `TaskHTMLView.swift`, `MobileReviewPage.swift`), no `base.css` or `panels.rs` changes, no docs edits.

## Passes

### Pass 1: Preserve active panels on non-panel hashchange and verify compiled runtime

- Edit `rust/loopflow-definitions/src/builtins/page/runtime.js`: extract `panelKeysFor(target)`, add `hashTarget(hash)`, and update `applyHash(initial)` inside `wirePanels`.
- Add integration test `page_runtime_preserves_active_panels_on_anchor_hashchange` in `rust/loopflow/tests/page_tests.rs` that compiles a two-group page via `lf page build`, extracts its embedded runtime script, and runs it in `node` against all 9 transitions (initial defaults, multi-group `data-show` click, `#outside` anchor, `#inside-2` anchor in active panel, `#inside-1` anchor in hidden panel preserving sibling group, `#missing` anchor, explicit `#topic:2` panel hash resetting sibling group, empty `""` hash resetting all groups, and fresh load at `#inside-2` revealing the enclosing panel).
- Verify with:
  - `node --check rust/loopflow-definitions/src/builtins/page/runtime.js`
  - `env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test integration page_tests::page_runtime_preserves_active_panels_on_anchor_hashchange < /dev/null`
  - Optional browser spot-check via Playwright (`.lf/qa/review-pages.md`) during QA.
