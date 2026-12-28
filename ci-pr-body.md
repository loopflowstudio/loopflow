Before this change, a live Review page lost its place: rebuilding the open page reloaded it at the link it was first opened to, and on iPhone, in-page links left Back pointing at a stale anchor. Now the panel you are reading survives rebuilds, sheet navigation, and relaunch on Desktop.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Preserve active Review page panel across rewrites and sync live hash · fa3fd8
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

**What changes**

- Desktop: a panel change inside a live Review (for example `#topic:8` written by the page itself) updates the saved visit without adding a Back stop or taking focus. Rebuilding the open page reloads it at the saved panel and keeps its scroll position. Rebuilding a sibling page leaves the open one alone. The Work window watches the Workspace's file stamps and reloads only when the open page's stamp changes.
- iPhone: an in-page panel link updates the current sheet page instead of pushing a new one. Back returns to the page at the panel you left. Rebuilds keep the panel.
- Why the address is observed: WebKit's `replaceState` does not fire `hashchange`, so the page's own panel changes are read from the URL and reported back. The report is recorded before it is applied, so the address update does not write the hash back into the page.
- Swift API: `ReviewPageLinks` now owns the displayed fragment (`show`, `depart`, `arrive`, `observe`) and no longer exposes a mutable `fragment`. `RegistryQuery.watchFiles` and `TaskFilesRevision.fileStamp` are new. `WorkVisitLog.noteTarget` records a panel change without navigating.
- Risks: if the file-watch stream drops, the last read stays on screen until the next navigation, so a rebuild during that outage is not shown. The Desktop reload depends on the server changing a scratch file's stamp on each build.

## User interface changes

- Commands: None.
- Views: Desktop Work window, Companion → Review. A panel change in a live Review updates the visit without a Back stop or focus change. Rebuilding the open page keeps its panel and scroll. iPhone Review sheet: in-page panel links update in place, and Back returns to the page at the panel you left.
- Task ID: none recorded.

## Model changes

None. The diff touches no storage, SQL, migrations, or wire types. The Desktop watch reuses the existing `workspace.files.watch` subscription.

**Walkthrough (not run here):** on Desktop, open a Work's Review that links to `tech-topics.html#topic:7`, follow the page's link to topic 8, then run `lf page build` on the source. The open page should stay at topic 8 at the same scroll position, with no extra Back entry.

**Not yet checked:** the iPhone Simulator flow and the Desktop rebuild path on a real Machine. Watch for scroll jumps when a rebuild arrives while the page is still loading.

**CI repair:** The headless Review fragment test now checks the DOM anchor on arrival and after changing the fragment. WebKit resolved the anchor even when its offscreen viewport reported a zero scroll offset. The rewrite test still checks scroll restoration.
