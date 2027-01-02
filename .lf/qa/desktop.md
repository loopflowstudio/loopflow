Read when the change touches Loopflow Desktop, its terminal, server responses, or screenshot fixtures.

# Desktop QA

## Hermetic offscreen screenshots

```bash
uv run python scripts/loopflow-dev.py screenshots
uv run python scripts/loopflow-dev.py screenshots --catalog
lf page show .lf/scratch/screenshots/catalog/index.html
```

Each case has a one-minute limit, so don't run captures or Desktop suites beside a Simulator or Cargo build: a loaded Mac fails them on time. Nothing is published when any case fails.

The harness renders 2x AppKit PNGs at narrow and wide Mac sizes and a phone-sized viewport with WindowServer and external network denied. The Settings capture opens Appearance, which can render without a configuration server. Use `.lf/scratch/screenshots/manifest.json` to find the current captures and compare them with the plan's Visual Intent across themes.

Use `--skip-build` to reuse the Swift test build. If the full capture exceeds the test time limit, run once per theme with `--themes "$theme" --output ".lf/scratch/screenshots/$theme"` for `Loopflow Dark`, `Loopflow Light` and `Terracotta`. Each directory has its own manifest.

`screenshots --catalog` runs `lf page build --no-retain` on `index.page.html` to record each PNG’s path and SHA-256 hash. Set `LF_BIN` or put an `lf` that supports `--no-retain` on `PATH`. Keep catalog `--output` inside `.lf/scratch/`. To keep captures after landing, embed them in an authored page such as `.lf/scratch/qa.page.html`.

Open the catalog in Desktop **Companion → Review**, Mobile **Review**, or a browser with `lf page show`. Click a capture to zoom it (use **1:1** for full pixels and `←`/`→` to step through the catalog), or press `M` to mark it. Compare healthy Work windows with ones showing two Machines low on disk, at both sizes with the sidebar expanded and collapsed. The catalog captures Compact and Comfortable automatically and includes component specimens and a contact sheet of all bundled themes.

Set `LOOPFLOW_SNAPSHOT_DENSITY=comfortable` and choose a separate output directory to compare with the default Compact captures. The manifest records the density. The split TUI capture shows the focused and unfocused frames around empty terminal viewports. The native Ghostty checks exercise terminal content and input.

For an uncovered state, write a throwaway test in `swift/LoopflowTests/`, run it with `scripts/test_desktop.sh --filter <suite>`, then delete it. For synthetic Work navigation, mount `WorkWindowSnapshotFixture`’s page and deck in an unseen window as in `OffscreenSnapshotHarnessTests.renderMounted`. Use `host.pressAX` to drive controls. After a write, wait for the next button to be enabled before pressing it. `waitForAX` only checks that it exists.

For real Runs, `WorkCLIFixture` plus `LocalServerFixture` and `LiveWorkTransport` put a real `lf` behind `WorkStore`. Command-only Flows (`.lf/qa/runs-and-checkpoints.md`) make checkpoints and failures with no provider.

To render a view against a private server (for example, a populated Settings scope or Telemetry), pass its Home and `lf` as `QA_HOME`/`QA_BIN` and `setenv` them to `LF_HOME`/`LF_BIN` inside the throwaway test: `test_network.py` strips every `LF_*`, so the test otherwise reaches the installed `lf` and the live server.

## Native journeys

`uv run python scripts/desktop_performance.py terminal-feedback --mounted --output /tmp/lf-terminal-feedback` runs the contained Ghostty input, copy and find diagnostics. Use a fresh output directory and read `terminal-feedback.json` and `native.log` there.

On a display host, run `uv run python scripts/benchmarks/desktop_latency.py --db /tmp/task-snapshot/loopflow.db --native` with an isolated snapshot. Omit `--native` for the headless server-only benchmark, which does not measure native responsiveness.

## Isolated app bundle

