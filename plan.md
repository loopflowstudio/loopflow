# Preserve active Review page panel across rewrites and sync live hash

Task `fa3fd8`, follow-up to #2324 (`b230e8`). Single PR, Swift + docs only (no Rust, SQLite, or wire-protocol changes). Flow: `desktop`.

## Outcome & demo

A Review page's address (`ViewAddress.Target.page` on Mac and iPhone Companion → Review; `MobileSheetStack.Page.reviewPage` in iPhone Chat sheets) stays synchronized with the page's live URL fragment in both directions:

- Clicking a `data-show` / `<lf-map>` panel (`history.replaceState`), setting `location.hash`, or clicking an in-page `#anchor` updates the address's `fragment` immediately.
- When the open live Review page is rewritten in its Workspace (via `lf page build` observed through `workspace.files.watch`, or via a checkpoint/reconnect reload), the page reloads in place onto the **same sibling page**, the **same active panel**, and on Mac the **same scroll offset**—without resetting to the initial link fragment or default panel, without stealing focus from Terminal/Chat, and without adding a Mac Back stop.
- Quitting and reopening Desktop restores the last live panel (`WorkVisitLog`). In iPhone Chat sheets, **Back** returns to the previous page at the panel it was left on, and following a link to the page already on top updates its fragment in place instead of pushing a duplicate sheet.

**Demo:**
- **Mac (Dev build):** open a Work's **Companion → Review** on a compiled page with panels (e.g. `tech-map.html`), click a node so a non-default panel opens, scroll (or follow a sibling link `tech-topics.html#topic:7` and switch to `topic:8`). In a terminal run `lf page build .lf/scratch/tech-map.page.html` (or `tech-topics.page.html`) in that Workspace. Within ~1 s the page reloads in place with the same page, the same active panel open, and the same scroll position. Quit and reopen Desktop: same page and panel.
- **iPhone (Simulator):** open `tech-topics.html#topic:7`, switch panels via `replaceState` to `topic:8`, deliver a `workspace.files.watch` rewrite for `tech-topics.html`: the page reloads at `topic:8`.

**Headless acceptance checks:**
```bash
cd swift && swift test --disable-sandbox --filter 'WorkReviewTests|TerminalHyperlinkTests|SessionLinksTests'
uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionChatTests/testRepositoryReviewFollowsUnlistedSiblingAndKeepsItsOwner
```
(`gate`/CI owns full `uv run python scripts/test.py swift ios`.)

## Probed facts (macOS 26, this Machine)

- **`WebPage.url` publishes `replaceState` to SwiftUI.** Probed with both `withObservationTracking` and SwiftUI `NSHostingView` `.onChange(of: page?.url)`: fires for `history.replaceState`, `location.hash =`, `<a href="#...">`, and hash clearing on both `about:blank` and `file://` bases.
- **`about:blank` percent-encodes `#`.** WebKit publishes `about:blank%23topic:7&node:work` (and `about:blank%23` on `location.hash = ""`), where `URL.fragment` is `nil`. `file://` bases publish `file:///…/page.html#topic:7&node:work` (and `file:///…/page.html#` on `location.hash = ""`). Spaces encode as `%20`.
- **Same-document empty vs. foreign URL must stay distinct.** `fragment(of:in:)` returns `String??`: `.some("x")` for a fragment on `document`, `.some(nil)` for `document` with no/empty fragment (clears the address), and `nil` for `nil` or another document's URL (ignored).
- **Echo suppression works cleanly.** Probed in SwiftUI: `replaceState` → `observe` → `fragmentChanged` → updated `fragment` prop → `links.show(fragment)` returns `false` → no `location.hash =` echo back into the page.
- **Swift 6 KVO on `WKWebView.url` compiles cleanly** using `webView.observe(\.url, options: [.new]) { [weak self] view, _ in MainActor.assumeIsolated { … } }`.
- **Live rewrite delivery gap found and closed.** Neither `WorkReviewView` nor `MobileReviewView` currently subscribes to `workspace.files.watch`, even though the server's `TaskFilesWatch` already tracks `.lf/scratch/` compiled HTML mtime+size stamps in `TaskFilesRevision.scratchFiles` without triggering `git diff`, and both `WorkTransport.observeFiles` (Mac) and `RemoteMobileClient.observe(.workspaceFilesWatch)` (iPhone) already exist. Without watching `observeFiles` for the open live page, running `lf page build` in a terminal never reloads Review.

## Noun inventory

