# Open questions — scoped left pane and windows (f1349a)

Assumptions taken headless; each is reversible.

1. **One PR or two.** Planned as one branch with a cut line after "scope in one
   window". Assumed: ship both unless the store split pushes the diff past
   ~1,500 lines, then stack windows as a second Task.
2. **Out-of-scope navigation widens or switches windows.** Assumed the invariant
   "selected Work is always inside the window's scope", resolved by: this
   window, else narrowest containing open window, else widen this one. The
   alternative is a pinned scope that never changes and always spawns or
   switches windows.
3. **Header Waiting count stays app-wide** while sidebar chips count the scope.
   A repo-per-window setup might want the header count scoped too.
4. **Monogram.** Assumed a neutral one-letter tile on Repository scope only,
   following the brief's example. Earlier direction rejected a monogram *rail*
   ("NO Pattern C monogram rail"); judge the tile in screenshots and drop it if
   it reads as badge clutter.
5. **What counts as a Wave.** Assumed any non-repository Work with a
   `short_name`, including nested Areas (`platform/sync`) and Org Areas above
   repositories.
6. **`⌘N`.** Assumed free for New Window (no current binding found in
   `DesktopShortcutStore`).
7. **Legacy preference keys** (`selection`, `collapsedWork`) are deleted; a
   Desktop that last ran before `visits`/`expandedWork` existed starts at
   Portfolio with seeded expansion.
8. **Composer drafts are per window.** A draft typed for one Work in window A
   does not appear for the same Work in window B.

Unverified until built: `ScopeHeader` width beside long repository names at
Compact (244 pt sidebar); whether the back link fits the title strip beside the
toggle when traffic-light clearance is 69 pt (about 135 pt remain).
