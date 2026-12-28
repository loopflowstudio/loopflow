# Keep the panel you are reading when a Review page is rewritten

Task fa3fd8, follow-up to #2324. Indivisible change, one PR, about 250 lines with tests.
Flow: `desktop` (touches `swift/` on Mac and iPhone; no new chrome).

## The problem

A Review page's address carries a fragment (`ViewAddress.Target.page(..., fragment:)`),
but only links write it. What you do inside the page never reaches it:

- Open `tech-map.html`, click the Work node. The panel opens; the address still
  says no fragment. An agent rebuilds the page, Review reloads it, and the panel
  snaps back to the default. Scroll is restored (Mac), the panel is not.
- Arrive at `tech-topics.html#topic:7`, switch to topic 8, page is rewritten:
  you are thrown back to topic 7.
- The address is stale for everything that reads it: Back, the visit log that
  reopens the window after relaunch, and a link to the fragment the address
  already holds (the address does not change, so nothing happens).

## What to build

**The address's fragment is the page's live fragment, in both directions.**
Links and Back write address → page (exists). The page now writes page → address
whenever its fragment changes. Rewrite preservation needs no mechanism of its
own: the reload applies the address's fragment, which is now current.

Page → address comes from WebKit's published URL, not from an injected script.
The page runtime switches panels with `history.replaceState`
(`rust/loopflow-definitions/src/builtins/page/runtime.js:215`), which fires no
`hashchange`, so a `hashchange` listener would miss exactly the compiled pages.
The URL covers `replaceState`, `location.hash =`, and anchor clicks alike.

## Observed (WKWebView probe, macOS 26, this Machine)

- KVO on `WKWebView.url` fires for `history.replaceState`, `location.hash =`
  and clearing the hash, with `baseURL` nil and with a file base.
- With `baseURL` nil the published URL is `about:blank%23topic:7&node:work`:
  the `#` arrives percent-encoded, so `URL.fragment` is nil. File base publishes
  a normal `…/page.html#topic:7&node:work`.
