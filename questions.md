# Open questions — 549eba

Assumptions taken headless; each is reversible.

1. **`fixedSize` by removal, not by sharing.** The brief says sheets "always get … `fixedSize(horizontal: false, vertical: true)`". The plan removes the Desktop `maxHeight: .infinity` frame from shared `NoticeView.body` (moving it into macOS `NoticePresentation`), so no iPhone host carries `fixedSize` or side padding. Same pixels, and bare `NoticeView(center:)` can no longer regress.
2. **Waiting detail sheet stays bottom-aligned.** It is bottom today only because `NoticeView` bottom-aligned inside its own fill frame. Kept explicitly `.overlay(alignment: .bottom)` so only the inset and sizing change; confirm from the `notice-ready-sheet-*` captures.
3. **Top-anchored Notices stay flush under their header** (panel sheets under the divider, panels under the 44 pt header). No air added, so deck pixels stay at 0 drift. Concept review found the cause is bottom-only padding in `NoticeView.inline`; if the `notice-sheet-*` captures read wrong, the air goes there, not in a host (plan `## Deferred findings` d1).
4. **Waiting detail sheet capture via `detailSheet(_:)`.** `MobileReadyView.selected` is private `@State` (and `AGENTS.md` forbids test-only production parameters), so the `.sheet(item: $selected)` body is extracted into internal `func detailSheet(_ entry: Entry) -> some View` beside `detail(_:)` and presented through a real `.sheet(isPresented: .constant(true))` in `WorkActionsTests`.
5. **Sheets with no Notice host** (New Work, Machine connection, model switcher) still hide a Notice posted while up. Out of scope for this Task. None of the three posts to `feed.notices` while up, so there is no real case yet; revisit with a pass-through `UIWindow` Notice host when one appears.