For QA against a private server, build a debug bundle in the same disposable
runtime root. Use a fresh bundle identifier for isolated preferences and send
deep links explicitly, so the default `loopflow://` handler stays intact.

```bash
swift build --package-path swift --product LoopflowMac
QA_APP="$QA_ROOT/Loopflow QA.app"
uv run python - "$QA_APP" <<'PY'
import plistlib
import sys
from pathlib import Path
from uuid import uuid4

sys.path.insert(0, "scripts")
from app_bundle import install_app_executable
from bundle_version import read_build_revision, read_release_version, stamp_bundle_version

contents = Path(sys.argv[1]) / "Contents"
contents.mkdir(parents=True)
info = plistlib.loads(Path("swift/LoopflowMac/Info.plist").read_bytes())
info.update(CFBundleIdentifier=f"com.loopflow.mac.qa.{uuid4().hex}",
            CFBundleExecutable="Loopflow QA", SUEnableAutomaticChecks=False,
            SUAutomaticallyUpdate=False)
info.pop("CFBundleURLTypes", None)
plist = contents / "Info.plist"
plist.write_bytes(plistlib.dumps(info))
stamp_bundle_version(plist, read_release_version(Path.cwd()), read_build_revision(Path.cwd()))
install_app_executable(Path("swift/.build/debug").absolute(), plist, contents)
PY
codesign --force --deep --sign - "$QA_APP"
open -n -F --env "LF_HOME=$QA_STORE" --env "LF_BIN=$QA_BIN" -a "$QA_APP"
open -a "$QA_APP" --url "$QA_WORK_LINK"
```

Set `QA_ROOT` to the disposable runtime directory, `QA_STORE` to the private
server's `LF_HOME`, and `QA_BIN` to its absolute `lf` path. If the private
server also uses a disposable `HOME`, pass the same value with `open --env`.
Keyboard automation requires an unlocked GUI session with Accessibility
access. On a locked Mac, use explicit deep links and verify transport through
the served protocol.

## Loopflow Dev on the live Machine

`run` and `install` in `scripts/loopflow-dev.py` have no isolated mode: they build with `swift build` and replace `~/Applications/Loopflow Dev.app` (bundle ID `com.loopflow.mac.dev`), quitting a running Dev app first. `build` only compiles.

```bash
uv run python scripts/loopflow-dev.py build     # compile only
uv run python scripts/loopflow-dev.py run       # replaces and launches ~/Applications/Loopflow Dev.app
```

- Before `run`, check nobody is using Loopflow Dev and that the installed `lf` is at or past the branch's store frontier. A branch with a new migration would otherwise migrate the live `~/.lf` store from the Dev app.
- Confirm the bundle's stamped revision matches `HEAD` before launching.
- For destructive or branch-server tests, pair the app with a disposable `LF_HOME` (`.lf/qa/server.md`) and a disposable repo clone. Never run destructive QA against real `~/.lf` Work.
- When the Dev app can't be launched safely, drive the wire Desktop speaks instead (`.lf/qa/served-launches.md`, "Speaking the served protocol directly").
- Never launch the bare app executable under `nohup`; use `open -n` so macOS activates the window properly.
- Stop only PIDs started for the QA session before removing the runtime root.

For a private capture, assemble the debug executable and SwiftPM resources in a
temporary app with `scripts/app_bundle.py`'s `install_app_executable`. Give its
Info.plist a separate bundle identifier and ad-hoc sign it. The app's live
capture mode renders its window from the private server without Screen Recording
permission and exits after writing the PNG:

```bash
open -n -g -a "$QA_APP" -u "$QA_WORK_URL" \
  --env "LF_HOME=$QA_HOME" --env "LF_BIN=$QA_BIN" \
  --env LOOPFLOW_UI_TEST_MODE=live \
  --env "LOOPFLOW_UI_TEST_SNAPSHOT_PATH=$QA_PNG" \
  --env LOOPFLOW_UI_TEST_DELAY=4
```
