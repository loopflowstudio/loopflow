# Sibling files in hand-written Review pages

## Outcome & demo

Native Review (Desktop and Mobile) keeps one `about:blank` policy with no sibling-file bridge for unstamped pages. When a rendered Review page references files beside it that fail to load, native Review shows one neutral `InlineCallout` directly above the page saying so and how to make them appear:

> **Files beside this page did not load**
> Review shows only what a page embeds: use data: URIs, or lf page build for PNG and JPEG under .lf/scratch/.

A page whose assets all load shows nothing. Rewriting the page to embed its files clears the notice on reload. The one Loopflow-owned producer of unstamped sibling-image pages (`scripts/loopflow-dev.py screenshots --catalog`) moves to `lf page build` in a separate follow-up Task under LOO-1270 after measuring 78-PNG open latency.

**Headless acceptance check:**
- Desktop WebKit: `scripts/test_desktop.sh --filter WorkReviewTests/reviewPageReportsMissingSiblingFilesAndClearsOnEmbed` — in a real `WebPage` with `ReviewPageRules.offline()`:
  1. a page with one relative `<img>` shows the notice in the accessibility tree; reloading it with the image as a `data:` URI clears the notice;
  2. a page whose only sibling is a relative `<link rel="stylesheet">` (then `<iframe>`, `<video>`) shows the notice;
  3. a page with a runtime-inserted relative `<img>` shows the notice;
  4. a page holding only a `data:` image, remote `https:` and `//` URLs, a `#anchor`, and a compiled `img[data-lf-src]` shows no notice.