| Noun | Disposition | Role / replacement |
|---|---|---|
| `ViewAddress.Target.page(..., fragment:)` | `survives` | Canonical address of an open live Review page + live fragment on Mac and iPhone Companion → Review; persisted in `WorkVisitLog`. |
| `ViewAddress.Target.withoutFragment` | `survives` | Stable view identity for `PageReader` / `TaskHTMLView` / `MobileReviewPage` and `ReviewList` selection so fragment changes never remount the web view. |
| `MobileSheetStack.Page.reviewPage(path:fragment:)` | `survives` | Canonical address of a Review page in an iPhone Chat sheet; gains `withoutFragment` matching `ViewAddress.Target.withoutFragment`. |
| `MobileSheetStack.showReviewPage(path:fragment:)` | `survives` | A followed link: replaces the top page if it is that path, else pushes. |
| `MobileSheetStack.noteReviewFragment(_:path:)` | `added` | A page's report that its fragment moved: updates the top page only if it is still that path; never pushes. Split from a `push:` Bool on `showReviewPage` (concept review). |
| `WorkWindow.noteTarget(_:on:)` | `added` | Mac counterpart of the report verb, beside `noteFocus` / `noteScroll`: sets the Companion target and `visits[0].target` without `restore` (no `navigationGeneration` bump, no focus write, Waiting selection kept). Distinct from `navigate`, which a followed link still uses. |
| `ReviewPageLinks` | `survives` | Shared per-view link + bidirectional fragment coordinator (`show`, `depart`, `arrive`, `observe`, `fragment(of:in:)`, `fragmentChanged`). |
| `ReviewPageLinks.fragment` (public mutable `var`) | `collapsed` | Narrowed to `public private(set) var fragment: String?`, mutated only by `show(_:)` and `observe(_:)`. |
| `TaskFilesRevision.fileStamp(for:)` | `survives` | Pure lookup on existing `TaskFilesRevision`: returns matching `TaskScratchFile.stamp`, falling back to `revision` for non-scratch paths. |
| `TaskHTMLView.loading` | `deleted` | Replaced by `ReviewPageLinks`'s internal `arrived` state. |
| Per-document `ReviewPageLinks` + `self.links === links` check | `deleted` | One `ReviewPageLinks` lives for the `TaskHTMLView` lifetime (`.id(pageID)`), so clicks during the 800 ms debounce still report. |
| Direct `sheet.push(.reviewPage(...))` in `TaskWorkspaceView` | `deleted` | Collapsed into `sheet.showReviewPage(path:fragment:)`. |
| Injected page-world hash script / separate fragment cache | `deleted` (not added) | WebKit's published URL is the sole observation channel; the address holds the only persistent copy. |

Migration-only pieces: none (no SQLite migrations, no wire-protocol changes, no persisted schema changes—`ViewAddress.Target.page` already encodes/decodes `fragment`).

## Mechanism

### 1. Shared `ReviewPageLinks` (`swift/Loopflow/Views/ReviewPageRules.swift`)

No new types. Reshape `ReviewPageLinks` into a per-view bidirectional fragment coordinator:

```swift
@MainActor
public final class ReviewPageLinks: NSObject, WKScriptMessageHandler {
    private let path: String
    public private(set) var document: URL
    public private(set) var fragment: String?
    public var openLink: @MainActor (TerminalHyperlink) -> Void
    public var fragmentChanged: @MainActor (String?) -> Void
    private var arrived = false

    /// Address moved (link, Back). Returns true when the loaded page must apply it.
    public func show(_ fragment: String?) -> Bool {
        let changed = self.fragment != fragment
        self.fragment = fragment
        return arrived && changed
    }

    /// A new document is replacing the old one; stop reporting until it arrives.
    public func depart(baseURL: URL?) {
        document = baseURL ?? URL(string: "about:blank")!
        arrived = false
    }

    /// WebKit published a URL. Report a fragment on `document` that differs from `fragment`.
    public func observe(_ url: URL?) {
        guard arrived, let parsed = Self.fragment(of: url, in: document), parsed != fragment else { return }
        fragment = parsed
        fragmentChanged(parsed)
    }

    /// `.some(fragment)` when `url` belongs to `document` (`nil` inside `.some` means no/empty fragment);
    /// `nil` when `url` is `nil` or belongs to another document.
    static func fragment(of url: URL?, in document: URL) -> String?? { ... }
}
```

