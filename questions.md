# Open questions — 549eba

Assumptions taken headless; each is reversible.

1. **`fixedSize` by removal, not by sharing.** The brief says sheets "always get … fixedSize(horizontal: false, vertical: true)". The plan removes the `maxHeight: .infinity` frame on iPhone that `fixedSize` existed to undo, so no host carries it. Same pixels; if the literal modifier is wanted, the fallback is the shared host modifier under "Considered, not chosen".
2. **Waiting detail sheet stays bottom-aligned.** It is bottom today only because `NoticeView` bottom-aligns inside its own fill frame. Its Notices mostly come from links in the pushed conversation preview, where the deck's rule would say top. Kept bottom to change nothing but the inset; decide from the `notice-ready-sheet-*` capture.
3. **Pill sits flush under the sheet header divider.** No top gap today, none added. The `notice-sheet-*` capture will show whether it wants `Spacing.sm` of air.
4. **Sheets with no Notice host** (new Work, Machine connection, model switcher) still hide a Notice posted while they are up. Out of scope; see the Notice-window alternative in the plan.
5. **Not run in design:** no Simulator capture was taken. The edge-to-edge "before" is read from code (`WorkPanelsView.swift:148`, `MobileReadyView.swift:101`), not from a PNG; slice 1 produces it.
