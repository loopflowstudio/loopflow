# Step 5D timing evidence at #2185

**The original responsiveness targets remain unverified for the shipped UI.** The historical release run cleared #2164’s relaxed draw ceilings. Every budgeted local draw took longer at p95 than the corresponding original time target. Only the synchronous Open and Close state changes cleared 16 ms. A state change, an AppKit draw, a server receipt and a presented frame are separate observations.

## Evidence and scope

- Original targets come from `lf work show fb32aa --json`. The initial six draw limits are in `40e579a944`. The full set immediately before relaxation is in `faf0b39d68^`. Use the merged #2164 limits below, since the intermediate commit temporarily allowed 14,000 ms for cached tree and 5,000 ms for page switch. The Step 5D concept review accepted SwiftUI baseline headroom in comment 61db58bc. #2164 (`8873097f75`) added `atlas_desktop` and `atlas_server` in `scripts/performance-budgets.json`. At `4b3d2384a5` the same values appear under `desktop_native` and `desktop_server`.
- Historical aggregates come from Step 5D Run `run_1a3763e07be1d58abd62e949faa12f50`, ship-review step 90, retained measurement rows 301–358 and the Step 5D review summary for local Open/Close receipts and lock waits. The report identifies lf 0.16.1+f3da5ab2b, wire 28, Swift release, 775 cached Works (774 source plus fixture), one live Machine, five trials per route. The second route added 50 ms RTT over a socket relay. This does not establish a mini-heart run, a particular backlog size, or real Tailscale behavior. All times below are milliseconds. With five samples the nearest-rank p95 equals the maximum. The harness recommends 20 trials near a threshold.
- The README’s 31 quiet spawns in 35 s describe the budget rationale. The recovered five-trial report shows zero. Keep those observations separate.

## Optimistic actions and receipts

Each pair is local p95 / simulated 50 ms RTT p95. The brief targeted local UI echo under 16 ms and asked for acknowledgement timings on both routes. It specified no acknowledgement ceiling. #2164 kept a 16 ms action ceiling only for Open and Close.

| Action | Synchronous state change | Through AppKit draw | #2164 draw limit | Server receipt |
|---|---:|---:|---:|---:|
| Open | 0.28 / 0.15 | 552.74 / 110.69 | 700 | 15.99 / 68.12 |
| Close | 0.18 / 0.11 | 333.39 / 175.45 | 1,500 | 14.65 / 66.98 |
| Steer | Unavailable | 165.94 / 78.45 | 1,400 | 167.42 / 111.72 |
| Checkpoint answer | Unavailable | 24.69 / 101.02 | 700 | 422.35 / 585.14 |

Open and Close receipts came from separate direct server requests. Their action timers stopped after the optimistic state and navigation check. Steer and Checkpoint timed submission through the Sending draw and separately through the receipt. Do not add or subtract these percentiles to estimate paint or network cost.

## AppKit layout and draw

| Journey | Original goal | #2164 draw limit | Local p95 | +50 ms p95 |
|---|---|---:|---:|---:|
| Cached tree | Cold first paint <100 | 2,500 | 540.30 | 648.17 |
| All Work → Work Page, unloaded | <16 | 1,500 | 480.45 | 124.83 |
| Work Page → All Work | — | None | 285.48 | 170.15 |
| Switch with six streaming PTYs | <16 | 1,500 | 216.03 | 225.72 |
| Scroll one viewport | Frame <16.7 | 900 | 96.54 | 51.12 |
| Edit focused filter | Frame <16.7 | 550 | 30.44 | 124.29 |
| Chat → TUI, waiting | <16 | 450 | 25.24 | 48.05 |
| TUI → Chat, waiting | <16 | 300 | 26.89 | 26.97 |
| Chat → TUI, loaded | <16 | None | 44.32 | 67.70 |
| TUI → Chat, loaded | <16 | None | 167.45 | 248.52 |

**Unavailable on both routes** — process launch to presented tree, presented UI echo, continuous frame cadence and dropped frames. First-tree and scroll WindowServer captures had 0/5 observations per route. Even a successful capture would include capture overhead. The cache timer started at snapshot load. Scroll and filter measured one action through layout and draw. The measured steady-geometry toggles had zero PTY resizes on both routes. The historical helper required zero transport discovery calls through cached draw.

## Server

The Step 5D brief required no idle or lock regressions. The existing server_idle fixture kept 1% quiet / 5% writes CPU limits. #2164 allowed one quiet store open there, up from zero. The initial real-store budget (`76dc7e99dc`) allowed 4% / 30% CPU and zero spawns. The merged real-store limits were 12% / 35% CPU, 45 / 0 spawns, two opens and 28 threads per phase. The historical report measured 0.34% quiet for 35 s and 13.46% writes for 10 s, with 19 / 16 threads, zero spawns and zero opens. Write CPU exceeds the 5% reference on a different workload. Six synthetic Session-row writers at 4 Hz each yielded 231 SQLite lock acquisitions, 0.03 ms median, 5.27 ms p95, 210.09 ms maximum, zero timeouts and zero slow-write warnings. Six full concurrent Runs remain unverified.

## Coverage at #2185, protocol 35

**No current native coverage from this harness.** #2173 renamed AtlasLatencyMeasurement to DesktopLatencyMeasurement. #2177 (`c777cc5592`) deleted `swift/LoopflowTests/DesktopLatencyMeasurement.swift`. At #2185 `scripts/benchmarks/desktop_latency.py:616–636` still selects that test and reads its result.json. No Swift source supplies the test or reads LF_DESKTOP_MEASUREMENT. Later, #2183 (`3a6da9cfbe`) removed the separate workspace journey driver, fixture preparation and reporting in `scripts/desktop_performance.py` and the stand-in provider. It retained the Desktop latency runner and adjusted its subscription envelope. The Python test at `python/tests/test_desktop_latency.py:96–153` supplies a fake result. The server-only path at lines 496–535 of the benchmark targets work.show, machine.state and work.attend directly. A server result provides no native timings.

| Historical operation | Shipped path to exercise again |
|---|---|
| AtlasView mount and store.show | LoopflowApp.swift:116 mounts WorkWindowView. Navigate from WorkSidebarView through WorkStore.navigate with six streaming panes and WorkCanvasHost mounted. |
| Open and Close | Attend and Unattend through WorkOutlinerView.swift:220–227 and WorkActions.swift:37–40 (⌘W). |
| Edit the ⌘K-focused Outliner filter | ⌘K now opens the command palette in WorkActions.swift:17 and WorkWindowView.swift:30. Measure palette queries and Outliner scrolling independently. |
| One composer for Steer and Checkpoint | WorkSessionComposerView.swift:125,279 submits Steer. WorkCheckpointDock.swift:37 calls answerCheckpoint. |
| Session pane toggle | WorkSessionDeckView.swift:274,864–866 hosts the canvas and ⌘⇧G. Repeat waiting and loaded transitions with stable geometry and count PTY resizes. |

Source checks used the pinned revisions and historical aggregate receipts only. No new display trial was run. A restored benchmark needs to verify the mounted controls and label missing observations explicitly before making a protocol-35 responsiveness claim.
