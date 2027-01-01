# Move screenshot catalog index to `lf page build`

## Outcome & demo

`uv run python scripts/loopflow-dev.py screenshots --catalog` emits a body-only `.lf/scratch/screenshots/catalog/index.page.html` and compiles it to `index.html` with `lf page build` instead of hand-writing an unstamped HTML page. Every catalog capture carries a SHA-256 `#lf-page` stamp so the catalog renders images in Desktop **Companion → Review**, Mobile **Review**, and browser loopback (`lf page show`), supports image marking straight into Chat/Steer, and retains cleanly at merge without triggering **Files beside this page did not load**.

**Headless acceptance check:**
```bash
uv run python scripts/loopflow-dev.py screenshots --catalog
uv run python - <<'PY'
import json, re
from pathlib import Path
cat = Path(".lf/scratch/screenshots/catalog")
html = (cat / "index.html").read_text(encoding="utf-8")
m = re.search(r'<script type="application/json" id="lf-page">(.*?)</script>', html, re.S)
assert m, "missing #lf-page stamp"
stamp = json.loads(m.group(1))
pngs = sorted(p.name for p in cat.glob("*.png"))
assert sorted(img["src"] for img in stamp["images"]) == pngs
assert stamp["path"] == ".lf/scratch/screenshots/catalog/index.html"
assert all(img["path"] == f".lf/scratch/screenshots/catalog/{img['src']}" for img in stamp["images"])
assert 'class="capture-grid"' in html and ".capture-grid {" in html and "<a href=" not in html
print(f"OK: {len(pngs)} stamped PNGs, {len(html)/1024:.1f} KiB compiled HTML")
PY
lf page show .lf/scratch/screenshots/catalog/index.html --print
```

## Latency probe measurements (decision gate)

Measured on the live design catalog from this checkout: **86 PNGs / 29.93 MiB** raw (max single PNG: 567.2 KiB) plus a **78-PNG / 28.09 MiB** subset matching the Task brief.

- **`lf page build` compile time (86 PNGs / 29.93 MiB):** `164.4 ms` → `156.1 KiB` compiled HTML (from `16.7 KiB` `.page.html`; well under `MAX_FILE_BYTES` 1 MB and `ReviewPage.maxBytes` 256 KiB).

| Host & transport | Catalog | DOM ready | First 4 images decoded | All images fetched (`blob:`) | All images decoded | `readImage` sum | App `phys_footprint` delta | Errors |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| Desktop `TaskHTMLView` + local `lf server` (`workspace.file.read` Unix socket) | 78 PNGs (28.09 MiB) | 365.5 ms (HTML 33.0 ms) | 500.6 ms (1st: 367.2 ms) | 1,503.1 ms | 1,503.1 ms (78/78) | 1,042.5 ms | +3.2 MiB | 0 |
| Desktop `TaskHTMLView` + local `lf server` (`workspace.file.read` Unix socket) | 86 PNGs (29.93 MiB) | 128.9 ms (HTML 6.1 ms) | 147.8 ms (1st: 129.2 ms) | 1,463.5 ms | 1,511.7 ms (86/86) | 1,195.5 ms | +2.5 MiB | 0 |
| Desktop `TaskHTMLView` + `lf server` + 25 ms Tailscale RTT | 78 PNGs (28.09 MiB) | 246.5 ms | 435.6 ms (1st: 262.3 ms) | 4,746.5 ms | 4,746.5 ms (78/78) | 4,401.4 ms | +0.3 MiB | 0 |
| Desktop `TaskHTMLView` + direct disk (no server RPC) | 78 / 86 PNGs | 196.6 / 197.8 ms | 197.2 / 199.0 ms | 297.6 / 243.8 ms | 297.6 / 243.8 ms | 8.1 / 7.1 ms | +1.1 / +0.2 MiB | 0 |
| Mobile `MobileReviewPage` (iOS Sim 375 pt) + `HeldServer` WS (0 ms RTT, eager) | 78 PNGs (28.09 MiB) | 1,592.2 ms | 1,618.5 ms (1st: 1,608.0 ms) | 2,131.8 ms | 2,131.8 ms (78/78) | 397.4 ms | +0.1 MiB | 0 |
| Mobile `MobileReviewPage` (iOS Sim 375 pt) + `HeldServer` WS (0 ms RTT, eager) | 86 PNGs (29.93 MiB) | 1,568.2 ms | 1,591.1 ms (1st: 1,568.6 ms) | 2,139.2 ms | 2,139.2 ms (86/86) | 423.0 ms | +0.1 MiB | 0 |
| Mobile `MobileReviewPage` (iOS Sim 375 pt) + `HeldServer` WS (0 ms RTT, `loading="lazy"`) | 78 / 86 PNGs | 2,708.0 (cold) / 1,556.1 ms | 3,156.9 / 2,042.8 ms | 3,260.7 / 2,130.8 ms | 8/78, 8/86 visible | 402.4 / 425.2 ms | +6.8 (cold) / -0.2 MiB | 0 |
| Mobile `MobileReviewPage` (iOS Sim 375 pt) + `HeldServer` WS + 25 ms Tailscale RTT (eager) | 78 PNGs (28.09 MiB) | 1,523.0 ms | 1,646.6 ms (1st: 1,559.2 ms) | 4,114.6 ms | 4,114.6 ms (78/78) | 2,465.5 ms | +0.0 MiB | 0 |

