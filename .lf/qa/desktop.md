# Desktop QA

## Hermetic offscreen screenshots

Capture 2x PNGs of production `LoopflowMac` views and shared `Loopflow` components offscreen with WindowServer and external network denied — without touching `~/.lf`, the live Machine, `~/Applications/Loopflow Dev.app`, or iOS Simulator:

```bash
uv run python scripts/loopflow-dev.py screenshots
# Writes 18 2x PNGs + manifest.json under .lf/scratch/screenshots/
# (desktop-navigator, desktop-chat, mobile-chat, mobile-task-rows
#  × Loopflow Dark, Loopflow Light, Terracotta)
```

- Pass `--themes "Loopflow Dark,Terracotta"` to override the bundled theme list (`swift/Loopflow/Themes/Catalogue/`), `--output <dir>` to change the destination, or `--skip-build` to reuse the existing Swift test build.
- Every entry in `manifest.json` names the `surface`, `group`, rendered `view`, `host` (`appkit`), `theme`, and pixel size. Inspect the PNGs against `plan.md`'s Visual Intent and `DESIGN.md` (including the chrome budget and neutral idle states across all rendered themes).
- For Wave-surface fixture captures, run `uv run python scripts/generate_screenshots.py` directly.

## Loopflow Dev on the live Machine

`run` and `install` in `scripts/loopflow-dev.py` have no isolated mode: they build with `swift build` and replace `~/Applications/Loopflow Dev.app` (bundle ID `com.loopflow.mac.dev`), quitting a running Dev app first. `build` only compiles.

```bash
uv run python scripts/loopflow-dev.py build     # compile only
uv run python scripts/loopflow-dev.py run       # replaces and launches ~/Applications/Loopflow Dev.app
LF_DESKTOP=com.loopflow.mac.dev lf desktop state --json
```

- Before `run`, check nobody is using Loopflow Dev and that the installed `lf` is at or past the branch's store frontier. A branch with a new migration would otherwise migrate the live `~/.lf` store from the Dev app.
- Confirm the bundle's stamped revision matches `HEAD` before launching.
- For destructive or branch-server tests, pair the app with a disposable `LF_HOME` (`.lf/qa/server.md`) and a disposable repo clone. Never run destructive QA against real `~/.lf` Work.
- When the Dev app can't be launched safely, drive the wire Desktop speaks instead (`.lf/qa/served-launches.md`, "Speaking the served protocol directly").
- Never launch the bare app executable under `nohup`; use `open -n` so macOS activates the window properly.
- Stop only PIDs started for the QA session before removing the runtime root.
