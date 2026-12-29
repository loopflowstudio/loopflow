# Load every Mac Review page on about:blank

Task 9ba34b, follow-up to PR #2381 ship-review f1. Indivisible change, one PR, about −60 lines net.

## What the inventory found

**A `file:` base loads no sibling files today.** Probe on macOS 26.7.4: one HTML string with a relative
`<img>`, a nested `<img>`, a `../` `<img>`, an absolute `file://` `<img>`, a `<link rel=stylesheet>`,
a `<script src>`, and a `fetch("d.json")`, loaded with `WKWebView.loadHTMLString` and with
`WebPage.load(html:baseURL:)`, on a `file:` base and on `about:blank`.

| | `file:///…/index.html` | `about:blank` |
|---|---|---|
| relative, nested, `../`, absolute `file:` images | `naturalWidth` 0 | 0 |
| sibling CSS and script | not applied, not run | same |
| `fetch` of a sibling | `Load failed` | invalid URL |
| `localStorage` | works | throws `SecurityError` |
| `location.href` | the file URL | `about:blank` |

Both APIs gave identical rows. WebKit grants the content process no read access for an HTML-string
load, so the relative files that hand-written pages name already fail on the local Mac exactly as
they do on a remote Machine and on iPhone. The probe ran as an unsandboxed command-line binary, not
inside Loopflow Desktop; the app cannot be more permissive than that.

**Hand-written pages do name relative files.** 331 listable scratch pages on this Machine
(`.lf/scratch/**/*.html` minus `*.page.html`, across `~/.lf/workspaces` and `~/src`): 69 compiled
(carry the `lf-page` stamp), 262 hand-written. Of the hand-written: 107 use a relative `<img>`,
40 a relative CSS `url()`, 11 a relative `<video>`/`<source>`, 10 a relative `<link>`, 3 a relative
`<iframe>`. None of these render in Review on any host today. This Task does not change that; see
questions.

**What the `file:` base actually buys, and what moving costs:**

1. `localStorage`. 63 hand-written pages use it (theme choice, picked marks). On `about:blank` it
   throws. 62 of the 63 wrap every access in `try`, so they keep working and lose only persistence
   across reloads; one page (`redesign-studio/index.html`) has an unguarded write inside a click
   handler. Compiled pages keep state through the bridge and already guard their fallback.
2. Absolute `file://` links to a sibling compiled page resolve to `.page` on a `file:` base. On
   `about:blank` they become an absolute `.file` link, which the window still resolves inside the
   checkout and opens in Files. Relative sibling links (what compiled pages write) are unaffected:
   the click script posts the authored href before WebKit resolves it.
3. `WorkReviewView.reader` uses `base != nil` as its "this page is on the local Machine" test for
   the operation `directory` override. That is a locality fact wearing a URL.

Nothing else reads the base.

## What to build

Every Review page, on Desktop and Mobile, local and remote, live and retained, loads on
`about:blank`. `ReviewPageLinks` stops carrying a document URL; there is one document address and
it is a constant.

## Data structures

- `ReviewPageLinks.document: URL` (mutable, set in `init` and `depart`) becomes
  `static let document = URL(string: "about:blank")!`.
- `TaskHTMLView.baseURL` is removed.
- No wire, storage, or Rust change.

## Key functions

```swift
// swift/Loopflow/Views/ReviewPageRules.swift
public init(path: String, fragment: String? = nil, openLink: @escaping @MainActor (TerminalHyperlink) -> Void)
public func depart()                        // page = nil; awaitingInitialLoad = true

// swift/Loopflow/Models/TerminalHyperlink.swift
extension URL { var reviewAnchor: String? } // "#x" or WebKit's "%23x" after about:blank
public init?(pageLink url: URL, from path: String)
```

- `init?(pageLink:from:)`: drop `blank`, drop `base`; `aboutPath` loses its `blank &&`; `resolve`
  becomes `checkoutRelativePath(linkedPath, in: "")` joined under the page's directory. Keep the
  `url.isFileURL` arm of the guard so an authored `file:` href still gets the file checks.
