# Load every Mac Review page on about:blank

Task 9ba34b, follow-up to PR #2381 (`e798d4`) ship-review f1.

## Outcome & demo

Every native Review page—Desktop and Mobile, local and remote, live and retained—loads on
`about:blank`. There is no `file:` vs `about:` split in `ReviewPageLinks` or `TerminalHyperlink`,
and `WorkReviewView.baseURL` with its lexical `.standardized` path logic is gone. Compiled pages
continue to load stamped captures through the bridge, route sibling page links (`tech-topics.html#topic:7`),
anchors (`#end`), and file links (`file.rs#L12`) identically across hosts, and run `data-lf`
operations against the local checkout on local Workspaces and `query.repositoryPath` on remote ones.

**Headless acceptance check:**

```bash
scripts/test_desktop.sh --filter 'TerminalHyperlinkTests|WorkReviewTests|WorkCompanionTests|DesignDisciplineTests|DesignRatchetTests'
grep -rn 'isFileURL\|baseURL' \
  swift/Loopflow/Views/ReviewPageRules.swift \
  swift/Loopflow/Models/TerminalHyperlink.swift \
  swift/LoopflowMac/Work/WorkReviewView.swift
```

First command passes (including a new `WorkReviewTests` assertion that a mounted `TaskHTMLView`
reports `location.href == "about:blank"`). Second command prints nothing (exit 1).

**Interactive check (during implementation):** open a local Work's compiled Review page with
captures in Loopflow Desktop Dev, click a sibling page link, an anchor, and a `file.rs#L12` link,
and confirm each lands where it did before.

## Probe & inventory facts

**The original CLI probe loaded no sibling files on macOS 26.7.4.** Probing both `WKWebView.loadHTMLString`
and `WebPage.load(html:baseURL:)` with relative, nested, `../`, and absolute `file://` `<img>`,
`<link rel=stylesheet>`, `<script src>`, and `fetch("d.json")`:

| Capability | `file:///…/index.html` | `about:blank` |
|---|---|---|
| Relative, nested, `../`, absolute `file:` `<img>` | `naturalWidth` 0 | `naturalWidth` 0 |
| Sibling CSS and `<script src>` | not applied / not run | same |
| `fetch` of sibling | `Load failed` | invalid URL |
| `localStorage` | works | throws `SecurityError` |
| `location.href` | the `file://` URL | `about:blank` |

**Correction during implementation.** A mounted pre-change `TaskHTMLView` in a debug
AppKit window loaded no sibling PNG, CSS or script from this checkout’s `.lf/scratch` with
either base. But in `URL.temporaryDirectory`, the same `file:` base loaded all three.
An embedded PNG loaded in every case. The original blanket claim about filesystem access
was wrong. See `.lf/scratch/origins.log` and `ReviewOriginProbe.swift`. Temporary checkouts
can lose sibling resources. Keep the single document policy and use stamped captures.
This was a mounted Swift test, not a separate launch of the Dev app.

**Scratch page inventory on this Machine** (331 listable `.lf/scratch/**/*.html` excluding
`*.page.html` across `~/.lf/workspaces` and `~/src`): 69 compiled (`#lf-page` stamp), 262
hand-written.
- 107 hand-written pages reference relative `<img>`, 40 relative CSS `url()`, 11 `<video>`/`<source>`,
  10 `<link>`, 3 `<iframe>`. Only the references were counted. Actual loading depends on the directory as above.
- 63 hand-written pages touch `localStorage` (theme/picks). 62 wrap access in `try` (they lose
  reload persistence on local Mac, matching remote Mac and iPhone); 1 (`redesign-studio/index.html`)
  has an unguarded write in a click handler. Compiled pages use the native bridge and already wrap
  their `localStorage` fallback in `try` (`rust/loopflow-definitions/src/builtins/page/runtime.js:681-695`).
