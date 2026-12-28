---
extends: builtin
---
## In this repository

- **Hard gate for `swift/` UI changes (including behavior/state changes on existing views):** capture and inspect rendered PNGs in `.lf/scratch/screenshots/` across Dark, Light, and Terracotta — `uv run python scripts/loopflow-dev.py screenshots` for shared/Desktop views, `uv run python scripts/test_ios.py --screenshots -only-testing:...` for `LoopflowiOS` (both run headlessly; add fixtures when a changed state isn't covered) — and embed them in `.lf/scratch/qa.page.html`. Never mark QA passed without inspecting rendered PNGs.
- **Visual checklist on every rendered PNG:** verify merged titlebar and pane-edge alignment, zero stock SwiftUI controls outside `Design/` (no accent `.borderlessButton` menus, no `.roundedBorder` bezels, no unpadded/unstyled text buttons), consistent text/control/heading hierarchy, and zero leaked internal IDs or raw filesystem paths.
- For Desktop interaction checks, build an isolated Dev bundle (`.lf/qa/desktop.md`) and exercise disposable Work. Protect real `~/.lf` Work and `~/Applications/Loopflow Dev.app`.
- Exercise real user interactions (including ⌘-click links, second-view Session attach/reopen, and newer client against older server responses when wire shapes change).
- Keep `.lf/qa/<surface>.md` concise: update durable environment recipes only; never append run diaries, bug repros, or assertions that belong in automated tests.
