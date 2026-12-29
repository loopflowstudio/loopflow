# Open questions — 9aaf72

1. **Scope grew from 3 sites to 14.** The brief asks for ternaries and three sites. The plan also adds `stageUnfocused`, `surfaceMuted`, `surfaceElement` to the rule (the brief's own RowChrome site paints only `stageUnfocused`, so the list had to grow anyway) and fixes the nine direct sites that exposes. Assumed yes because every rewrite is one line and paint-identical. To stay at the brief: keep `surfaceMuted` and `surfaceElement` out of the pattern; that leaves five sites (the three, `ChatComposerInputMac.swift:171`, `Chip.swift:33`).

2. **Five Mobile files on the `desktop` flow.** They are leaf banners (text and a Retry button) with no ground reader beneath, so the plan relies on the `ios` suite compiling them and takes no Simulator captures. If that is not enough, split those five lines into a `mobile` Task with the `.listRowBackground` follow-up.

3. **Is `ChatComposerView.swift:73` needed on Desktop at all?** `Pane` already paints and publishes `stage` when focused, so the stage section paints `stage` over `stage`, and it snaps while the pane's fill animates. It looks like it exists for Mobile, where the container is not a `Pane`. The plan keeps the paint and only publishes it. Deleting the Desktop branch needs a look at focus-change screenshots.

4. **Published ground under a selected raised row.** `RowChrome` layers translucent `selectionFill` over `stageUnfocused`; the plan publishes `stageUnfocused`, not the composite. Same approximation as every other selected row. Nothing reads ground inside a row today.