- `WorkReviewView.reader` was using `base != nil` solely as a proxy for local Machine locality in
  `localDirectoryOverride`.

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `WorkReviewView.baseURL(machine:local:directory:path:)` | **deleted** | Only existed to construct a `file:` base URL for local Mac pages and lexically `.standardized`-normalize it. |
| `TaskHTMLView.baseURL` | **deleted** | Every `TaskHTMLView` uses WebKit’s default `about:blank`. |
| `ReviewPageLinks.document` (mutable `URL`) | **deleted** | The address is one constant, `URL.reviewDocument` (`about:blank`), beside `reviewAnchor` in `TerminalHyperlink.swift`. `ReviewPageLinks` reads it. `TaskHTMLView` uses `page.load(html:)`. |
| `URL.reviewAnchor(in document: URL)` | **collapsed** | Becomes computed property `URL.reviewAnchor: String?` matching only `reviewDocument` followed by `#…` or `%23…`. No second `"about:blank"` literal. |
| `TerminalHyperlink.init?(pageLink:from:in:)` `document`, `blank`, `base`, `url.isFileURL` guard arm | **deleted** | Becomes `init?(pageLink:from:)`; `about:/` path handling needs no `blank` check, `resolve` always uses `checkoutRelativePath(_, in: "")`, and `file://` URLs fall straight through to shared `TerminalHyperlink(url:)`. |
| `ReviewPageLinks.install` same-origin `link.href.split("#")[0] === location.href.split("#")[0]` branch | **deleted** | Dead on `about:blank` (opaque path cannot resolve a schemeless `href` to `about:blank`; `#…` and `about:blank#…` are already handled above it). |
| Local-vs-remote check in `WorkReviewView.reader` | **collapsed** | Direct boolean `let local = files.machine == store.localMachineId` for `localDirectoryOverride`, instead of inferring locality from `base != nil`. |
| `ReviewPageLinks` | **survives** | Shared Mac (`WebPage.NavigationDeciding`) and iPhone (`WKNavigationDelegate`) navigation policy, click interception, and fragment sync. |
| `TaskHTMLBridge.localDirectoryOverride` | **survives** | Rewrites remote `data-lf` operation `directory` to local `query.repositoryPath` when Desktop executes an operation from a peer Machine's compiled page. Deleting it needs one rule for where a page operation runs; deferred. |
| `ReviewPageItem.isCompiledPath(_:)` | **survives** | Guards direct sibling/link page routing against `.page.html`, absolute, and `..` paths. The name overstates it (true for any hand-written `.html`; the stamp decides compiled); rename deferred. |

Migration-only pieces: none (no storage, schema, wire DTO, or upgrade steps).

## Source of truth & affected surfaces

**Canonical document address:** `URL.reviewDocument` (`URL(string: "about:blank")!`) in
`swift/Loopflow/Models/TerminalHyperlink.swift`. The inline-frame allowlist in `decide`
(`about:blank`, `about:srcdoc`) is a different rule and keeps its own literals.

**Sibling host comparison:**

| Surface / host | Document origin | Link & navigation rule | Captures & state | Difference after this change |
|---|---|---|---|---|
| **Desktop live — local Machine** (`WorkReviewView` → `TaskHTMLView`) | `about:blank` (was `file://…`) | `ReviewPageLinks` (`WebPage.NavigationDeciding`) | Stamped captures & drafts via `TaskHTMLBridge`; `data-lf` ops keep stamped local `directory` (`localDirectoryOverride` returns `nil`) | Matches remote Mac and iPhone; drops `file:` origin and `localStorage` |
| **Desktop live — remote Machine** (`WorkReviewView` → `TaskHTMLView`) | `about:blank` | `ReviewPageLinks` | Stamped captures & drafts via `TaskHTMLBridge`; `data-lf` ops override `directory` via `query.repositoryPath` | Unchanged except absolute `file://` links (below) |
| **Desktop retained** (`WorkReviewView` → `TaskHTMLView`) | `about:blank` | `ReviewPageLinks` (`bridge: nil`, `files: .landed`) | Embedded in HTML; read-only | Unchanged |
| **Mobile live & retained** (`MobileReviewView` → `MobileReviewPage`) | `about:blank` (`loadHTMLString(_, baseURL: nil)`) | `ReviewPageLinks` (`WKNavigationDelegate`) | Stamped captures & drafts via `ReviewPageBridge` | `baseURL: nil` arg removed; unchanged except absolute `file://` links (below) |
| **Browser loopback** (`lf page show` → `rust/loopflow/src/server/loopback.rs`) | `http://127.0.0.1:<port>/<token>/f/<path>` | Server-enforced token + CSP + `O_NOFOLLOW` + SHA-256 | Stamped captures via HTTP; drafts in origin `localStorage` | Out of scope; unchanged (still serves on loopback origin) |
| **Inline Chat cards** (`SessionChatView`) | Native SwiftUI (`#lf-page` stamp only) | No WebKit | Drafts shared via `ReviewComments` | Unchanged |