- `fragment(of:in:)` checks `raw.hasPrefix(prefix)` (`prefix = document.absoluteString`), accepts empty suffix (`.some(nil)`), `#<rest>`, or `%23<rest>` when `prefix == "about:blank"`. Empty `<rest>` returns `.some(nil)`; otherwise percent-decodes (matching `URLComponents.fragment` in `TerminalHyperlink`; falls back to raw if invalid `%`), treating empty result as `.some(nil)`.
- **Mac `arrive(in page: WebPage) async`:** loops while `fragment` changes mid-`await`: applies `fragment` if non-nil, then once `fragment == target`, sets `arrived = true`. (If `fragment == nil` on initial load, sets `arrived = true` without writing `location.hash`.)
- **iPhone `arrive(in webView: WKWebView)`:** called from `webView(_:didFinish:)`. If `fragment == nil`, sets `arrived = true` synchronously; otherwise runs `callAsyncJavaScript` and loops/sets `arrived = true` in the completion handler (or `Task` if `fragment` moved while awaiting).

### 2. Live file-rewrite detection (`TaskFilesRevision` + Review hosts)

Add `public func fileStamp(for path: String) -> String?` on `TaskFilesRevision` (`swift/Loopflow/Models/TaskWorkspace.swift`):
- Returns `scratchFiles.first(where: { $0.path == path })?.stamp ?? revision`.
- When an agent edits source files outside `.lf/scratch/`, a scratch page's stamp is unchanged → zero spurious reloads.
- When `lf page build` rewrites a different sibling page, the open page's stamp is unchanged → open sibling page stays completely undisturbed.
- When the open page itself is rewritten, its stamp changes → increments `pageAttempt` so `PageReader` re-reads only that file.

## Source of truth & affected surfaces

| Host / Surface | Source of truth | Page → address | Rewrite trigger | Absent / error behavior |
|---|---|---|---|---|
| **Mac Companion → Review (live)** (`WorkReviewView.reader` → `PageReader` → `TaskHTMLView`) | `ViewAddress.Target.page` (persisted in `WorkVisitLog`) | `TaskHTMLView` `.onChange(of: page?.url)` → `links.observe` → `fragmentChanged` → `window.noteTarget(.page(...), on: window.canvas)` (the guard `companion.target == .review \|\| companion.target.withoutFragment == target.withoutFragment` lives in `noteTarget`). Never `select` / `window.navigate`: `visit` forces focus to `.companion` and `restore` bumps `navigationGeneration` and clears `waitingSelection`. | `observeFiles(files.workspace, on: files.machine)` watching `fileStamp(for: path)`, plus existing `reach` / `localMachineId` / `checkpoints` `reload()` | Watch errors / `.unavailable` are silent (keep rendered page; reconnect triggers `reload()`). `PageReader` error keeps last HTML with Retry. Initial load & rewrites never fire `fragmentChanged`, and a report goes through `noteTarget`, so focus never moves (not from Terminal/Chat, not out of the page on a keyboard panel selection) and no Mac Back stop is added. |
| **Mac Companion → Review (retained)** (`WorkReviewView.detail .retainedPage`) | `ViewAddress.Target.retainedPage` (no fragment) | No-op (`fragmentChanged` default) | Never rewritten | Unchanged; links to files/siblings still post `ReviewLanding.filesUnavailable`. |
| **iPhone Companion → Review (live)** (`MobileReviewView.detail .page` → `PageReader` → `MobileReviewPage`) | `@Binding var target: ViewAddress.Target` | `WKWebView.url` KVO → `links.observe` → `fragmentChanged` → update `$target` (only while `case .page(machine, _, path, _) = target`) | `feed.client.observe(.workspaceFilesWatch)` watching `fileStamp(for: path)`, plus existing `machines` / `live` / `connectionRetry` / `checkpoints` `reload()` | Watch errors / `.unavailable` silent. `.id(html)` rebuilds `WKWebView` on changed HTML and arrives at live `fragment`. |
| **iPhone Companion → Review (retained)** (`MobileReviewView.detail .retainedPage`) | `ViewAddress.Target.retainedPage` (no fragment) | No-op | Never rewritten | Unchanged. |
| **iPhone Chat sheet** (`TaskWorkspaceView` → `MobileSheetContainerView` → `TaskFileView` → `MobileReviewPage`) | `MobileSheetStack.Page.reviewPage` | `WKWebView.url` KVO → `links.observe` → `sheet.noteReviewFragment(live, path: path)` | One-shot `TaskFileView.load()` (no file watch) | `MobileSheetContainerView` keys by `page.withoutFragment`, so live fragment updates and same-page links never refetch `TaskFileView`. `noteReviewFragment` never pushes, so a late KVO callback after **Back** cannot re-open the closed page. **Back** pops to the previous page's last live fragment. |
| **Browser (`lf page show`)** | `window.location.hash` | Already written by `runtime.js:215` (`history.replaceState`) | Manual `lf page show` / browser reload | Unchanged. |
| **Docs (`docs/surfaces.md`)** | User reference | — | — | Note near line 105 that the open panel survives a rebuild; update line 1614 from "its original fragment" to "the panel or anchor you left". |