- `replaceState` succeeds on `about:blank` (the runtime's `try/catch` did not trip).
- With a file base whose file is missing, `location.hash = …` silently does
  nothing. Not hit today: the Mac base is the Workspace file just read.
- Not probed: that `WebPage.url` (the Mac `WebPage` API) publishes the same
  changes as `WKWebView.url`. Slice 1 proves or disproves it.

## Data structures

No new types. `ReviewPageLinks` (shared by both hosts) already holds `fragment`;
it becomes the one live value per page view and learns when to report.

```swift
public final class ReviewPageLinks {
    public private(set) var fragment: String?          // address and page agree on this
    public var fragmentChanged: @MainActor (String?) -> Void
    private var arrived = false                        // document loaded and shows `fragment`

    /// Address moved (link, Back). True when the loaded page must be told.
    public func show(_ fragment: String?) -> Bool      // set; return arrived && changed
    /// A new document replaces the old one; stop reporting until it arrives.
    public func depart()
    /// Called once the document's scripts ran: apply `fragment`, then report.
    public func arrive(in page) async                  // per platform, sets arrived after the apply returns
    /// WebKit published a URL. Report a fragment the address does not hold yet.
    public func observe(_ url: URL?)
    static func fragment(of url: URL?, in document: URL) -> String?
}
```

- `fragment(of:in:)` strips the document prefix from `absoluteString`, accepts
  `#` or `%23`, and percent-decodes. Empty means nil. It decodes the same way
  `TerminalHyperlink` does (`URLComponents.fragment`), so `a b` round-trips.
- `observe` drops everything before `arrived`. A fresh document publishes its
  fragment-less URL at commit; reporting that would erase the fragment the
  address is about to apply.
- `show` returning false when the value is unchanged is what stops the echo:
  page reports `x` → address becomes `x` → view sees `fragment == x` → no
  `location.hash = x` back into the page (which would re-scroll to an `id="x"`).

## Key changes

**Mac, `TaskHTMLView`.** One `ReviewPageLinks` for the view's lifetime instead
of one per document (path, base and `openLink` are fixed by `.id(pageID)`), so a
panel chosen during the 800 ms debounce or while the new document loads is not
lost: the old page keeps reporting until the swap. `show()` calls `depart()`
when it assigns the new `WebPage`, `arrive` after DOMContentLoaded, then
restores scroll as today. `.onChange(of: page?.url) { links.observe($0) }`.
`.onChange(of: fragment)` becomes `if links.show(fragment) { apply }`. The
`loading` state and the `links === links` generation check go away.

**Mac, `WorkReviewView.reader`.** `fragmentChanged` calls the existing
`select(.page(machineId:workspace:path:fragment:))`. `WorkVisitLog.record`
already replaces the current visit's target in place for the same canvas, so
there is no Back stop and the persisted visit reopens at the live panel.
Retained (landed) pages stay as they are: no fragment in their address, never
rewritten.

**iPhone, `MobileReviewPage.Browser`.** The coordinator observes
`WKWebView.url` by KVO into `links.observe`. `didFinish` calls `arrive`.
`.id(html)` still rebuilds the web view on a rewrite; the new one arrives at
the address's fragment, which is now live.

**iPhone hosts.** `MobileReviewView` sets
`target = .page(..., fragment: live)`. The sheet stack gets one verb used by
both links and reports:

```swift
// MobileSheetStack
public func showReviewPage(path: String, fragment: String?)
// top is this path → replace its fragment in place; otherwise push
```

`MobileSheetContainerView` keys a review page by path only (`.id(page)` today
includes the fragment, so an in-place fragment change would rebuild and refetch
the page). Back then restores the previous page at the panel it was left on,
and a link to the page already on top no longer stacks a second copy of it.

**Docs.** `docs/surfaces.md:1614` says Back restores "its original fragment";
it becomes the panel or anchor you left. Add one sentence near line 103: the
open panel survives a rebuild.

## Demo

Mac, Dev build: open a Work's Review on a compiled page with panels
(`tech-map.html`), click a node so its panel opens, scroll. In a terminal run
`lf page build .lf/scratch/tech-map.page.html` in that Workspace. The page
reloads with the same panel open at the same scroll position. Quit and reopen:
same panel. On the phone: same click, rebuild, same panel.

## How to verify

```bash
cd swift && swift test --disable-sandbox --filter 'WorkReviewTests|TerminalHyperlinkTests'
uv run python scripts/test.py swift ios     # gate owns the full suites
```

Tests that fail when the feature fails:

1. `fragment(of:in:)`: `about:blank%23topic:7&node:work`, `file:///p.html#a%20b`,
   no fragment, another document's URL.
2. Mac: page calls `history.replaceState(null, "", "#end")` on click →
   `fragmentChanged("end")`; mounted with `fragment: "end"`, it never reports nil.
3. Mac rewrite: mount with no fragment, page moves itself to `#end`, feed the
   report back as the view's fragment, swap the HTML → title `Second #end`,
   `scrollY == 400`. A variant clicks during the debounce.
4. Mac window fixture: an in-page fragment change updates
   `workWindow.restoringVisit.target` and leaves `canStep(.back)` unchanged.
5. `MobileSheetStack.showReviewPage`: same path replaces, other path pushes,
   `pop` returns the earlier page with its last fragment.
6. iPhone Simulator (`TaskFeedTests` page fixture): `replaceState` in the page
   updates the bound `target`.

## Slices, riskiest first

1. `ReviewPageLinks` reporting plus Mac `TaskHTMLView` with tests 1–3. Settles
   whether `WebPage.url` publishes `replaceState`. If it does not, fall back to
   reading `location.hash` from the page at the same points; the type and the
   tests stay.
2. `WorkReviewView` write-back, test 4.
3. iPhone: KVO, `MobileReviewView`, sheet stack verb and identity, tests 5–6.
4. Docs.

## Delete — do not maintain

- `TaskHTMLView.loading` and the per-document `ReviewPageLinks` with its
  identity-as-generation check.
- Direct `sheet.push(.reviewPage(...))` calls for links
  (`TaskWorkspaceView.swift:598`); the first open at line 575 may keep `push`
  or use the verb.
- Public mutable `ReviewPageLinks.fragment` set from outside (replaced by `show`).

Must survive: applying the fragment only after DOMContentLoaded on Mac, scroll
restore after the fragment, the 800 ms rewrite debounce, landed-page refusals.

## Constraints

- No script injected into the page world for this; a page cannot forge more
  than its own fragment either way.
- No second copy of the fragment outside the address and `ReviewPageLinks`.
- No `#available` shims; `WebPage` requires macOS 26 already.

## Visual Intent

- **Chrome budget.** No chrome added, folded or removed. Headers and composer untouched.
- **Hierarchy.** Unchanged; the page keeps the pane. The only visible difference
  is which panel is open after a reload.
- **Surfaces and themes.** No new primitives; `TaskHTMLView`, `MobileReviewPage`
  and the sheet container are reused as they are.
- **Visual verification.** Existing Review screenshots must be unchanged
  (`uv run python scripts/loopflow-dev.py screenshots`, Loopflow Dark, Loopflow
  Light, Terracotta), plus one Simulator capture of a Review page after a
  rewrite with a non-default panel open.

## Follow-ups (not this PR)

- iPhone scroll position across a rewrite. `.id(html)` builds a new web view, so
  scroll is lost and a fragment with a matching `id` scrolls to it. Fixing it
  means reloading in the same `WKWebView` with a per-document bridge handler.
- `location.hash =` does nothing on a file base whose file has vanished.