**One link changes on every host, remote and Mobile included.** With the `url.isFileURL` arm gone,
an absolute `file://` link with a fragment that is not a line (`file:///co/notes.md#summary`,
`file:///co/page.html#topic:7`) is refused with the shared `Use #L followed by a valid line number
in a file link.` Today `about:blank` hosts drop the fragment and open the file in Files, and the
local Mac opens a sibling page. Relative links (`notes.md#summary`, `page.html#topic:7`) keep
their current results. Direction: an absolute `file://` link is an ordinary link and gets the
checks Chat and Terminal apply.

**Absent / error states:**
- `ReviewPageRules.offline()` returns `nil`: `TaskHTMLView` and `MobileReviewPage` refuse to mount
  the web view and show the offline-rules unavailable message (unchanged).
- `store.localMachineId == nil` or remote Machine with `workspace == nil`: `local` is `false`,
  `localDirectoryOverride` throws `RegistryQueryError("Workspace unavailable")` (unchanged).
- Local Machine (`files.machine == store.localMachineId`): `localDirectoryOverride` returns `nil`
  directly (even if `workspace` is transiently absent from projection, the stamped local path
  remains valid).
- Explicit `file://` links: routed through `TerminalHyperlink(url:)` identically to Chat and
  Terminal (`file:///co/other.rs#L3` and `file:///co/page.html` open in Files; invalid fragments
  such as `file:///co/page.html#topic:7` are refused consistently).

## Boundaries & security

- **Security posture strictly improves:** local Mac pages no longer carry a `file:` origin or
  rely on lexical `.standardized` URL matching against WebKit's first-load URL. `docs/security.md`
  (lines 166–176) already states the rule in `about:blank` / `about:srcdoc` terms.
- **`lf security-review` not needed:** no auth, secrets, credentials, outbound network data, or
  new untrusted input surface; strictly removes a privileged `file:` base URL path.
- **Known limits:** hand-written scratch pages cannot use `localStorage` or load sibling files in
  native Review (documented in one sentence under `docs/surfaces.md` **Review pages**).

## What goes

Delete in this change (do not maintain or paper over):
- `WorkReviewView.baseURL(machine:local:directory:path:)` (`swift/LoopflowMac/Work/WorkReviewView.swift`).
- `TaskHTMLView.baseURL` stored property (`swift/LoopflowMac/Views/TaskHTMLView.swift`).
- `baseURL:` parameters on `ReviewPageLinks.init` and `ReviewPageLinks.depart` (`swift/Loopflow/Views/ReviewPageRules.swift`), and `baseURL: nil` at `MobileReviewPage` (`swift/LoopflowiOS/MobileReviewPage.swift`) and `WorkReviewView`.
- `in document: URL` parameter on `URL.reviewAnchor` and `TerminalHyperlink.init?(pageLink:from:in:)`, plus `blank`, `base`, and `|| url.isFileURL` (`swift/Loopflow/Models/TerminalHyperlink.swift`).
- Dead `link.href.split("#")[0] === location.href.split("#")[0]` check in `ReviewPageLinks.install(in:)`.
- Obsolete test cases & fixtures:
  - `WorkCompanionTests.compiledPageLinksStayRelativeAndRemoteHTMLNeverGetsALocalBase`: drop the three `WorkReviewView.baseURL` assertions and rename to reflect `isCompiledPath` only.
  - `TerminalHyperlinkTests`: drop `file:///co/page.html` / `file:///p.html` base parameters and `file:` rows in `reviewLoadsOnlyTheSuppliedDocument`, `reviewAnchorsStayInTheMainFrame`, `reviewHandsOffWebLinksForEveryTarget`, `reviewAnchorOnlyAcceptsTheDisplayedDocument`, and `siblingPagesResolveBesideThePageOnEveryHost`.
  - `WorkReviewTests`: drop temp-file creation in `localReviewPageNavigatesToAnchorsAndHandsOffWebLinks`; drop `local:` parameter and temp file in `pageArrivesAtFragmentAndChangesItInPlace`; update `localReviewPageKeepsDiskFilesOutOfThePageAndFrames` to use `<a id="anchor" target="sub" href="#end">` (on `about:blank`, `page.html#end` is a sibling page link, not an in-page anchor) and real `file://` URLs for the blocked `<iframe>` and `location.href` redirect so disk-load refusal stays genuinely tested.
  - `SessionChatTests.testMobileReviewPageLinkRouting`: drop `document` argument in `TerminalHyperlink(pageLink:from:)`.

