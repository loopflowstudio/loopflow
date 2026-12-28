# Preserve Active Review Panels on In-Page Anchor Navigation

## Outcome & demo

Clicking an in-page `#anchor` link on a compiled Review page keeps every open `data-panel` open in the live document. If the anchor sits inside a hidden panel, that panel and its ancestor panels open, the page scrolls to the anchor, other panel groups stay as they were, and `location.hash` stays `#anchor`. Panel hashes (`#topic:2`, `#view:api&node:run`) and the empty hash still resolve from group defaults.

What this does **not** deliver (see `## Deferred findings` 1): once the address is `#anchor`, a *new* document opened at that address (rebuild, relaunch, shared link) shows group defaults plus the anchor's enclosing panels. The panels the reader had open in other groups are not in the address, so they are gone.

**Headless acceptance check (demo):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test integration page_tests::page_runtime_preserves_active_panels_on_anchor_hashchange < /dev/null
```

## Concepts

- **The fragment is one address with two meanings.** `#group:key&…` names panel state; `#id` names an element. The browser gives a page one fragment, so a page is at a panel address *or* an anchor address, never both.
- **A panel address is complete**: it resets every group to its default, then applies the named keys. That is what makes `#topic:2` mean the same thing on a fresh load and on a live page.
- **An anchor address is relative**: it means "show this element". It changes only the groups that hide the element. On a fresh document "what was open" is the defaults, so one rule covers load and `hashchange`.
- `active` is the single owner of live panel state. Seeding it with `defaults` removes the load-versus-`hashchange` distinction the earlier draft carried as an `initial` flag.

## Noun inventory

| Noun | Disposition | Role / reason |
| --- | --- | --- |
| `panels` (`Map<string, Element>`) | survives | Authored `data-panel` keys to elements inside `mainEl`. |
| `defaults` (`Map<string, string>`) | survives | First key per group in source order; the base of every panel address. |
| `active` (`Map<string, string>`) | survives, now seeded from `defaults` | Displayed key per group. An anchor address edits it; a panel address replaces it. |
| `panelKeysFor(target)` | extracted from `revealElement` | The one ancestor-panel walk, shared by note jumps (`revealElement`, which also writes the panel hash) and anchor addresses (which must leave the hash alone). |
| `applyHash()` | survives, reshaped, no parameter | Reads the fragment as a panel address or an anchor address. |
| `applyHash(initial)` flag | deleted | `active = new Map(defaults)` makes load and `hashchange` the same case. |
| `hashTarget(hash)` helper | deleted | Three inline lines. The `mainEl.contains` guard it carried is redundant: `panelScope` already returns `mainEl` for any element outside it, so `panelKeysFor` is `[]` and nothing changes. |
| `revealed` + conditional `apply` | collapsed | `apply(enclosing)` always runs (idempotent); only the extra scroll is conditional. |
| `lf page build` inside the runtime test | deleted | Node has no HTML parser, so the built page contributed only the runtime text. The test runs `PAGE_RUNTIME_JS` itself. |
| Panel persistence store / Swift hash filter / rewriting `location.hash` | not added | Rewriting breaks `:target` and anchor history; Swift state would duplicate the fragment the hosts already carry. |

No storage tables, migrations, CLI flags, or wire DTOs change.

## Mechanism

In `rust/loopflow-definitions/src/builtins/page/runtime.js` (shipped in 275bff064; probe at `rust/loopflow/tests/fixtures/page_panels.mjs`):

1. Extract the walk from `revealElement`:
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
2. In `wirePanels`, seed `const active = new Map(defaults);` and replace `applyHash`:
   ```js
   function applyHash() {
     const hash = window.location.hash.slice(1);
     const keys = hash.split("&").filter((key) => panels.has(key));
     if (!hash || keys.length) return apply([...defaults.values(), ...keys]);
     let id = hash;
     try {
       id = decodeURIComponent(hash);
     } catch (_) {}
     const target = document.getElementById(id);
     const enclosing = target ? panelKeysFor(target) : [];
     const hidden = enclosing.some((key) => active.get(groupOf(key)) !== key);
     apply(enclosing);
     // The browser already tried to scroll and found the target hidden.
     if (hidden) target.scrollIntoView();
   }
   window.addEventListener("hashchange", applyHash);
   applyHash();
   ```