- Mobile Simulator: `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/SessionChatTests/testMobileReviewPageShowsMissedSiblingFilesNotice`
- Desktop visual verification: `uv run python scripts/loopflow-dev.py screenshots` (inspect `work-review-missed-files` across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`).

## Why not bridge (settled direction)

On this Machine (2026-12-31), walking `*/.lf/scratch/**/*.html` (excluding `.page.html`) found 242 hand-written pages under `~/src`, 107 with relative `<img>` tags (101 logo galleries in one checkout with 485 `.svg` / 20 `.png` refs plus custom `<style>`, `<script>`, `<iframe>`, `<video>`, and runtime `img.src`; 6 screenshot pages with 1–5 PNG/JPEG), 0 of 27 under `~/.lf/workspaces`, and 37 retained screenshot catalogs under `~/.lf/review` referencing 2,992 missing PNGs.

- **One host of four.** Bridging works only with a live checkout answering `workspace.file.read`; browser loopback and retained pages stay broken.
- **Wrong shape for the 101.** Serving SVG, runtime `src`, stylesheets, and frames for author scripts on `about:blank` rebuilds the `file:` origin PR #2386 removed.
- **One security rule.** `docs/security.md` promises that file bytes enter a page only via a stamped scratch path and its SHA-256.
- **Hint wording.** Naming `lf page build` alone is false for the 101 galleries (SVG + custom scripts/styles), so the notice leads with `data:` URIs and scopes `lf page build` to PNG and JPEG under `.lf/scratch/`.

## Why a fact, not a count (concept review, 2026-12-31)

- No sibling ever loads, so "Files beside this page did not load" is exactly true. A count leaves out CSS `url()` and late-inserted `<link>`/`<video>`/`<iframe>`, so "14 files" would be a floor shown as a total.
- Yes/no needs no set, cap, sentinel, or plural branches. The script posts once and removes its listener, which also bounds hostile synthetic `error` events at one message.
- The fact belongs to one loaded document. `ReviewPageLinks` lives across rewrites on Desktop (`links ?? ReviewPageLinks(...)` in `TaskHTMLView.show`), so storing it there needed an `activeController` check, a reset, and `uninstall(from:)`. A per-document object needs none: the same function already makes a fresh `LoopflowScriptMessageHandler` per rewrite for this reason.
- The sweep stays. A regex scan of 837 hand-written pages on this Machine found 161 with a relative `<img>` or `<script>` (caught by `error` alone) and 5 with only a relative stylesheet, frame, or media file (3 under `manabot.growth/.lf/scratch/studio-serve/`, 2 under `lucaisawesome/.lf/scratch/post/`). Those render unstyled or empty with no broken-image glyph.

## Probe findings (macOS WebKit on `about:blank` with `ReviewPageRules.offline()`)

Probed directly on both `WebPage` and `WKWebView` with the offline `WKContentRuleList` attached:

1. **`.defaultClient` works on both hosts.** Capture-phase `window.addEventListener("error", ..., true)` in `.defaultClient` receives identical `Element` targets and attributes as `.page` world for `<img>` (static, `loading="lazy"`, and JS runtime-added) and `<script src>`.
2. **Several static tags never fire `error` on `about:blank`.** `<link rel="stylesheet" href="style.css">` (`link.sheet === null`), `<video src>`, `<audio src>`, `<source src>` (`networkState === 3`), `<iframe src="frame.html">` (stays `about:blank`), and `<object data="diagram.svg">` (cancelled by `decidePolicy`) do not dispatch `error`. A single `DOMContentLoaded` sweep over `link[rel~="stylesheet"][href], iframe[src]:not([srcdoc]), object[data], video[src], audio[src], video > source[src], audio > source[src]` (skipping `LINK` when `el.sheet` is non-null) catches them with zero false positives.
3. **Protocol-relative URLs lack a scheme.** `//cdn.example.com/a.png` fires `error` and fails `^[a-z][a-z0-9+.-]*:`. The filter must reject empty/whitespace strings, `#`, `//`, and scheme prefixes.
4. **Retained compiled pages fire `error` on `img[data-lf-src]`.** Without `desktopHandler`, `runtime.js`'s `loadImages()` sets `img.src = src` (relative) before replacing the element with `<p class="lf-image-error">… unavailable. Rebuild with lf page build.</p>`. Skipping `el.hasAttribute("data-lf-src")` prevents duplicate, misleading notices on already-compiled retained pages while still flagging unstamped retained pages (like the 37 retained catalogs).
5. **Mobile has a second entry point outside `PageReader`.** `WorkFileView` (`swift/LoopflowiOS/WorkPanelsView.swift`) mounts `MobileReviewPage` directly when opening a `.reviewPage` sheet from Chat or Files. Putting the callout inside `TaskHTMLView` and `MobileReviewPage` covers all native Review surfaces, leaves `PageReader` unchanged, and aligns with `TaskHTMLView`'s 800 ms rewrite debounce.

## Noun inventory

| Noun | Status | Role / reason |
|---|---|---|
| `ReviewPageMissedFiles` (new, `swift/Loopflow/Views/ReviewPageRules.swift`) | `added` | One per loaded document. `@MainActor @Observable`, `WKScriptMessageHandler` in `.defaultClient`; `private(set) var found: Bool`; `install(in:)` registers `reviewMissedFile` and the user script; `static let sentence` / `detail`. Distinct behavior: document lifetime, where `ReviewPageLinks` has view lifetime. |
| `ReviewPageLinks` (`swift/Loopflow/Views/ReviewPageRules.swift`) | `survives` | Unchanged. Stays the link and fragment policy only. |
| `TaskHTMLView` (`swift/LoopflowMac/Views/TaskHTMLView.swift`) | `survives` | `show(_:)` creates a `ReviewPageMissedFiles` beside the `WebPage` and assigns both together; renders the neutral `InlineCallout` above `WebView(page)` when `found`. |
| `MobileReviewPage` (`swift/LoopflowiOS/MobileReviewPage.swift`) | `survives` | Holds one `ReviewPageMissedFiles` per `html` (same identity scope as `Browser`'s `.id(html)`), installs it in `makeUIView`, renders the same callout above `Browser`. |
| `WorkFileView` (`swift/LoopflowiOS/WorkPanelsView.swift`) | `survives` | Adds `.padding(Spacing.sm)` around its `MobileReviewPage` branch to match `MobileReviewView` and `WorkReviewView` so the callout never touches sheet edges. |
| `PageReader` (`swift/Loopflow/Views/PageReader.swift`) | `survives` | Unchanged. Keeps ownership of file reads, watch reloads, and the *Machine is away* callout. |
| `InlineCallout` (`swift/LoopflowDesign/Signals/InlineCallout.swift`) | `survives` | Reused unchanged with `tone: .neutral`, `sentence`, and selectable `detail` (no actions). |
| Missed-file count: `missedFiles` set, 201 cap, `missedFilesNotice(count:)` | `deleted` | Collapsed into `found: Bool`; the count was a lower bound. |
| `activeController` check, `missedFilesChanged` callback, count reset, `uninstall(from:)` | `deleted` | Document lifetime makes each unnecessary: a stale document's object is no longer read. |
| `PageReader` missed-file callback / separate `MissedFilesCallout` view | `collapsed` | `InlineCallout` directly in `TaskHTMLView` and `MobileReviewPage`. |
| Unstamped sibling-file capture bridge | `deleted` | Explicitly not built; preserves one stamped-capture rule. |
| `review_evidence.rs` comment `"A compiled page contains its images"` | `deleted` | False since captures became stamped siblings; corrected in place. |

## Source of truth & affected surfaces

**Canonical source of truth:** the live main-frame DOM in WebKit. The `.defaultClient` script posts one `reviewMissedFile` message the first time either a capture-phase `error` event or the `DOMContentLoaded` sweep finds a relative sibling reference, then removes its listener. `ReviewPageMissedFiles.found` records it for that document.

- `found == false` → no callout.
- `found == true` → `InlineCallout(ReviewPageMissedFiles.sentence, detail: ReviewPageMissedFiles.detail, tone: .neutral)`:
  - sentence: `"Files beside this page did not load"`
  - detail: `"Review shows only what a page embeds: use data: URIs, or lf page build for PNG and JPEG under .lf/scratch/."` (plain text — `InlineCallout` renders `Text(verbatim:)`, no Markdown backticks).

**All Review hosts and sibling surfaces:**
- **Desktop live Review** (`WorkReviewView` → `PageReader` → `TaskHTMLView`): shows notice above `WebView`, stacked below *Machine is away* with `Spacing.sm` when both apply; clears after 800 ms debounce when a rewrite embeds all files.
- **Desktop retained Review** (`WorkReviewView` `.retainedPage` → `PageReader` → `TaskHTMLView`, `bridge: nil`): flags hand-written retained pages with relative assets; skips `[data-lf-src]` so compiled retained pages keep `runtime.js`'s inline error without a conflicting banner.
- **Mobile live & retained Review** (`MobileReviewView` → `PageReader` → `MobileReviewPage`): identical behavior and copy on `WKWebView`.
- **Mobile Chat/Files sheet Review** (`WorkPanelsView.WorkFileView` → `MobileReviewPage`): gets the same notice automatically with matching `Spacing.sm` inset.
- **Browser loopback** (`lf page show` / `rust/loopflow/src/server/loopback.rs`): serves unstamped HTML verbatim without injecting scripts; unstamped siblings return `404`. Unchanged; difference noted in `docs/surfaces.md`.
- **Chat inline page cards** (`ChatPageCard`): reads only `#lf-page` `controls` JSON on compiled pages; hand-written pages stay plain links that open native Review. Unchanged.
- **Changes** (`WorkChangesView`): renders HTML diffs as read-only source (`DiffSurface`). Unchanged.

**Absent / error states:**
- No missed sibling files → notice absent.
- `ReviewPageRules.offline()` failure or `PageReader` read failure / empty HTML → web view not mounted, notice absent.
- Late message from a replaced document → sets `found` on an object no view reads.

## Boundaries & security

- **No trust-boundary change:** `about:blank`, `ReviewPageRules.offline()`, and `docs/security.md`'s stamped-capture SHA-256 rule remain intact. No `lf security-review` needed.
- **Untrusted HTML containment:**
  - Script runs in `.defaultClient` (`forMainFrameOnly: true`) and the handler checks `message.frameInfo.isMainFrame`, so page scripts cannot post `reviewMissedFile` directly.
  - The script posts at most one message per document and carries no authored strings. A page that dispatches a synthetic `error` on its own relative `<img>` can only raise the notice about itself.
- **Documented limits (`docs/surfaces.md`):**
  - A page whose only sibling references are CSS `url(...)` fonts or backgrounds, or `<link>`/`<video>`/`<audio>`/`<iframe>`/`<object>` inserted after `DOMContentLoaded`, shows no notice (runtime-inserted `<img>` and `<script>` do).
  - Remote `https:` / `http:` / `//` assets fail under the offline network block and do not raise this notice.
  - Retained compiled pages report missing captures inline via `runtime.js` rather than through this notice.

## Visual Intent

- **Chrome budget.** No new header, toolbar control, or button. One neutral `InlineCallout` inside the existing notice stack directly above the browser, present only when sibling files fail to load. Nothing folded or removed.
- **Hierarchy.** The rendered Review page dominates. The callout reads as quiet metadata (`Typography.textStrong` sentence + `Typography.meta` selectable detail in `palette.textSecondary`), absent by default, stacking below *Machine is away* with `Spacing.sm` when both apply.
- **Surfaces and themes.** Reuses `LoopflowDesign`'s `InlineCallout(_, detail:, tone: .neutral)` untouched (`.surface` ground, `1 pt` `palette.border`, `CornerRadius.container`, zero icon, zero accent hue, zero leading stripe) across all 24 bundled themes. `WorkFileView` adds `.padding(Spacing.sm)` around `MobileReviewPage` to match `MobileReviewView` and `WorkReviewView`.
- **Visual verification.** Add `Scene.reviewMissedFiles` (`work-review-missed-files`, narrow & wide) in `OffscreenSnapshotHarnessTests.swift` and a Simulator capture in `SessionChatTests.swift`; run `uv run python scripts/loopflow-dev.py screenshots` and `uv run python scripts/test_ios.py --screenshots`, and inspect every affected PNG directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing. Run `scripts/test_desktop.sh --filter 'DesignDisciplineTests|DesignRatchetTests'`.

## What goes

- Replace the stale module comment in `rust/loopflow-execution/src/ops/review_evidence.rs` line 1 (`//! A compiled page contains its images.`) with an accurate note that retention copies HTML only.
- **Exclusions (out of scope for this PR; tracked in `.lf/scratch/questions.md`):**
  - Moving `_catalog_index` (`scripts/loopflow-dev.py`) onto `lf page build` (separate follow-up Task under LOO-1270 after measuring 78-PNG / 24 MiB `loadImages` open time on Desktop and Mobile).
  - Adding SVG to `lf page build` stamps.
  - Copying capture files into `~/.lf/review/` under the 64 MiB per Work retention cap.
  - Adding an **Open in Browser** action for local pages.
  - Raising the notice for remote `https:` / `//` network-blocked assets.

## Passes

1. **Detection, UI wiring, and WebKit tests (Desktop + Mobile)**
   - Add `ReviewPageMissedFiles` to `swift/Loopflow/Views/ReviewPageRules.swift`: `install(in:)` registers `reviewMissedFile` in `.defaultClient` and one `atDocumentStart`, main-frame-only user script holding the capture-phase `error` listener (skipping `[data-lf-src]`, filtering empty, `#`, `//`, and scheme-prefixed values) and the `DOMContentLoaded` sweep (`link[rel~="stylesheet"][href]` with null `sheet`, `iframe[src]:not([srcdoc])`, `object[data]`, `video[src]`, `audio[src]`, `video > source[src]`, `audio > source[src]`); first hit posts once and removes the listener. The handler checks `isMainFrame` and sets `found`. Leave `ReviewPageLinks` untouched.
   - `TaskHTMLView.show(_:)` creates one per document and assigns it with the `WebPage`; `MobileReviewPage` holds one per `html`. Both render the neutral `InlineCallout` above the browser when `found`. Add `.padding(Spacing.sm)` around `MobileReviewPage` in `WorkFileView` (`swift/LoopflowiOS/WorkPanelsView.swift`).
   - Add the four headless WebKit cases above in `swift/LoopflowTests/WorkReviewTests.swift`, plus an iOS `WKWebView` test in `swift/LoopflowiOSTests/SessionChatTests.swift`.
   - Verify with `scripts/test_desktop.sh --filter 'WorkReviewTests|DesignDisciplineTests|DesignRatchetTests'` and `uv run python scripts/check_swift_multiplatform_boundaries.py`.

2. **Screenshots, docs check, and comment cleanup**
   - Add `Scene.reviewMissedFiles` (`work-review-missed-files`, narrow & wide) to `swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift` and capture `MobileReviewPage` with missed files across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` in `swift/LoopflowiOSTests/SessionChatTests.swift`.
   - Run `uv run python scripts/loopflow-dev.py screenshots` and `uv run python scripts/test_ios.py --screenshots -only-testing:LoopflowiOSTests/SessionChatTests/testMobileReviewPageShowsMissedSiblingFilesNotice`, inspecting every affected PNG directly.
   - Verify `docs/surfaces.md` still matches the shipped behavior, and fix line 1 of `rust/loopflow-execution/src/ops/review_evidence.rs`.

## Docs updated

- `docs/surfaces.md` — documented the native Review missed-sibling-files notice, reload clearing, detected tags, and detection/host limits under **Review pages**.

## Deferred findings

For `ship-review`. None blocks this work.

- **"Compiled page" means two things.** `scratch::is_compiled_page` accepts every `.html` that is not `.page.html`, so retention and `lf work review` carry hand-written pages while `docs/surfaces.md` says "copies compiled pages". Separate outcome, about an hour: rename `is_compiled_page` / `compiled_page_paths` / `CompiledPage` toward "review page" and fix the docs sentence.
- **Unfollowable remedy on landed pages.** A retained page of merged Work has no checkout to rewrite, yet shows "use data: URIs, or lf page build…". Telling live from retained needs a new parameter on both hosts (`bridge: nil` also describes a live hand-written page). The real fix is retention copying captures (`questions.md` #4). Real case: the 37 retained catalogs.
- **Note (speculative): the author is an agent, the reader is a person.** A static detector in `lf page show` would reach the author but duplicates the DOM as source of truth. Wait for a real page that it would have fixed.
