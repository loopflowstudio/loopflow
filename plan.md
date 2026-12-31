# Plan: Load the website without an unpinned Pico stylesheet or its CSS resets (LOO-1048)

## Outcome & demo

Every page on `loopflow.studio` (`/`, `/studio`, `/etude`, `/fantasia`, `/about`, `/download`, `/docs/*`, `/architecture/*`, and 404) loads without `@picocss/pico@latest`, without Pico's inline `--pico-font-size` `<style>`, without `data-theme="light"` on `<html>`, and without the CSS resets that existed only to undo Pico. The 5 base styles Pico previously supplied (`h4` in docs, `code` font inside `.install-code`, `.copy-btn` font/color, `.install-option h2` line-height, and `.docs-content pre code` block layout) are defined directly in `website/static/style.css`, and the portable architecture export (`docs/dev/index.html`) is regenerated to match.

**Demo (headless acceptance check):**

```bash
cd website \
  && uv run python dev.py sync-docs \
  && uv run python ../scripts/render_architecture_html.py \
  && uv run python dev.py test
```

The suite passes end-to-end under `scripts/test_network.py`, including a new assertion in `website/tests/e2e/test_faces.py` confirming zero `pico`/`picocss` `<link>` tags, inline `--pico-*` styles, `data-theme` attributes, or network requests across `/`, `/studio`, `/docs`, `/docs/work`, `/architecture`, `/download`, and `/no-such-page`, alongside `test_os_dark_mode_shows_the_light_site`, `test_keyboard_focus_shows_one_ring`, `test_axe_accessibility`, and `test_portable_architecture_matches_the_internal_surface`.

## Probe findings

Running Playwright against `website/main.py` with live Pico from jsDelivr vs. Pico removed across `/`, `/studio`, `/etude`, `/docs`, `/docs/work`, `/architecture`, `/download`, and `/no-such-page` at `1440×900` and `390×844` (plus an HTML tag inventory across all 40 routes) established:

