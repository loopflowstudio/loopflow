# Sibling compiled pages open as Review pages, at the linked view

Task b230e8. Follow-up to 00375b (PR #2314), ship-review f1, choice 2a.

## Problem and experience

A tech review compiles two pages that link each other: a node panel on
`.lf/scratch/tech-map.html` links to `tech-topics.html#topic:7`, and each topic
links back to `tech-map.html#node:work`. In a browser this is one click. In
Desktop and Mobile the click opens the HTML *source* of the other page in Files
and drops `#topic:7`, so the review's own cross-references are dead ends.

After this change: clicking that link in a Review page shows `tech-topics.html`
as a rendered Review page with topic 7 already showing. The link back shows the
map with that node's panel open. Comments, choices and Send work on the page you
arrive at exactly as if you had picked it from the Review list.

Shape: **additive series**. The keystone is live pages on Mac and iPhone (one
PR, Swift only, no Rust, no wire or storage change). Follow-ups are intent-level
below.

## Observations (from the code at ea9796df)

- The page runtime keeps panel state in the URL fragment. `wirePanels` in
  `rust/loopflow-definitions/src/builtins/page/runtime.js` applies
  `location.hash` at load and on every `hashchange`. So **setting
  `location.hash` after load is the whole delivery mechanism**, it works for
  every already-compiled page, and it also scrolls plain `#section` anchors.
- `TerminalHyperlink.init(pageLink:from:in:)` already resolves a sibling link to
  a checkout-relative path on every host (file base URL, `about:blank`,
  WebKit's `about:/` rewrite). It then strips any non-`#L` fragment and returns
  `.file`. That strip is the only place the fragment is lost.
- On Mac a target change inside the same Place replaces the current visit's
  target (`WorkVisitLog.record`); it is not a history stop. Following a sibling
  link therefore adds nothing to Back/Forward, same as picking another row.
- Mac `WorkReviewView.detail` already renders an unlisted `.page` when the
  Workspace's Work sits under the Review's Work (`linkedOwner`). iPhone only
  does so for the current Work's own Workspace.
- iPhone's `ReviewPageLinks` navigation delegate cancels every non-link
  navigation whose URL is not exactly the document URL, so a scripted
  `location.hash` change is cancelled there today.
- `ReviewPageItem.isCompiledPath` (`.html`, not `.page.html`, relative, no
  `..`) is the existing rule for "this file renders as a Review page".

## What to build

### 1. The link policy keeps the page and its fragment

`TerminalHyperlink` gains one case, produced only by `init(pageLink:)`:

```swift
case page(path: String, fragment: String?)   // checkout-relative, compiled path
```

In `init(pageLink:)`, after the path is resolved beside the linking page: if
`ReviewPageItem.isCompiledPath(resolved)`, return `.page(resolved, fragment)`
with the decoded fragment (nil when empty). Everything else keeps today's
behavior: other files open in Files and only `#L12` carries over; `.page.html`
sources stay files. All existing refusals (userinfo, query, `..`, unsafe
characters, parent segments) run before the new branch.

### 2. The address carries the fragment

```swift
case page(machineId: String, workspace: WorkspaceId?, path: String, fragment: String? = nil)
```

- Decode with `decodeIfPresent(String.self, forKey: .fragment)`; saved visits
  without the key keep decoding. Encoding stays synthesized.
- `Target.withoutFragment` returns the same page with no fragment. The Review
  list highlight, `review.pages.first { $0.id == … }` on both platforms, and
  `ReviewList.pageRow` compare through it, so a page at `#topic:7` still
  selects its row.
- `ReviewContents.selection` for `.page(machine, nil, path, fragment)` returns
  the matched page's Workspace **with the fragment kept**.

### 3. One way to show a fragment, both WebKit hosts

`ReviewPageLinks` takes `fragment: String?` and owns the script:

```swift
public static let showFragment = "location.hash = fragment;"   // argument: fragment
```

- Mac `TaskHTMLView`: new `fragment` property. After `page.load` finishes, call
  `showFragment` with the fragment as an argument (never interpolated). On a
  first load skip the scroll restore so an anchor jump is not undone; on a
  rewrite reload, set the fragment and then restore the saved offset as today.
- iPhone `MobileReviewPage`: new `fragment` property passed to
  `ReviewPageLinks`, which implements `webView(_:didFinish:)` and calls the same
  script. Its policy check allows a navigation whose URL equals the document
  URL once the fragment is removed.

### 4. Openers

A sibling opens **where the page linking to it is open**.

- Mac `WorkWindow.openLink`, `.page(path, fragment)`:
  - `files: .workspace(_, machine, workspace)` →
    `navigate(to: .init(place: canvas, target: .page(machineId: machine, workspace: workspace, path: path, fragment: fragment)))`.
    It stays in the Review being read (which may be a parent or repository
    Work), unlike file links, which go to the owning Work's Files.
  - `files: .landed` → handled as the file link it used to be, which posts the
    existing "This Work landed. View files in the PR." No new copy.
- `WorkReviewView.detail` passes the selected target's fragment to
  `TaskHTMLView`. `linkedOwner` already covers unlisted siblings.
- iPhone `MobileLinks` gains `withPages(_ open: @escaping (String, String?) -> Void)`.
  With no opener set, `.page` falls back to the file link (so retained pages and
  landed summaries post their existing reason).
  - `MobileReviewView` live page: opener sets
    `target = .page(machineId:workspace:path:fragment:)` for the same Workspace.
    Owner resolution adds one rule: a page in a Workspace that already has a
    listed page belongs to that page's Work. That lets siblings of another
    Work's page render with comments.
  - Sheet page (`TaskFileView(review:)`): `MobileSheetStack.Page.reviewPage`
    gains `fragment: String? = nil`; the opener pushes
    `.reviewPage(path:fragment:)`. The sheet's Back returns to the linking page
    as it was left.

### 5. Docs

`docs/surfaces.md`, "Focus panels, architecture maps, and sibling links": a
link to `tech-topics.html#topic:7` opens that page in Review showing topic 7;
`.page.html` sources and other files still open in Files, where only `#L12`
carries over.

## Demo

On the Dev build, in a Work with a tech review at a checkpoint:

1. Review → **tech-map**. Click a node, then a topic link in its panel.
2. The pane now shows tech-topics with that topic's pane open and its rail
   button pressed; the Review list highlights tech-topics.
3. Click the topic's map link: the map returns with that node's panel open.
4. Leave a note on the topic and Send: it arrives in Chat citing
   `.lf/scratch/tech-topics.html`.

Same walk on iPhone from Review, and from a Chat page card (sheet): Back from
the topics sheet shows the map where it was left.

## Constraints

- The fragment is data: passed as a script argument, never spliced into source
  or a URL string the app builds.
- No new trust: a sibling renders under the same rules as a page opened from
  Chat (offline rule list, bridge only when the page carries the build stamp,
  owner from the Workspace).
- The fragment is where you **arrive**, not live state. After arrival the page
  moves its own hash and the address does not follow. Two known edges:
  a rewrite reload returns to the linked view (today it returns to the default
  view), and re-clicking a link whose address is already current does nothing.
  Follow-up B removes both.
- A page that links to itself by filename on `about:blank` now reloads at the
  fragment instead of opening its own source. Correct result, one extra read.
- Retained pages and landed summaries behave exactly as today.
- No new controls, copy, or layout.

## Visual Intent

- **Chrome budget.** Nothing added, folded or removed; the page pane and its
  existing back affordances are unchanged.
- **Hierarchy.** The rendered page still dominates; the Review list selection
  moves to the sibling's row.
- **Surfaces and themes.** Reuses `ReviewList`, `PageReader`, `TaskHTMLView`,
  `MobileReviewPage`; no palette use.
- **Visual verification.** No layout change, so the proof is behavioral
  (below). Re-run the existing `mobile-review-anchors` Simulator capture and
  the Review catalog screenshots and confirm they are unchanged.

## How to verify (headless)

`uv run python scripts/test.py --swift --ios` passes, including:

- `TerminalHyperlinkTests.siblingPagesResolveBesideThePageOnEveryHost`: all
  three hosts now yield `.page(path: ".lf/scratch/tech-topics.html", fragment: "topic:7")`;
  add `notes.txt#topic:7` → file without line, `map.page.html#x` → file,
  `sub/other.html` → `.page` with nil fragment.
- `pageResolutionCannotTurnInvalidPathsIntoLinks` unchanged and still refusing.
- `WorkReviewTests`: a `TaskHTMLView` loaded with `fragment: "end"` reports
  `document.title == "#end"` through the existing `hashchange` fixture;
  `selection` keeps the fragment when it fills in the Workspace; a page target
  with a fragment round-trips through `JSONEncoder`/`JSONDecoder`, and a saved
  target without the key decodes with nil.
- `SessionChatTests.testMobileReviewPageLinks`: clicking
  `tech-topics.html#topic:7` calls the page opener with that path and fragment
  (was: file sheet); a `MobileReviewPage` built with a fragment reaches that
  hash on `about:blank`.

## Delete — do not maintain

- The comment and branch in `init(pageLink:)` that discard another page's view
  state (`// Other pages' view state (e.g. #topic:7) isn't a source line.`)
  narrows to non-page files. The `#L` rule itself survives.
- The `docs/surfaces.md` sentence saying a sibling link opens the source file.
- Test expectations that a sibling link is a `.file` / `.fileReference`.

## Slices (riskiest first)

1. `showFragment` after load on both hosts, plus the iPhone policy change, with
   the `hashchange` tests. This is the one assumption not yet run: a scripted
   hash change on `about:blank` reaches the page on iPhone.
2. `TerminalHyperlink.page` and its tests.
3. `Target.page` fragment, `withoutFragment`, `selection`, codable tests.
4. Mac opener and `WorkReviewView` wiring.
5. iPhone `withPages`, Review and sheet hosts, owner rule.
6. Docs.

Estimated ~150 implementation lines plus tests.

## Follow-ups (not in this PR)

- **A. Retained siblings.** A retained page linking to a sibling that the same
  landed Work retained opens it as `.retainedPage` with the fragment. Needs the
  landed context (Machine, Work, retained paths) at the link opener.
- **B. The address follows the page.** The page reports its hash to the host
  and the current visit's target is replaced in place, so leaving and returning
  restores the panel you were on and repeat clicks always act. Open: the
  runtime writes the hash with `history.replaceState`, which fires no
  `hashchange` and can fail on `about:blank`, so this likely needs a runtime
  hook and rebuilt pages.
- **C. Chat links.** Whether a Chat markdown link to `x.html#topic:7` should
  open the rendered page rather than Files. Undecided; people do link HTML they
  mean to edit.