**Verdict:** Switch `screenshots --catalog` directly to `lf page build` with **no `runtime.js` or `ReviewPageBridge` transport changes**. Above-the-fold images paint in 148–501 ms on Desktop and within +23–124 ms of iOS WebKit startup on Mobile (even at 25 ms Tailscale RTT), all 86 captures finish in 1.5–2.1 s locally (4.1–4.7 s at 25 ms RTT), and app memory stays flat (+0.1–3.2 MiB).

Two probe findings shape the generated markup:
1. **Drop `loading="lazy"` on catalog `<img>` tags:** `runtime.js` fetches all `stamp.images` eagerly via `desktopHandler.postMessage` regardless of `loading="lazy"`, while the attribute delayed Mobile first-image decode by +386 ms (`1,942 ms` vs `1,569 ms` eager) and prevented offscreen macOS WebKit from decoding images (`0/86`).
2. **Drop `<a href="{file}">` around `<img>`:** `runtime.js`'s `wireMarks()` intercepts clicks on `img[data-lf-src]` (`e.preventDefault(); e.stopImmediatePropagation()`) so the anchor is unreachable in live Review, and retained pages have no checkout to open relative `.png` links.

*Passed-over alternative:* Adding `IntersectionObserver` lazy fetching in `runtime.js` to save remote Tailscale/cellular bandwidth (~40 MiB base64 JSON). Passed over because `saveState()`'s `drawComposite()` synchronously renders every marked image in `state.notes`, so lazy-unloaded images with restored marks would break mark syncing unless `saveState()` awaited on-demand loads; the measured open latency does not justify that runtime complexity for a developer catalog.

## Noun inventory

| Noun | Disposition | Role / target |
|---|---|---|
| `_catalog_index` (hand-written HTML + `<style>`) | `deleted` | Replaced by body-only `.page.html` generation + `lf page build` |
| `_stage_catalog_page` (helper in `scripts/loopflow-dev.py`) | `survives` | Validates `manifest.json` against staged PNGs and writes the body-only `index.page.html` beside them |
| `_find_lf` (helper in `scripts/loopflow-dev.py`) | `deleted` | One expression, `os.environ.get("LF_BIN") or shutil.which("lf")`, the same lookup `scripts/resource_envelope.py` uses. No `target/debug/lf` fallback: a stale debug build is a surprise, and with the grid in the repo any stamping `lf` gives the same page |
| `index.page.html` (in catalog output dir) | `survives` | Body-only source compiled by `lf page build` into `index.html`; skipped by `scratch::is_review_page` and merge retention |
| `index.html` (in catalog output dir) | `collapsed` | Now a standard `lf page build` Review page with `#lf-page` stamp instead of a one-off hand-written page |
| `.captures` (inline `<style>` class) | `collapsed` | Becomes the repo-local page component `.lf/components/capture-grid/` (`template.html` + `style.css`), the existing extension point for repo-specific page layout. The grid ships in the same commit as the script that emits it |
| `.lf-captures` (built-in class in `base.css`) | `deleted` before it existed | Would add an authoring noun one letter from the runtime's `.lf-capture` wrapper, plus docs, help text and a Rust test, and would make the catalog's layout depend on the installed `lf` version. Promote `capture-grid` to a builtin when a second page wants it |
| `<a href="{file}">` + `loading="lazy"` | `deleted` | Unreachable under `runtime.js` mark clicks / +386 ms Mobile decode regression |
| `ReviewPageBridge` / `runtime.js` `loadImages` | `survives` (unchanged) | Existing stamped-capture pipeline meets latency bar as-is |

