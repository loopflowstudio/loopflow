Before this, opening a Session's checkout from Work meant hunting through Changes, and Changes often asked you to pick a Machine even when the Session was clearly running on one. Now a Session's **Brief** shows its Workspace as a link, Changes defaults to that Session's Machine when the Work has a checkout there, and page links from an unbound Session open the Work that owns the Workspace.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Polish Desktop Session page links, Changes Machine default, and Brief Workspace link · 03042e
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

- **Brief:** a Session with a reported Workspace shows a **Workspace** facet with the branch. Clicking it opens that Workspace. A Session with no reported Workspace shows no facet, and a Session whose Workspace was pruned also shows none.
- **Changes:** from a Workspace or Session, Changes preselects that item's Machine when the Work has a checkout there. Explicit Machine choices still win. Work with checkouts on several Machines and no Session context still asks you to choose.
- **Page links:** in an unbound Session inside a bound Workspace, a clickable page path now appears in Chat. Opening it switches to the Work that owns the Workspace, unless the current Review scope already includes that Work. Inline Review choices still need both the Session and Workspace bound. If the Workspace is unbound, the page doesn't open and Desktop shows "Review pages require a bound Workspace."
- **Command palette:** the palette's checkout target now uses the Workspace the Session reports.
- **Snapshot scene:** a new `work-unbound-session-brief` snapshot scene covers the Brief layout.

Commands and stored data: none added, removed or renamed.

## Model changes

No stored model change. Storage tables, columns and `-- leaving:` marks are unchanged, and no `lf` command or wire DTO changed. The Swift `ViewAddress.Target` gains `machineId`, and `WorkTreeProjection` drops `machine(for:)` in favour of a `workspacePlace` helper on session reports. I did not run `scripts/model_size.py` for this description.

## Risks and limits

- Changes preferring a Session's Machine relies on the Session's reported Workspace. If that Workspace report is stale, Changes can open on the wrong Machine until the projection refreshes.
- Page links from an unbound Session now refuse to open when the Workspace has no owning Work. Look for the notice rather than a silent no-op.
- The Brief Workspace facet is hidden when the Session's Workspace is pruned; check that this matches what you expect.

Untried after merge: open a Session that has a checkout on two Machines and confirm Changes picks the Session's Machine; open a page link from an unbound Session and confirm it lands in the owning Work's Review.

## CI repair

The Chat link and clipboard test now inspects the reply's Markdown rows directly and taps the code row's button by type. This removes its dependence on the text exposed by SwiftUI's icon-only label. The focused headless test passed locally on Swift 6.2.3.

The iOS New Work test now waits for the Work and Machine subscriptions to deliver a joined reading before opening the sheet and picker. This replaces its three-second polling loop with the feed's refresh acknowledgment. The test still checks that opening those views sends no messages.

The focused test passed locally on the iOS 26.5 Simulator. The New Work and cached repository picker captures were inspected.