1. **`FastHTML` already replaced `fast_app` (PR #2078).** `FastHTML.__init__` has no `pico` parameter; Pico is only loaded because `website/main.py` imports `from fasthtml.pico import picolink` and passes `picolink` in `hdrs=(...)`.
2. **Dropping Pico outright beats pinning a version.** Tests run under `scripts/test_network.py` (external egress denied) and `docs/dev/index.html` never included Pico, so tests and the portable export already ran without Pico while live browsers still loaded it. Dropping Pico eliminates that divergence and fixes four live visual defects Pico was injecting:
   - Docs sidebar (`nav.docs-nav`): Pico's `nav li` padding (`16px 8px`) and negative `nav ul`/`nav a` margins (`-8px`) inflated items from `34px` to `50px`.
   - Homepage/docs list and table text: Pico forced `#373c44` instead of `--text` (`#171615`) and `list-style: square`.
   - `/architecture` filter bar (`role="group"`): Pico's `[role="group"]` rules collapsed `.arch-filter-btn` border-radii and added `margin-left: -1px`.
   - `/download`: Pico set white text (`#fff`) on `<button class="copy-btn">` (hiding "Copied" on the white `--surface` background) and added `16px` inner padding to `pre > code` on top of `.install-code`'s own `16px`.
3. **Five real base-style gaps exposed when Pico is removed** (all 40 routes use only standard prose/layout elements — no `<form>`, `<input>`, `<select>`, `<textarea>`, `<h5>`, `<h6>`, or `<dl>`):
   - `.install-code code` (`/download`): browser UA `code { font-family: monospace }` overrides `.install-code`'s `var(--font-mono)` (`Spline Sans Mono`). Fix: `font-family: inherit;` on `.install-code code`.
   - `button.copy-btn` (`/download`): browser UA gives `<button>` `13.3333px Arial` and `buttontext`. Fix: `button { font-family: inherit; color: inherit; }` (or directly on `.copy-btn`) plus `font-size: var(--t-small); color: var(--text);` on `.copy-btn`.
   - `.install-option h2` (`/download`): inherits `body` `line-height: 1.6` (`38.4px`) instead of `1.15` (`27.6px`). Fix: `line-height: 1.15;`.
   - `.docs-content h4` (used on `/docs/work`, `/docs/surfaces`, `/docs/server`): `* { margin: 0; padding: 0; }` leaves `<h4>` at `16px` with zero margins. Fix: add `.docs-content h4` scale/margins and `h4:hover .anchor-link`.
   - `.docs-content pre code` (all docs/architecture pages): UA `code` is `display: inline`, so `<pre>` picks up `body`'s `16px / 1.6` line-box strut. Fix: `display: block;` on `.docs-content pre code`.

## Noun inventory

| Noun | Disposition | Reason / replacement |
|---|---|---|
| `picolink` (`website/main.py`) | `deleted` | Removes both `@picocss/pico@latest` `<link>` and `<style>:root { --pico-font-size: 100%; }</style>`. |
| `pico=False` (brief proposal) | `collapsed` | `FastHTML(...)` has no `pico` kwarg; deleting `picolink` from `hdrs` achieves it directly. |
| `data-theme="light"` on `<html>` (`website/main.py`) | `deleted` | Only existed to stop Pico's `@media (prefers-color-scheme: dark)` from recoloring the site. |
| Pico CSS resets (`website/static/style.css`) | `deleted` | All declarations/selectors existing only to undo Pico (enumerated under **What goes**). |
| Missing base styles (`website/static/style.css`) | `survives` | Five small rules filling UA defaults Pico previously covered (`button`, `.install-code code`, `.install-option h2`, `.docs-content h4`, `.docs-content pre code`). |
| `STYLESHEETS` (`theme.css`, `style.css`) | `survives` | Sole stylesheets served by `website/main.py` and inlined by `scripts/render_architecture_html.py`. |
| `docs/dev/index.html` | `survives` | Regenerated via `scripts/render_architecture_html.py` because it inlines `style.css`. |
| `test_os_dark_mode_shows_the_light_site` (`test_faces.py`) | `survives` | Still proves OS dark mode leaves all rendered colors unchanged without `data-theme="light"`. |
| `test_keyboard_focus_shows_one_ring` (`test_accessibility.py`) | `survives` | Still proves ≥2px focus outline and no stray focus shadow; drop stale Pico comment. |
| No-Pico request/DOM test (`test_faces.py`) | `survives` | New guard asserting no `pico`/`picocss` stylesheet, `--pico` style, `data-theme` attr, or request on any key route. |

## Source of truth & affected surfaces

- **Canonical CSS:** `website/static/theme.css` (generated from Loopflow Light; unchanged) and `website/static/style.css`.
- **HTML `<head>` assembly:** `app = FastHTML(...)` in `website/main.py`.
- **Consumers:**
  - Live site (`website/main.py`): all 40 HTML routes (`/`, `/studio`, `/etude`, `/fantasia`, `/about`, `/download`, `/docs/*`, `/architecture/*`, 404).
  - Portable architecture file (`docs/dev/index.html`): built by `scripts/render_architecture_html.py`, checked by `website/tests/test_portable_architecture.py`.
  - Website test suite (`website/tests/`): Playwright + axe under `scripts/test_network.py`.
- **Absent / error states:** No external CSS CDN dependency remains; if a static asset fails, the server returns 404 from its own origin rather than silently restyling from jsDelivr.

## Boundaries & security

- Removes an unpinned third-party stylesheet (`https://cdn.jsdelivr.net/npm/@picocss/pico@latest/css/pico.min.css`) fetched on every page load without SRI.
- No auth, credentials, secrets, or outbound telemetry changes; `lf security-review` is not needed.

## What goes

**Deleted in the same change:**
- `website/main.py`:
  - `from fasthtml.pico import picolink` and `picolink,` in `app = FastHTML(hdrs=...)`.
  - `"data-theme": "light"` in `htmlkw` and its Pico comment above `htmlkw`.
  - Stale `fast_app` reference in the route-ordering comment at line 1208.
- `website/static/style.css`:
  - `:is(a, button, summary, pre, [tabindex]):focus-visible`: remove `box-shadow: none;` and update comment (also stops clobbering `.docs-content pre`'s inset accent border on focus).
  - `.docs-content`: remove `margin: 0; padding: 0; border: 0; background: transparent; box-shadow: none;` (keep `min-width: 0;`).
  - `.docs-page-header`: remove `background: transparent;`; simplify `margin: 0 0 var(--space-48)` → `margin-bottom: var(--space-48)` and `padding: 0 0 var(--space-32)` → `padding-bottom: var(--space-32)`.
  - `.docs-nav-disclosure`: remove the `.docs-nav .docs-nav-disclosure > summary:not([role]), .docs-nav .docs-nav-disclosure[open] > summary:not([role]):not(:focus)` color override block and its Pico comment; remove `float: none; width: auto; height: auto; margin: 0; background: none; transform: none;` from `> summary::after`; remove `transform: none;` from `[open] > summary::after`. Keep `list-style: none` and `::-webkit-details-marker { display: none; }` (native browser disclosure triangle).
  - `.site-header nav`: simplify `.site-header nav details summary:focus-visible:not([role])` → `.site-header nav summary:focus-visible`; delete the `/* Pico, which fast_app loads first... */` comment; drop `margin: 0; padding: 0; border: 0;` from `details`; drop `, .site-header nav details[open] > summary` and `margin: 0; color: inherit; line-height: inherit;` from `summary`; drop `float: none; width: auto; height: auto; background: none; transform: none;` from `summary::after`. Keep `::-webkit-details-marker { display: none; }`.
  - `.home-page`: delete `.home-page article { ... }` and `.home-page .pair .halves article { ... }` completely; drop `margin: 0;` from `.home-page section`; drop `padding: 0; background: none; color: inherit; border-radius: 0;` from `.home-page code` (keep `font-family: var(--font-mono); font-size: inherit;`); drop `color: inherit;` from `.home-page p`; drop `width: auto; margin: 0; box-shadow: none;` from `.home-page .copy`.
  - `.arch-filter-btn`: drop `width: auto; margin: 0;` (keep `appearance: none;` for WebKit `<button>`).
- `website/tests/test_accessibility.py`: remove the stale Pico comment on `box_shadow` in `test_keyboard_focus_shows_one_ring`.

**Exclusions (not in scope for LOO-1048):**
- FastHTML's default JS CDN scripts (`htmx.js`, `fasthtml.js`, `surreal.js`, `css-scope-inline` from `FastHTML(htmx=True, surreal=True)`) — unused on the site, but separate from Pico and left untouched.
- `website/static/theme.css` (generated from Loopflow Light) and copy edits in `website/content.yaml` / `website/home.html`.

## Passes

### Pass 1 — Drop Pico, delete its CSS resets, fill exposed base styles, regenerate portable docs, and verify

1. **`website/main.py`**: Remove `picolink` import and `hdrs` entry, remove `data-theme="light"` from `htmlkw` (leaving `htmlkw={"lang": "en"}`), and clean up the stale Pico/`fast_app` comments.
2. **`website/static/style.css`**:
   - Delete every Pico-only reset listed in **What goes**.
   - Add the five missing base styles found by the probe:
     - `button { font-family: inherit; color: inherit; }` and `font-size: var(--t-small); color: var(--text);` on `.copy-btn`.
     - `font-family: inherit;` on `.install-code code`.
     - `line-height: 1.15;` on `.install-option h2`.
     - `display: block;` on `.docs-content pre code`.
     - `.docs-content h4` typography/margins (`font-family: var(--font-sans); font-size: var(--t-text); font-weight: 600; color: var(--text); margin: var(--space-24) 0 var(--space-8); line-height: 1.4;`) plus `h4:hover .anchor-link`.
3. **Regenerate portable export**: Run `cd website && uv run python dev.py sync-docs && uv run python ../scripts/render_architecture_html.py`.
4. **Tests**:
   - In `website/tests/e2e/test_faces.py`, add a test across `/`, `/studio`, `/docs`, `/docs/work`, `/architecture`, `/download`, `/no-such-page` asserting no `pico`/`picocss` network requests, no Pico `<link>` or `--pico` inline `<style>`, and no `data-theme` attribute on `<html>`.
   - In `website/tests/e2e/test_download.py`, assert `.install-code code` computes `"Spline Sans Mono"` and `.copy-btn` computes `--text` (`rgb(23, 22, 21)`) with `"Atkinson Hyperlegible Next"` after clicking Copy.
   - In `website/tests/test_accessibility.py`, update the stale Pico comment in `test_keyboard_focus_shows_one_ring`.
5. **Verify**:
   - Run `cd website && uv run python dev.py test` (all Playwright + axe + portable-architecture checks under `scripts/test_network.py`).
   - Run a computed-style & visual check (desktop `1440×900` and mobile `390×844`) across `/`, `/studio`, `/docs`, `/docs/work`, `/architecture`, `/download`, and `/no-such-page` verifying every element renders cleanly with zero Pico rules and zero overflow/layout regressions.