## Source of truth & affected surfaces

- **Canonical catalog source:** `manifest.json` + `*.png` written by `DesignCatalogSnapshotTests/captureRequestedCatalog`, compiled from `index.page.html` → `index.html` via `lf page build` after files land in their final `output` directory under `.lf/scratch/`.
  - **Staging invariant:** `lf page build` must run on `output / "index.page.html"` **after** moving staged PNGs into `output`, never inside the `.capture-*` temp directory—otherwise `stamp.path` and `stamp.images[].path` permanently record the deleted temp path and every image fails verification.
  - Validate `manifest.json` against staged PNGs and stage `index.page.html` **before** moving any files into `output`, so an invalid manifest leaves `output` untouched.
- **Affected surfaces & consumers:**
  - `.lf/components/capture-grid/template.html` (`<div class="capture-grid"><slot></slot></div>`) and `style.css` (grid, `figure`/`figcaption` spacing, and `main.lf-page:has(.capture-grid) { max-width: 100rem; }` to keep the old page's width). `lf page build` reads both from the repo at build time. Verified on the live 86-PNG catalog with the installed `lf`: exit 0, 153.7 KiB compiled, 86 stamped images, grid CSS present.
  - `scripts/loopflow-dev.py`: update `cmd_screenshots` (`--catalog`) to enforce `.lf/scratch/` destination and an `lf` on `LF_BIN` or `PATH` before running Swift, publish verified PNGs + `manifest.json` + `index.page.html`, delete any previous `index.html`, run `lf page build` with `cwd=REPO_ROOT` and inherited `LF_*` env (so `#lf-page` stamps the active Work/steer target), and print published paths including `index.html`.
  - Desktop **Companion → Review**, Mobile **Review**, Browser (`lf page show`), and merge retention (`review_evidence.rs`): zero code changes required; all four automatically consume the compiled `index.html` and `#lf-page` manifest.
  - Docs: updated `.lf/qa/desktop.md` (written in `write-docs`) to document `lf page build` compilation, `lf page show` / Desktop & Mobile Review compatibility, `LF_BIN`/`PATH` requirement, and `.lf/scratch/` `--output` constraint. No `docs/orchestration.md` or `lf help page` change: components are already documented there.
- **Absent / error states:**
  - `--catalog --output <outside .lf/scratch/>`: fail fast before build/capture with exit code 1 and an explicit message explaining `.lf/scratch/` is required for `lf page build`.
  - Missing `lf` binary (`LF_BIN` unset and none on `PATH`): fail fast before build/capture with exit code 1 telling the caller to install `lf` or set `LF_BIN`.
  - Manifest mismatch / empty PNG: fail before moving anything into `output` (existing behavior preserved).
  - `lf page build` failure: propagate nonzero exit code and stderr verbatim. The previous `index.html` is deleted before the build, so a failed build leaves no index rather than an old one whose stamps (or unstamped `<img>`s) disagree with the fresh PNGs.
  - Post-merge retention (`review_evidence.rs`): 8 MiB per-page budget embeds about 24 of 86 captures as `data:` URIs and replaces remaining captures with `It was too large to keep with this page.` instead of broken images + the missing-files notice. The budget is spent in stamp order, which is file-name order, not document order: the kept set is `companion-*`, `foundations-*`, `frame-and-chrome-*` and so on, and almost none of the 48 Work window captures.

## Boundaries & security

- **Trust boundaries unchanged:** `lf page build` enforces `.lf/scratch/` containment, symlink canonicalization, PNG/JPEG header verification, 16 MiB single-file cap, and SHA-256 stamping; `ReviewPageRules.offline()`, `about:blank`, and loopback token grants hold verbatim. `lf security-review` is **not** needed.
- **Scale & bandwidth bounds:** Current catalog is 86 PNGs / 29.93 MiB raw (~40 MiB base64 JSON over remote `workspace.file.read`). Compiled `index.html` is ~156 KiB (< 1 MB `MAX_FILE_BYTES` and < 256 KiB `ReviewPage.maxBytes`). Opening over a 25 ms Tailscale link takes ~4.1–4.7 s for all images (above-the-fold in ~0.44 s Desktop / ~1.65 s Mobile); over slow cellular links, the background eager serial transfer remains the known ceiling.
- **`lf` version:** any `lf` that stamps images produces the same catalog, because the grid CSS comes from `.lf/components/capture-grid/` in the checkout rather than from the binary's `base.css`.

## What goes

- **Removed:** hand-written HTML/CSS document assembly in `_catalog_index` (`scripts/loopflow-dev.py`), `<a href="{file}">` around catalog images, `loading="lazy"` on catalog `<img>` tags, and the old `href="work.png"` assertion in `python/tests/test_loopflow_dev.py`.
- **Exclusions:**
  - No `runtime.js` or `ReviewPageBridge` changes (probe showed open latency is acceptable as-is).
  - No `review_evidence.rs` retention budget changes (already decided and shipped in `0361fa`).
  - No backfill/rewriting of the 37 historical catalogs already retained in `~/.lf/review/`.

## Passes

1. Built in `b94b20d017` — `screenshots --catalog` now compiles the repo-local grid at its final path. All 13 focused tests passed, including the five catalog cases rechecked after resolving relative `LF_BIN` paths. The live 154.8 KiB page verified all 86 PNG paths and hashes. Chrome decoded all 86 via `lf page show`, showed three columns at 1500 px and one at 420 px, and opened the mark composer on click.
2. Built concept review of `b94b20d017`: advance. Acceptance script passed on the live catalog (86 stamped PNGs, 154.8 KiB, final scratch paths, 0 hash mismatches, stamp targets Work `619f06`); 13 focused tests passed. Not opened here: Desktop Companion, iPhone, and a retained copy after merge.

3. Compressed catalog staging and split manifest rejection from page build tests. All 10 focused screenshot tests passed. Regenerating the source from the existing 86-PNG manifest produced byte-identical HTML.

## Deferred findings

For `ship-review`. None blocks the switch.

- **Full-size view is gone** *(separate outcome: image zoom in `runtime.js`, small)*. The old page linked each thumbnail to its PNG. Review intercepts clicks on stamped images for marks, so the link is dead there, and Review has no zoom. In a three-column grid a 980 pt-wide capture shows at about 40% scale; Companion and Mobile fall to one column at pane width. People can still open the PNG from Files; agents read PNGs directly.
- **A retained catalog keeps an arbitrary quarter** *(separate outcome: let a page opt out of retention, or order the stamp by document order)*. About 24 of 86 captures survive merge, chosen by file name. Every merged UI Task keeps 8 MiB of mostly Design library specimens. Honest and bounded, and better than 37 catalogs of broken images, but a regenerable whole-design-system gallery is not evidence about one Task.
- **Per-theme runs make same-titled pages** *(note)*. `.lf/qa/desktop.md` suggests `--themes "$theme" --output ".lf/scratch/screenshots/$theme"` when a capture times out. With `--catalog` that yields three Review pages all titled "Loopflow Design Catalog" and three 8 MiB retained copies.
- **Remote open moves ~40 MiB of base64 every time** *(note; constraint recorded in the probe verdict)*. Serial eager fetch over `workspace.file.read`; 4.1–4.7 s at 25 ms RTT, unmeasured on cellular.
- **`capture-grid` as a builtin** *(note)*. `.lf/skills/qa.md` has every UI Task embed captures across three themes in `qa.page.html`. If those pages start wanting the grid, move the component into `rust/loopflow-definitions/src/builtins/page/components/` unchanged.
- **Captures from an earlier run stay beside the page** *(note; predates this work)*. Publishing moves this run's files into the directory and removes nothing else, so a renamed capture or a `--themes` rerun leaves old PNGs on disk, absent from the page and its stamp. The page stays correct, but the headless acceptance check above compares the stamp to every PNG in the directory and would then fail without a bug. Clear the directory's PNGs on publish if it bites.
