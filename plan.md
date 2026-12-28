# Sibling compiled pages open as Review pages, at the linked view

Task b230e8. Follow-up to 00375b (PR #2314), ship-review f1, choice 2a.
One PR, Swift + docs only — no Rust, storage, migration, or wire DTO changes.

## Outcome & demo

Clicking a sibling compiled HTML link inside a live Review page (such as
`tech-topics.html#topic:7` from `.lf/scratch/tech-map.html`, or
`tech-map.html#node:work` back) opens that sibling as a rendered Review page
with its linked panel/anchor already active instead of opening raw HTML source
in Files and dropping the fragment. Comments, choices, and Send attach to the
page's owning Work and cite the arrived page's path. `.page.html` sources and
non-HTML files keep opening in Files (carrying only `#L12`), and retained
pages / landed summaries keep posting `"This Work landed. View files in the PR."`

**Headless acceptance check:**

```bash
uv run python scripts/test.py --swift --ios
```

Passes with new and updated tests covering:
- `TerminalHyperlinkTests`: sibling `.html` links on `file://`, `about:blank`,
  and `about:/` yield `.page(path:fragment:)` (including `#topic:7`, `#Links`,
  `#L12`, `./tech-topics.html#topic:7`; an empty `#` and a link with no fragment
  such as `sub/other.html` both give `fragment == nil`); `notes.txt#topic:7`, `map.page.html#x`, and invalid/unsafe paths keep
  their `.file` / `.refused` behavior.
- `WorkReviewTests`: `TaskHTMLView` applies `fragment` on both `file://` and
  `about:blank` (proving `document.title == "#end"` via `hashchange`), updates
  in place when `fragment` changes on the same page, skips initial scroll
  reset when arriving at a fragment, and restores scroll offset on rewrite
  reload; `ReviewContents.selection` preserves `fragment` when resolving a
  `nil` workspace; `ViewAddress.Target.page` round-trips `fragment` through
  `Codable` and decodes legacy JSON without the key as `nil`; clicking a
  sibling link in a repository Review stays in the repository Review at the
  sibling page + fragment while `notes.txt#L7` still jumps to the owning Work's
  Files.
- `SessionLinksTests`: `MobileLinks.reviewHandler(openPage:)` routes `.page` to
  the opener; plain `open` falls back to file handling (including
  `ReviewLanding.filesUnavailable`).
- `SessionChatTests.testMobileReviewPageLinks`: clicking
  `tech-topics.html#topic:7` calls the page opener with that path and fragment;
  `MobileReviewPage` constructed with `fragment: "end"` reaches `#end` and
  scrolls on `about:blank`.
- `MobileWorkTree.reviewOwner(of:in:)` (beside the `reviewCheckpoints(in:)`
  tests): returns the child Work whose live Workspace matches, the root Work
  for its own Workspace, and `nil` for an ended Workspace, a cached placement,
  or a Workspace whose Work is outside the root's subtree.

**Interactive Dev/iPhone walkthrough:**
1. On Mac Dev build, in a Work with a tech review checkpoint, open Review →
   `tech-map`, click a node, then click a `tech-topics.html#topic:7` link.
   Review stays on the current Work, highlights `tech-topics` in `ReviewList`,
   and opens topic 7 with its rail button pressed.
2. Click the topic's `tech-map.html#node:work` link: returns to the map with
   that node's panel open. Leave a note and Send: Chat receives the reply
   citing `.lf/scratch/tech-topics.html`.
3. On iPhone, repeat from Companion → Review (including from a Repository/Wave
   Review viewing a child Work's page), and from a Chat page card opened inside
   a headless Session sheet (pushing a sibling sheet; Back returns to the
   linking sheet page reloaded at its original fragment).

## Probe findings (verified against ea9796df)

Probed `WKWebView` (`about:blank`) and macOS 26 `WebPage` (`about:blank` and
`file://`) directly with `swift`:

1. **`location.hash = "#" + fragment` works on `about:blank` and `file://`.**
   On `WKWebView` with `baseURL: nil`, `callAsyncJavaScript` sets
   `location.hash`, fires `hashchange` (which `wirePanels` in
   `rust/loopflow-definitions/src/builtins/page/runtime.js` binds synchronously
   before load completes), scrolls `#end` (`scrollY = 1658`), and does **not**
   re-fire `webView(_:didFinish:)`. Using `"#" + fragment` also preserves
   fragments starting with `#` (`#weird` → `##weird`).
2. **WebKit encodes `#` as `%23` in `decidePolicyFor` on `about:blank`.**
   Setting `location.hash = "#" + fragment` triggers `decidePolicyFor` with
   `navigationType == .other` (`-1`) and `action.request.url` equal to
   `about:blank%23topic:7` (not `about:blank#topic:7`). Stripping
   `URLComponents.fragment` would leave `about:blank%23topic:7 != about:blank`
   and cancel the navigation. Instead, iOS `decidePolicyFor` must reuse the
   shared `TerminalHyperlink.isDocumentAnchor(_:in:)` predicate (which already
   handles `#...`, `document#...`, and `about:blank%23...` after rejecting
   unsafe characters).
3. **`init(pageLink:)` fragment stripping & path normalization.**
   The existing guard `if parts.fragment?.hasPrefix("L") != true` would send
   compiled-page anchors starting with `L` (e.g., `tech-topics.html#Links`,
   `tech-topics.html#L12`, `tech-topics.html#L0`) into `parseLineFragment` and
   refuse or misroute them. Saving `rawFragment` and clearing `parts.fragment`
   for compiled `.html` targets before `self.init(url:)` keeps every path/host/
   userinfo/query/unsafe-character check intact while accepting any safe page
   fragment. Normalizing the resolved path with `checkoutRelativePath(_:in: "")`
   collapses `./` segments so `./tech-topics.html#topic:7` matches
   `ReviewPageItem.path` (`.lf/scratch/tech-topics.html`).
4. **In-place self-links via `.id(selected.withoutFragment)`.**
   Keying `PageReader` by `selected.withoutFragment` instead of `selected` and
   handling `fragment` changes in `TaskHTMLView` (`.onChange(of: fragment)`)
   and `MobileReviewPage` (`updateUIView`) avoids a redundant read/reload when
   a page links to itself by filename on `about:blank` or when the user clicks
   the already-selected row in `ReviewList`.
5. **iOS sheet page stamp check.**
   `TaskFileView` currently gates `MobileReviewPage` on
   `if let review, content.contains(ReviewPageBridge.stamp)`, falling back to
   raw source for unstamped pages. `MobileReviewPage.makeUIView` already gates
   the comments bridge on `html.contains(ReviewPageBridge.stamp)`. Removing the
   duplicate gate from `TaskFileView` lets unstamped compiled siblings render
   in sheets just as they do in Mac and iPhone Review.

## Noun inventory

| Noun | Disposition | Rationale / distinct behavior |
|---|---|---|
| `TerminalHyperlink.page(path:fragment:)` | **survives** | Produced only by `init(pageLink:)`. Separates compiled sibling pages + view-state fragments from `.file` links used by Chat, TUI, Shell, and `LandedDetail`. |
| `TerminalHyperlink.isDocumentAnchor(_:in:)` | **never built** | `init(pageLink:)` already returns `nil` for an in-document anchor (`#…`, `document#…`, `about:blank%23…`). iOS `decidePolicyFor` allows a non-link navigation only when that parser returns `nil`. |
| `ViewAddress.Target.page(..., fragment:)` | **survives** | Carries the arrival fragment on the Review target. Optional with default `nil`; `decodeIfPresent` preserves legacy `WorkVisitLog` JSON. |
| `ViewAddress.Target.withoutFragment` | **survives** | Strips `fragment` for `ReviewList` selection highlight, `review.pages` lookup, and `PageReader` identity — avoids inventing a second page-ID type. |
| `ReviewPageLinks.fragment` + `applyFragment(in:)` | **survives** | One private script (`location.hash = fragment ? '#' + fragment : ''`) behind `applyFragment`, called by `TaskHTMLView` after DOM ready and on change, and by iOS in `webView(_:didFinish:)` and `updateUIView`. A `nil` fragment clears the hash. |
| `MobileLinks.reviewHandler(openPage:)` | **survives** (replaced planned `withPages`) | Live readers wrap `open` with a page opener. `MobileLinks.open` itself sends `.page` down the file path, so retained/landed hosts keep `ReviewLanding.filesUnavailable` with zero extra plumbing. |
| `MobileSheetStack.Page.reviewPage(path:fragment:)` | **survives** | Carries arrival fragment when a sheet Review page pushes a sibling page onto `MobileSheetStack`. |
| `TaskFileView` `content.contains(ReviewPageBridge.stamp)` gate | **deleted** | Redundant with `MobileReviewPage.makeUIView`'s bridge gate; prevented unstamped `.html` siblings from rendering in sheets. |
| `init(pageLink:)` non-`#L` discard comment/branch for `.html` | **collapsed** | Narrows to non-compiled files; compiled `.html` paths keep their decoded non-empty fragment. |
| iPhone page owner: `ownPage ? work : nil` and planned `sameWorkspace` fallback | **collapsed** | One rule on both platforms: a page belongs to the Work whose live Workspace holds it, under the Review's Work. iPhone gets `MobileWorkTree.reviewOwner(of:in:)`; `ownPage` survives only as the Files-sheet availability check. |
| Retained siblings / live hash sync / Chat HTML rendering | **excluded** | Deferred to follow-ups A, B, and C below. |

Migration-only pieces: none.

## Source of truth & affected surfaces

- **Canonical link policy:** `TerminalHyperlink.init?(pageLink:from:in:)` in
  `swift/Loopflow/Models/TerminalHyperlink.swift`, using
  `ReviewPageItem.isCompiledPath(_:)` as the sole compiled-page rule and
  `TerminalHyperlink.isDocumentAnchor(_:in:)` as the sole same-document anchor
  predicate.
- **Canonical navigation target:** `ViewAddress.Target.page(machineId:workspace:path:fragment:)`
  in `swift/Loopflow/Models/ViewAddress.swift` (local Desktop preferences +
  in-app navigation only; not on the Rust/JSON wire).
- **Affected consumers:**
  - `swift/Loopflow/Views/ReviewPageRules.swift`: `ReviewPageLinks` stores
    `fragment: String?`, exposes `applyFragment(in:)` on both platforms,
    allows `url == document || TerminalHyperlink(pageLink:from:in:) == nil`
    in iOS `decidePolicyFor`, and applies the fragment in iOS `webView(_:didFinish:)`.
  - `swift/Loopflow/Views/ReviewContents.swift`: `selection(_:wide:)` preserves
    `fragment` when resolving `.page(machine, nil, path, fragment)` to the
    matched page's Workspace (returns `nil` if ambiguous across >1 Workspace;
    returns original `target` if missing).
  - `swift/Loopflow/Views/ReviewList.swift`: `pageRow` highlights
    `page.id == selected?.withoutFragment`.
  - `swift/LoopflowMac/Views/TaskHTMLView.swift`: takes `var fragment: String? = nil`;
    applies the fragment after DOM ready and on `.onChange(of: fragment)`.
    A rewrite reads `[scrollX, scrollY]` from the old document, applies the
    fragment, then restores that offset (the SwiftUI `ScrollPosition` state is gone).
  - `swift/LoopflowMac/Work/WorkWindow.swift`: `openLink(_:files:)` handles
    `.page(path, fragment)` by navigating to `.init(place: canvas, target: .page(machineId: machine, workspace: workspace, path: path, fragment: fragment))`
    for `.workspace` (staying in the current Review, including Repository or
    parent Work), and posting `Notice(ReviewLanding.filesUnavailable)` for
    `.landed`.
  - `swift/LoopflowMac/Work/WorkReviewView.swift`: matches `fragment` on
    `.page`, looks up `listed` via `selected.withoutFragment`, keys `reader` by
    `.id(selected.withoutFragment)`, and forwards `fragment` to `TaskHTMLView`.
    (`linkedOwner` already covers unlisted siblings under the Review's Work.)
  - `swift/LoopflowMobile/SessionLinks.swift`: `MobileLinks` adds
    `reviewHandler(openPage:)`; plain `open` sends `.page` to
    `open(TerminalHyperlink(path: path, line: nil))`.
  - `swift/LoopflowMobile/MobileSheetStack.swift` +
    `swift/LoopflowiOS/MobileSheetContainerView.swift`: `.reviewPage(path: String, fragment: String? = nil)`.
  - `swift/LoopflowiOS/MobileReviewPage.swift`: takes `var fragment: String? = nil`,
    passes to `ReviewPageLinks`, and applies updated `fragment` in `updateUIView`
    when `!view.isLoading`.
  - `swift/LoopflowiOS/MobileReviewView.swift`: matches `fragment`, looks up
    `listed` via `selected.withoutFragment`, resolves an unlisted page's owner
    with `tree?.reviewOwner(of:in: work)` (replacing the `ownPage ? work : nil`
    owner; `ownPage` now only decides whether file links can open), passes `reviewHandler { target = .page(...) }` to
    live pages (`landedLinks.open` stays plain), keys `PageReader`
    by `.id(selected.withoutFragment)`, and forwards `fragment` to
    `MobileReviewPage`.
  - `swift/LoopflowiOS/TaskWorkspaceView.swift`: passes `links.reviewHandler { sheet.push(.reviewPage(path: $0, fragment: $1)) }`
    and `fragment` into `TaskFileView`, and drops the duplicate stamp gate in
    `TaskFileView`.
  - `docs/surfaces.md`: updated "Focus panels, architecture maps, and sibling
    links", "Links in Chat and terminal panes" (Desktop), and "Tap links in
    Chat, Brief, Review, and terminals" (Mobile) to describe rendered sibling
    navigation with fragments.
  - `docs/view-ontology.md`: updated "5. History & deep links" so a compiled
    page review target notes its optional arrival `fragment`.
- **Absent / error states:**
  - Unlisted sibling in an unknown/ended Workspace → `"This page is no longer available"` (existing).
  - Missing/binary/truncated sibling file → `PageReader` / `TaskFileView` error state with Retry (existing).
  - Sibling link in a retained page or landed PR summary → `"This Work landed. View files in the PR."` (existing).
  - Invalid/unsafe href (`..`, userinfo, query, control/bidi chars, bad scheme) → refused via `Notice` before `.page` is constructed (existing).
  - Mac history: following a sibling link changes the target inside the same
    Place, so `WorkVisitLog.record` overwrites the current visit and Back
    leaves Review rather than returning to the linking page — the same as
    picking another row in `ReviewList`.
  - Known arrival-only edge: after arrival the page moves its own hash without
    updating `ViewAddress.Target`, so a rewrite reload returns to the arrival
    fragment and re-clicking a link to the exact current `(path, fragment)` is
    a no-op (Follow-up B).

## Boundaries & security

- **Trust & injection:** `fragment` is untrusted HTML attribute data. It is
  validated for unsafe control/bidi characters in `TerminalHyperlink(pageLink:)`
  and passed strictly as a structured JS argument (`arguments: ["fragment": fragment]`)
  to `callJavaScript` / `callAsyncJavaScript` — never interpolated into JS
  source or a constructed URL string.
- **Offline & bridge parity:** Sibling pages load with the same offline
  `WKContentRuleList` (`ReviewPageRules.offline()`), non-persistent iOS data
  store, and comments bridge gated strictly on `html.contains(ReviewPageBridge.stamp)`.
- **Navigation containment (iOS):** `decidePolicyFor` allows non-link
  navigations only when `url == document` or `TerminalHyperlink(pageLink:from:in:)` returns `nil`.
  External schemes, other `file:` paths, and `javascript:` URLs remain blocked.
- **Latency & recovery:** Zero added RPCs; `.id(selected.withoutFragment)` avoids
  redundant reads on same-page filename links. Legacy saved `WorkVisitLog` JSON
  without `fragment` decodes cleanly with `fragment == nil`.
- **Security review:** No auth, secrets, outbound data, or server endpoints
  change; `lf security-review` is not required.

## Visual Intent

- **Chrome budget.** Zero chrome added, moved, or removed. Desktop keeps its
  measured `WindowHeader` and `PaneHeader`; Mobile keeps its existing `"All N"`
  and sheet `Back` / `Close` header controls.
- **Hierarchy.** The rendered Review page remains dominant. On wide Desktop
  Review, `ReviewList` selection moves to the sibling's row using standard
  `RowChrome` selection fill.
- **Surfaces and themes.** Reuses `ReviewList`, `PageReader`, `TaskHTMLView`,
  `MobileReviewPage`, and `MobileSheetContainerView` with zero new colors,
  tokens, or layout primitives.
- **Visual verification.** No layout changes; before publishing, render and
  inspect Desktop Review screenshots (`uv run python scripts/loopflow-dev.py screenshots`)
  and the iPhone `mobile-review-anchors` / `mobile-review-*` Simulator captures
  across Loopflow Dark, Loopflow Light, and Terracotta to confirm layout and
  styling are unchanged.

## What goes

- `swift/Loopflow/Models/TerminalHyperlink.swift`: narrow the non-`#L` fragment
  discard branch and comment (`// Other pages' view state (e.g. #topic:7) isn't a source line.`)
  to non-compiled files.
- `swift/LoopflowiOS/TaskWorkspaceView.swift`: delete the redundant
  `&& content.contains(ReviewPageBridge.stamp)` condition in `TaskFileView`.
- `docs/surfaces.md`: replace the sentence stating sibling page links open raw
  source in Files / file sheet.
- `swift/LoopflowTests/TerminalHyperlinkTests.swift` and
  `swift/LoopflowiOSTests/SessionChatTests.swift`: replace expectations that
  `tech-topics.html#topic:7` resolves to `.file` / `.fileReference`.
- **Exclusions (follow-ups, not in this PR):**
  - **A. Retained siblings:** opening retained sibling pages as `.retainedPage`
    with fragment (needs landed context at the link opener).
  - **B. Live hash tracking:** syncing page-initiated `history.replaceState`
    changes back into `ViewAddress.Target` (needs a `runtime.js` hook and
    rebuilt pages).
  - **C. Chat links:** whether Chat markdown links to `.html#fragment` should
    render in Review rather than open in Files.

## Passes

Passes 1–3 built together in `56f7b62e0d` (docs `f795dffa4f`). The new enum cases required migrating both platforms together. All 42 focused headless tests and three Simulator tests passed. Inspected Review screenshots in all three themes. Full suites and the real tech-map walkthrough remain for gate and review.

## Verification findings

- Under `scripts/test_desktop.sh`, WebKit committed and reported `isLoading == false` but never finished its navigation sequence. SwiftUI also missed scroll geometry updates even when JavaScript read `scrollY == 400`. Desktop now waits for DOM readiness after commit and samples the old document once per rewrite. Both headless and ordinary Swift tests restored the offset.
- A local file URL must exist for WebKit to apply the hash. The local test writes a temporary file. The repository fixture uses its peer Machine since its sample local checkout does not exist.
- The iPhone repository test followed an unlisted sibling, changed topic 7 to 8 without a third file read, and synced a comment on the sibling path to the child Work.

## Deferred findings

From the built concept review of `79669bf919` (`.lf/scratch/concept-review.html`).
Decision: advance; no `## Review targets` were open and none were added. None
of these blocks the outcome; `ship-review` decides what becomes its own Work.

- **Rewrite reload returns to the arrival fragment** (part of follow-up B).
  Desktop now restores the scroll offset but re-applies the arrival fragment,
  so a reader who moved panels lands on the arrival panel at the other panel's
  offset. Cheap Mac fix: read `location.hash` in the same call that reads
  `[scrollX, scrollY]` in `TaskHTMLView.show()` and prefer it. Does not help
  iPhone.
- **iPhone, disconnected Machine:** `MobileWorkTree.reviewOwner(of:in:)` skips
  cached placements while `MobileTaskRow.workspace` does not. An unlisted page
  opened from a Chat page card while its Machine is disconnected now shows
  `"This page is no longer available"` instead of `PageReader`'s connection
  message with Retry. Dropping the `cachedAt == nil` filter restores it.
- **Note:** picking the already-selected row in `ReviewList` clears the hash,
  so the page returns to its default panel without a reload.
- **Two iPhone hosts for a rendered page**: `PageReader` in Review and
  `TaskFileView(review:)` in sheets. This change removed their one behavioural
  difference (the stamp gate); merging the readers is a separate outcome.
- **Note:** the fragment is applied after load, so a large page may paint its
  default panel first. Look for it in the walkthrough before acting.
- **Not run here:** full `uv run python scripts/test.py --swift --ios` (gate/CI)
  and the real tech-map walkthrough on Dev build and iPhone.