**Transitions (probe output, groups `view:a|b`, `topic:1|2`):**

| Start | Fragment | Open panels after | Extra scroll |
| --- | --- | --- | --- |
| load | `""` | `view:a topic:1` | no |
| load | `#topic:2&view:b` | `view:b topic:2` | no |
| load | `#outside` or `#inside-1` | `view:a topic:1` | no |
| load | `#inside-2` | `view:a topic:2` | yes |
| `view:b topic:2` | `#outside`, `#missing`, `#%zz`, `#lf-page` | `view:b topic:2` | no |
| `view:b topic:2` | `#inside-2` | `view:b topic:2` | no |
| `view:b topic:2` | `#inside-1` | `view:b topic:1`, hash stays `#inside-1` | yes |
| `view:b topic:1` | `#topic:2` | `view:a topic:2` | no |
| any | `""` | `view:a topic:1` | no |

## Source of truth & affected surfaces

- **Implementation:** `runtime.js`, compiled in as `loopflow_definitions::builtins::PAGE_RUNTIME_JS` and embedded by `rust/loopflow/src/lf/commands/page/build.rs`.
- **Hosts (one runtime, no Swift changes):**
  - **Browser:** an `<a href="#anchor">` click fires `hashchange` natively.
  - **Desktop / Mobile (`ReviewPageLinks`):** `#…` clicks stay in WebKit. The host loads the document *without* a fragment and then runs `location.hash = '#' + fragment`, so a host-supplied anchor always arrives as `hashchange` on a page at defaults.
- **PR #2330 (fa3fd8) is open and not on this base.** It makes the hosts observe the live fragment and re-apply it after a rebuild or relaunch. It touches no file this Task touches, so no stacking; the two land in either order. This Task is the runtime half of that behavior.
- **Docs:** `docs/surfaces.md` already says "`#section` scrolls in place"; no edit.

## Boundaries & security

- No `lf security-review`: no auth, secrets, outbound data, or trust boundary changes. A fragment can only select among panels the author wrote and scroll to an element that exists. Malformed percent-encoding falls back to the raw fragment.
- **CI scope:** `runtime.js` and `page_tests.rs` trigger `architecture` and `rust` in `scripts/test.py`.

## Passes

Pass 1 complete in 275bff064. The focused Cargo test and headless Chromium check (.lf/scratch/check_anchor.py) passed, including hidden nested targets, real scrolling and :target.

Concept review (built, pass 1): code matches the plan; no `## Review targets` raised. Node probe rerun and passing.

## Deferred findings

1. **Panel state is lost when a new document opens at an anchor address** (*separate outcome*, ~15 runtime lines plus a product choice). Example with #2330 landed: open `view:b`, click `#outside`, run `lf page build`. The live page kept `view:b`; the rebuilt page shows `view:a`. The earlier draft called this a limitation of anchors outside every panel; it applies to every group that does not enclose the anchor. Recorded direction (fa3fd8 ship-review 2a: "keep currently open panels on non-panel hashchange") scopes this Task to the live document, so it stays. Alternative for later: the runtime handles `a[href^="#"]` clicks itself (reveal, scroll, leave the fragment on the panel address). Rebuilds would then restore panels, and Desktop already restores scroll. Cost: no `:target` styling and no Back-to-previous-anchor for in-page links. It builds on this Task's `hashchange` path, which host-supplied and deep-link anchors still need.
2. **No real page was found with an anchor into a non-default panel** (note). Searched `.lf/scratch` pages in this repository and its workspaces. The reveal is kept because without it such a link silently does nothing, and it costs two lines once `panelKeysFor` exists.
3. **Nothing in CI runs `runtime.js` in a real DOM** (*separate outcome*). The new test is the first automated execution of the runtime at all, and it uses a fake DOM. Real-browser checks live in `.lf/qa/review-marks.py` and run by hand.
4. **The runtime test shells out to `node`** (note). First Rust test to do so. CI images (`ubuntu-latest`, `macos-26`, no containers) ship it; a checkout without node fails with a message naming the cause.
5. **A fragment that is both a panel key and an element id reads as a panel address** (note). No such page found.