## Boundaries & security

- **Subscriptions & CPU:** At most one `workspace.files.watch` subscription per mounted live Review page, cancelled immediately when switching pages or Companion modes. Scratch HTML writes refresh only `scratch_files` metadata stamps on the server (zero `git diff`). Mac keeps its 800 ms rewrite debounce; identical HTML is skipped by `.task(id: html)`.
- **Security & privacy:** No script is injected into the `.page` content world for fragment sync (observation uses only WebKit's host-side `WebPage.url` / `WKWebView.url` KVO). A page can only influence its own `fragment: String?` on the currently displayed `path`—never another path, Work, Machine, or external navigation. No auth, secrets, outbound telemetry, Modal/Daytona credential forwarding, Tailscale auth, or install/release publishing changes; `lf security-review` is not required.

## What goes

- Delete `TaskHTMLView.loading` state.
- Delete per-document `ReviewPageLinks` construction and `self.links === links` generation check in `TaskHTMLView.show()`.
- Delete public setter on `ReviewPageLinks.fragment` (becomes `public private(set)`).
- Delete direct `sheet.push(.reviewPage(...))` in `TaskWorkspaceView.swift` (replace with `sheet.showReviewPage(path:fragment:)`).
- Delete stale `"its original fragment"` wording in `docs/surfaces.md:1614`.

**Must survive:** applying fragment only after `DOMContentLoaded` on Mac, scroll restore after fragment application on Mac, 800 ms rewrite debounce on Mac, landed-page link refusals, comment ownership on sibling pages.

**Exclusions (follow-ups, not this PR):**
- iPhone scroll position across a rewrite (`.id(html)` creates a fresh `WKWebView`; preserving scroll requires in-place reload with a swappable bridge handler).
- `location.hash =` no-op when a local `file://` `baseURL`'s file vanished between read and load.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed. `WindowHeader`, `PaneHeader`, `ModeStrip`, and composer stay untouched.
- **Hierarchy.** Unchanged; the Review page keeps the pane, and `Heading > Content > Control/Metadata` and `sidebarFirstControl.minY == topRowStage.minY` stay untouched. The only visible change is that the active panel survives a reload.
- **Surfaces and themes.** No new `LoopflowDesign` primitives; `TaskHTMLView`, `MobileReviewPage`, `PageReader`, and `MobileSheetContainerView` are reused as they are across all 24 bundled themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` and inspect affected Review PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` (must stay visually clean and unregressed), plus one iPhone Simulator capture of a Review page after a rewrite with a non-default panel open.

## Passes

### Pass 1: Shared `ReviewPageLinks` + Mac `TaskHTMLView` & `WorkReviewView`
- Reshape `ReviewPageLinks` (`private(set) var fragment`, `fragmentChanged`, `show`, `depart(baseURL:)`, `arrive(in:)`, `observe`, `fragment(of:in:) -> String??`).
- Update `TaskHTMLView` to own one `ReviewPageLinks` for its lifetime, drop `loading`, observe `.onChange(of: page?.url)`, update `openLink`/`fragmentChanged` on change, and call `links.depart(baseURL:)` / `links.arrive(in:)` inside `show()`.
- Add `WorkWindow.noteTarget(_:on:)` (with the stale-page guard) and `WorkVisitLog.noteTarget(_:)`.
- Add `TaskFilesRevision.fileStamp(for:)` and wire `fragmentChanged` → `window.noteTarget` + `observeFiles` watcher in `WorkReviewView.reader`.
- Add `WorkFixtureTransport` hook to emit `TaskFilesRevision` frames in tests.
- Tests (`TerminalHyperlinkTests` + `WorkReviewTests`):
  1. `ReviewPageLinks.fragment(of:in:)`: `about:blank%23topic:7&node:work`, `about:blank%23`, `file:///p.html#a%20b`, `file:///p.html#`, no fragment, another document's URL, `nil`.
  2. Mac `TaskHTMLView`: `history.replaceState(null, "", "#end")` reports `"end"` and clearing reports `nil`; mounting with `fragment: "end"` never reports `nil`; echoing the reported fragment back does not trigger `hashchange`.
  3. Mac `TaskHTMLView` rewrite: mount with no fragment, page moves to `#end` via `replaceState`, feed report back as `fragment`, scroll to 400, rewrite HTML → arrives at `Second #end` with `scrollY == 400`; variant changes panel during the 800 ms debounce and preserves the newer panel.
  4. Mac `WorkReviewView` window fixture: follow sibling link `tech-topics.html#topic:7`, switch to `#topic:8` via `replaceState` → `workWindow.restoringVisit.target` updates to `fragment: "topic:8"`, `canStep(.back)`, `navigationGeneration`, `visitFocus`, and `selectedWaitingItem` (page opened from a Waiting row) all stay unchanged; a report arriving after the Companion left Review is ignored; emit `observeFiles` frame rewriting `tech-topics.html` → reloads at `#topic:8` without leaving `tech-topics.html`; emit rewrite for another page (`review.html`) → does not reload `tech-topics.html`.
- Run: `cd swift && swift test --disable-sandbox --filter 'WorkReviewTests|TerminalHyperlinkTests'`.

### Pass 2: iPhone `MobileReviewPage`, `MobileReviewView`, and Chat sheets
- Add `WKWebView.url` KVO in `MobileReviewPage.Browser.Coordinator` forwarding to `links.observe`; call `links.arrive(in: webView)` from `webView(_:didFinish:)`; update `updateUIView` to use `links.show(fragment)` and keep `openLink` / `fragmentChanged` fresh.
- Wire `fragmentChanged` (with stale-page guard) and `.workspaceFilesWatch` observer in `MobileReviewView.detail`.
- Add `MobileSheetStack.Page.withoutFragment`, `MobileSheetStack.showReviewPage(path:fragment:)`, and `MobileSheetStack.noteReviewFragment(_:path:)`; key `MobileSheetContainerView` by `page.withoutFragment`; update `TaskWorkspaceView` and `TaskFileView` to pass `fragmentChanged` (→ `noteReviewFragment`) and route links through `showReviewPage`.
- Extend `HeldServer` in `TaskFeedTests.swift` to support `workspace.files.watch` subscriptions and dynamic file content updates.
- Tests (`SessionLinksTests` + `SessionChatTests`):
  5. `MobileSheetStack`: `showReviewPage` replaces the same path in place and pushes another path; `noteReviewFragment` updates the top page and ignores a path that is not on top; `pop` restores earlier page with its last live fragment, `Page.withoutFragment` ignores fragment.
  6. iPhone Simulator (`SessionChatTests`): `replaceState` in sibling `tech-topics.html` updates bound `target` to `topic:8`; emitting a `workspace.files.watch` rewrite for `tech-topics.html` reloads the rewritten HTML at `topic:8` and captures a Simulator screenshot for visual verification.
- Run:
  `cd swift && swift test --disable-sandbox --filter 'SessionLinksTests'`
  `uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionChatTests/testRepositoryReviewFollowsUnlistedSiblingAndKeepsItsOwner`

### Pass 3: Docs & visual verification
- User docs updated in `docs/surfaces.md` (live Review reload/panel/scroll/relaunch behavior in **Review pages**, and Mobile sheet same-page link and **Back** behavior in the Mobile links table).
- Run `uv run python scripts/loopflow-dev.py screenshots` and inspect affected Desktop PNGs across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` plus the iPhone Simulator rewrite capture.

## Deferred findings

For `ship-review`. From the concept review of the plan (`.lf/scratch/concept-review.html`); none blocks this PR.

- **`fragment(of:in:) -> String??`.** The three states are real; the nested optional is easy to misread. Alternative: fold the prefix check into `observe` and test through `observe`, dropping the static. Taste, reversible.
- **Panel is in the address; scroll is view-local.** Leaving Review and returning, or quitting, restores the panel at the top of the page; iPhone loses scroll on every rewrite (`.id(html)`). Carrying scroll beside the fragment changes a persisted shape, so it is a separate outcome (~1 day).
- **An in-page `#anchor` resets every panel, and live sync makes that durable.** `runtime.js:240-243` re-applies group defaults on any `hashchange`; the address now records the anchor, so the panel is gone after the next rebuild. Existing runtime behavior; separate outcome (~10 lines in `runtime.js` plus a page test).
- **A page in an iPhone Chat sheet stays stale after a rebuild** (`TaskFileView.load()` is one-shot). Stated in the surfaces table; no real case yet.
- **Mac focus loss on a navigated panel click was read from code, not observed.** Pass 1 test 4's `navigationGeneration` / `visitFocus` assertions are the check.
