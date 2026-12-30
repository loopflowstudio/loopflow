# Settled probes & open assumptions (03042e kickoff)

## Settled by probe
- **Page links start from `window.canvas`, not `LinkFiles.workspace.place`.** The earlier design assumed using `place`, but `WorkReviewView.swift:202` passes `place: .work(owner)` so `.file(...)` links jump to the child Work's Files pane while `WorkReviewTests.swift:658-663` requires sibling `.page(...)` links inside repository Review to stay on `window.canvas` (`.work(repository)`). Starting `pagePlace` from `window.canvas` preserves repository Review and fixes unbound Sessions in one rule.
- **Changes Machine default uses `preferred`, not `requested`.** Passing the Session's Machine as strict `requested` would strand a cross-Machine bound Session (Session on Machine A, Work's only checkout on Machine B) on `"Select a Machine"` with a 1-item dropdown. Separating `preferred: String?` (used only when present in `choices`) from strict `requested: String?` handles multi-Machine Sessions, cross-Machine Sessions, and explicit turn/dropdown requests cleanly.

## Reversible assumptions (headless)
- Brief on a `.session` renders the full `workspaceFacet` (including `WorkspaceActionsView`), placed between `WorkFacet("Session")` and `bindFacet`, rather than a standalone branch-only link, keeping one Workspace presentation across Desktop.
- A Session whose Workspace report is absent/pruned renders no Workspace facet and no placeholder copy on Brief; Files already explains an absent Workspace.
- For an unbound Session in a bound Workspace, show the existing Chat page path button without loading controls or creating a comment queue. Inline choices continue to require a bound Session. Plain terminal paths keep their existing Files behavior.
- After moving owner lookup to WorkWindow, no caller uses the owner returned by boundCheckout. Return only WorkspaceAddress and adjust the palette consumer.
- The first screenshot showed “Laptop” three times. Keep evidence on the Session status line and show it inside the Workspace facet only on multi-Machine Work pages. The standalone Workspace page already has a Machine line.
- Compress treats the unused WorkTreeProjection.machine(for:) as superseded by Place.machineId. A repository search found no callers. Keep the Session’s reported Workspace address on its Machine report so Brief, Files, and Session indexing agree even when a checkout ends.

## CI repair (8311dd5)
- The failing Chat test passed locally on Swift 6.2.3. CI used Swift 6.3.3 and reported an unmatched view search at the test declaration. Scope inspection to the reply's Markdown rows and tap the code row's button by type, since the icon-only label's title can be hidden from the inspector.

## CI repair (62c72af)
- Keep the real paired-reading fixture. Use the feed's refresh acknowledgment to finish setup before measuring traffic from opening New Work and its picker. The same test covers cached and live destinations, reconnect, and a missing paired Machine.
