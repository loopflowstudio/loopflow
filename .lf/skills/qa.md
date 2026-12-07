---
extends: builtin
---
## In this repository

- For changes to `swift/` UI, run `uv run python scripts/loopflow-dev.py screenshots`.
  Inspect the PNGs listed in `.lf/scratch/screenshots/manifest.json` against the
  plan's Visual Intent across the rendered themes. Verify affected `Loopflow` and `LoopflowMac`
  views offscreen, adding fixtures where needed. For affected `LoopflowiOS` screens,
  use `.lf/qa/iphone-simulator.md` and save Simulator PNGs alongside the offscreen
  captures. Record which host rendered each view and put any unresolved Visual
  Intent misses under `## Review targets` in `.lf/scratch/plan.md`.
- For Desktop interaction checks, build an isolated Dev bundle (`.lf/qa/desktop.md`) and exercise disposable Work. Protect real `~/.lf` Work and `~/Applications/Loopflow Dev.app`.
- Exercise real user interactions (including ⌘-click links, second-view Session attach/reopen, and newer client against older server responses when wire shapes change).
- Keep `.lf/qa/<surface>.md` concise: update durable environment recipes only; never append run diaries, bug repros, or assertions that belong in automated tests.