**Add:** `file:///co/page.html#topic:7` and `file:///co/notes.md#summary` rows in
`TerminalHyperlinkTests.pageLinksKeepTheSharedChecks`, pinning that absolute `file://` links get
exactly the shared answer.

**Must survive:**
- `file:///co/other.html` and `file:///co/page.html?query#end` rows in `TerminalHyperlinkTests.reviewLoadsOnlyTheSuppliedDocument` (proves navigation to disk URLs stays cancelled).
- `file:///co/other.rs#L3` in `TerminalHyperlinkTests.pageLinksKeepTheSharedChecks` and `SessionChatTests.testMobileReviewPageLinkRouting`.
- `file://user@host/…` and `file:///co/file.md?query#topic:7` in `TerminalHyperlinkTests.pageResolutionCannotTurnInvalidPathsIntoLinks`.

**Exclusions:**
- No `localStorage` shim for hand-written pages (see `.lf/scratch/questions.md`).
- No sibling-asset loading for unstamped hand-written pages.
- No `release/unreleased/` entry (nothing to upgrade).

## Passes

Built in a2d758d73d. 106 Desktop and two iOS tests passed. Inspected three themes and checked a real compiled page in mounted TaskHTMLView (see probe.log). A separate interactive Dev launch remains deferred. See the temporary-directory correction above.

## Visual Intent

No pixel changes; recorded because the change touches `swift/` UI views.

- **Chrome budget.** Unchanged: `WindowHeader` and `PaneHeader` keep their existing height and controls; nothing added, folded, or removed.
- **Hierarchy.** Unchanged: the Review list/detail split and embedded web page fill the same framed pane geometry.
- **Surfaces and themes.** No `LoopflowDesign` primitive or theme token touched.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` and inspect the rendered Review PNGs (`work-review`, `work-review-held`, etc.) directly across `Loopflow Dark`, `Loopflow Light`, and `Terracotta` to confirm Review panes and stamped captures still render cleanly with zero regressions.

## Deferred findings

From concept-review (plan review, 2026-12-28). None blocks this Task; `ship-review` decides each.

- **Hand-written pages with files beside them.** Review lists every scratch `.html`; 107 of 262
  hand-written pages on this Machine reference a relative picture. Native Review on
  `about:blank` does not load these. Options: Review reads sibling scratch files for unstamped pages through the path stamped
  captures use, or pictures require `lf page build` and Review says so. About a day once chosen.
  Recommendation: file a Task.
- **Where a page operation runs has three rules.** Local Desktop sends the stamped builder
  `directory` to its own server; remote Desktop swaps in this Mac's path for the repository; Mobile
  sends the stamped path untouched to the connected Machine. One rule (the host names the
  repository) would delete `localDirectoryOverride` and the local check. Unverified for `memory.*`.
  Recommendation: file a Task to investigate.
- **`isCompiledPath` names path shape, not the stamp.** Rename (for example `isPagePath`), under an
  hour, no behavior. Recommendation: drop unless the area is touched again.
- **Subframe anchor guard.** `mainFrame == true ? policy : .cancel` in `decide` existed to stop a
  disk load. On `about:blank` the worst case is an inline frame going blank. Kept; the compress
  pass removed its comment, so the line now carries no reason. Restore one line of why, or delete
  the guard with its test rows. Recommendation: drop unless the area is touched again.
- **`<base href>` in a hand-written page** turns a `#end` click into a web-link handoff on every
  host. Speculative; no page found doing it.

From concept-review (built review of b3195ee136, 2026-12-28). Verdict: advance; no Review targets.

- **The loaders trust WebKit's default address.** `URL.reviewDocument` is what the policy expects;
  `page.load(html:)` and `loadHTMLString(_, baseURL: nil)` do not pass it. Desktop is pinned by the
  mounted `location.href` assertion, Mobile by nothing. A moved default would leave the page empty
  (the first load is cancelled), which is loud. Recorded direction keeps the constant internal.
  Recommendation: drop.
- **Why sibling files loaded only from a temporary directory.** The `file:` base granted nothing;
  siblings loaded only where the web content process could already read. Observed in the mounted
  probe, not traced into WebKit. Only a checkout in a temporary directory loses anything. Folds into
  the hand-written pages finding above.
- **Not exercised:** an interactive Dev launch against a real remote Machine, and a hand-driven
  iPhone.
