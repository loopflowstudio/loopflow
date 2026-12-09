---
extends: builtin
---
## In this repository

- **Hard gate for `swift/` UI changes:** run `uv run python scripts/loopflow-dev.py screenshots`, open and inspect the rendered PNGs in `.lf/scratch/screenshots/manifest.json` directly against the plan's Visual Intent across Dark, Light, and Terracotta (adding fixtures when a changed surface or state isn't covered). For `LoopflowiOS` changes, also capture and inspect Simulator PNGs per `.lf/qa/iphone-simulator.md`. Never mark QA passed from reading a diff alone; if rendered PNGs were not inspected, QA is incomplete.
- **Visual checklist on every rendered PNG:** verify merged titlebar and pane-edge alignment, zero stock SwiftUI controls outside `Design/` (no accent `.borderlessButton` menus, no `.roundedBorder` bezels, no unpadded/unstyled text buttons), consistent text/control/heading hierarchy, and zero leaked internal IDs or raw filesystem paths.
- For Desktop interaction checks, build an isolated Dev bundle (`.lf/qa/desktop.md`) and exercise disposable Work. Protect real `~/.lf` Work and `~/Applications/Loopflow Dev.app`.
- Exercise real user interactions (including ⌘-click links, second-view Session attach/reopen, and newer client against older server responses when wire shapes change).
- Keep `.lf/qa/<surface>.md` concise: update durable environment recipes only; never append run diaries, bug repros, or assertions that belong in automated tests.