- `TaskHTMLView.show`: `page.load(html: html, baseURL: ReviewPageLinks.document)`; `links.depart()`.
- `WorkReviewView.reader`: `let local = files.machine == store.localMachineId`;
  `localDirectoryOverride` returns `nil` when `local`. Both `TaskHTMLView` call sites lose `baseURL:`.
- `MobileReviewPage`: drop `baseURL: nil` from the `ReviewPageLinks` init. `loadHTMLString(_, baseURL: nil)` stays.
- `decide`: unchanged policy. Reword the subframe comment; no path reaches disk any more.

## Delete — do not maintain

- `WorkReviewView.baseURL(machine:local:directory:path:)` and its lexical `.standardized`.
- `baseURL` parameters on `ReviewPageLinks.init`, `ReviewPageLinks.depart`, `TaskHTMLView`.
- `in document:` on `reviewAnchor` and `TerminalHyperlink(pageLink:)`, with the `blank` and `base` locals.
- Tests, with their fixtures:
  - `WorkCompanionTests.compiledPageLinksStayRelativeAndRemoteHTMLNeverGetsALocalBase`: keep the
    `isCompiledPath` assertions under a name that says so; drop the three `baseURL` assertions.
  - `TerminalHyperlinkTests`: every `"file:///co/page.html"` and `"file:///p.html"` base argument;
    the `file:` row of `siblingPagesResolveBesideThePageOnEveryHost`; the `base` parameter where
    only `about:blank` remains.
  - `WorkReviewTests.localReviewPageNavigatesToAnchorsAndHandsOffWebLinks`: drop the temp file write.
    `pageArrivesAtFragmentAndChangesItInPlace(local:)`: drop the `local` argument and temp file.

Must survive: the `file:///co/other.html` and `file:///co/page.html?query#end` rows in
`reviewLoadsOnlyTheSuppliedDocument` (a page may still try to navigate to disk; it stays cancelled),
and `pageLinksKeepTheSharedChecks` on `file:///co/other.rs#L3`.

## Constraints

- No behavior change for remote Machines, retained pages, or iPhone; they already run this path.
- `docs/security.md:171` already states the rule in `about:blank` terms. Add one line to
  `docs/surfaces.md` Review pages: a page is one self-contained HTML document; files beside it do
  not load, and `localStorage` is unavailable.
- No `release/unreleased/` entry: nothing to upgrade.

## Demo

Open a local Work's compiled Review page in Loopflow Desktop Dev, click a sibling page link, an
anchor, and a `file.rs#L12` link: each lands where it did before. Then, from the checkout:

```bash
grep -rn "isFileURL\|baseURL" swift/Loopflow/Views/ReviewPageRules.swift swift/LoopflowMac/Work/WorkReviewView.swift
```

prints nothing.

## Verify

```bash
uv run python scripts/test.py --list     # then the Swift suite it names for swift/
```

Expected: `TerminalHyperlinkTests`, `WorkReviewTests`, `WorkCompanionTests`, and iOS
`SessionChatTests.testMobileReviewPageLinkRouting` pass. New assertion in `WorkReviewTests`: a
mounted local page reports `location.href == "about:blank"`.

## Slices

1. `TerminalHyperlink` and `reviewAnchor` lose the document parameter; link tests collapse to one base. Riskiest: absolute `file:` link behavior shifts here.
2. `ReviewPageLinks` constant document; `TaskHTMLView` and `MobileReviewPage` call sites.
3. `WorkReviewView`: delete `baseURL`, add `local`.
4. Docs line; run the suite; Dev-app pass over one compiled page with captures.

## Visual Intent

No pixel changes. Recorded because the diff is under `swift/`.

- **Chrome budget.** Unchanged; nothing added, folded, or removed.
- **Hierarchy.** Unchanged; the page fills the same pane.
- **Surfaces and themes.** No `LoopflowDesign` primitive touched.
- **Visual verification.** Render the Review screenshots and inspect one compiled page with stamped captures in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` to confirm images still arrive through the bridge.
