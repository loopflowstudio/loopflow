# Desktop performance

```sh
# Read timing records from ordinary launches.
uv run python scripts/benchmarks/desktop-performance/timings.py
uv run python scripts/benchmarks/desktop-performance/timings.py --json
uv run python scripts/benchmarks/desktop-performance/timings.py --html /tmp/loopflow-performance.html
open /tmp/loopflow-performance.html

# Observe the running app without sending input.
uv run python scripts/benchmarks/desktop-performance/record_live.py record --seconds 60
uv run python scripts/benchmarks/desktop-performance/record_live.py record --seconds 60 --process "Loopflow Dev"
uv run python scripts/benchmarks/desktop-performance/record_live.py summarize /tmp/loopflow-live-recording

# Measure a snapshot locally and at 50 ms RTT. Omit --native on a headless host.
uv run python scripts/benchmarks/desktop_latency.py --db /tmp/task-snapshot/loopflow.db --runs 5 --rtt-ms 50 --native
```

Keep recordings, snapshots and reports outside the checkout. Snapshots contain
private history and credentials. Use disposable Homes and matching source,
fixtures, populations and build modes for comparisons. A successful command is
not evidence of a speedup; incomplete attempts and failures remain in reports.

## Ordinary-use observations

The app retains bounded launch/read journals under
`<Home>/desktop-cache/timings/`. `timings.py` reads those journals without
launching the app. Records contain durations, command names and app versions,
not arguments, prompts or output.

Desktop and phone use the shared `Interaction` record: input → acknowledged →
usable → outcome. Desktop writes daily files under
`<Home>/desktop-cache/timings/interactions/`; phone uses its application-support
`performance/interactions/`. Writes run on a utility queue, capped at 16 MiB per
UTC day and fourteen daily files. Records contain build revision, launch identity,
thermal state and cached live Session count where available. No new CPU sampler
runs on the interaction path. Export journals before retention expires for trends.

```sh
uv run python scripts/benchmarks/desktop-performance/timings.py --html /tmp/loopflow-performance.html
```

The HTML starts with one bar chart per workflow and one bar per repository, showing
median input-to-usable time on a labeled scale per workflow, shared across repositories and builds. Build and capture sources remain
separate. Expand the details below the charts for acknowledgment/usable medians,
P95, individual attempts, outcomes and unmeasured workflows. P95 needs twenty completed samples. Failures,
superseded, cancelled, unmeasured and unfinished attempts remain counts. Unknown
revisions stay per-launch. App-state and commit callbacks cannot supply frame
latencies. Desktop uses ScreenCaptureKit to acquire its visible window; phone uses
ReplayKit's next composited video frame after readiness. Desktop capture supplies
a **visual-observation upper bound**, including native acquisition cost; phone
uses the frame's host-clock timestamp. Neither claims the first compositor
presentation timestamp. The table keeps these observations separate from
presentation-callback observations.
Endpoint validation receipts may live in `<Home>/desktop-cache/timings/interaction-validations.ndjson`:
`{"observation":"UUID","verdict":"rejected","reason":"why the endpoint is invalid"}`.
Rejected attempts retain their original outcome and reason in the report and stay
outside latency statistics. Acceptance never promotes an unavailable frame, dirty
build or unfinished attempt. Slow observations are not rejected for being slow.

Images are discarded immediately and never written to the journal. A Task metadata
pane or a read-only Session is not conversation input readiness. Superseding an
interaction prevents its pending capture from completing the replacement.

App launch records process creation → restored conversation input. The initial
journal row survives a launch that never shows a window; the first visible
restored window supplies acknowledgment and repository identity, and only its
focused input-capable terminal supplies usability. This excludes OS time before
process creation and is labeled **App process start → typing**, not launch-request
latency. Sidebar rows alone cannot finish it.

Task selection and Session return follow the exact prepared Session, including
already-focused retained terminals. New independent conversations follow their
new shell tab to its recorded, available Session. Refresh measures the original
Refresh click through reattachment to focused usable input. File selection ends
when the selected text snapshot is mounted, visible and editable. It does not
wait for a second click to focus the editor. Read-only patches do not qualify.

Send → response observed is currently instrumented for native Codex. A bounded
provider preview identifies the response, then visible terminal text is checked
at most ten times per second. Native clients use the existing watched transcript
reading; its publication can follow the full message. Streaming clients can
publish once after the first response word. Sources remain identified as
`codex_transcript` and `codex`. A new provider turn and
response text absent before submission are required before acquiring a frame.
This is an observed-response upper bound, including receipt delivery, polling and
capture; it is not the precise first compositor frame or bare model TTFT. Prompt
echoes, old-turn previews, tool output and spinners cannot qualify. Preview and
screen text stay in memory and are never added to performance records. Other
providers remain unmeasured until they supply the same response observation.

Start → typing begins at the Start button's original event (both New Task and an
existing Task), follows creation/preparation to the correct Session, and waits for
the focused terminal to accept input and acquire a frame. Complete → row gone
requires both a successful completion command and an observed removal of that
Task's row, in either arrival order. Neither server return nor a filter change by
itself finishes the journey. Failed commands remain failed attempts. Native context
menu actions can arrive without an AppKit event; these stay unmeasured. Use the
visible Complete button in Task & workflow for a timestamped completion trial.

The report shows stall counts at 50/100/250 ms and the longest busy turn across
the retained journal window. Each workflow also counts stalls overlapping its
measured attempts, matched by launch/build and original-input-to-outcome time.
Missing timestamps leave attribution unavailable. These are busy-turn counts,
not a scroll frame-drop measurement.

Server creation traces contain `task_creation` and timed `creation_step` spans:
repository resolution, lock, store open, receipt check, admission, held
conversation start and the answer's reads. The conversation logs
`conversation_setup` spans (`step=checkout|graph`); what follows them in a
sample is the provider starting. Both keep the creation request ID and elapsed
time in `<Machine>/logs/lf.log` under the `loopflow::start_timing` tracing
target, with no request text, title or provider output.
New Task creation uses the interaction observation ID as its creation request
ID, so `timings.py` nests the server and setup steps under their Start → typing
sample (`machine_steps` in `--json`, medians under the sample in text). A remote
Machine's steps stay in that Machine's log. Start records the Machine kind
(`local` or `remote`) and the report splits Start → typing by it.

Each record carries the selected repository (Desktop path or phone repository ID)
so Loopflow, Manabot and Kata stay separate. Session counts describe the cached
repository reading, not a sampled Machine-wide concurrency estimate.

On Desktop, **Help → Enable Visual Timing…** requests macOS screen-capture access.
Without an existing grant, a visible window, or a complete capture, the attempt
stays unmeasured. The app never requests access from an ordinary interaction.
Programmatic changes have no synthetic input and do not trigger capture.
On phone, **Machine → Start visual timing** starts an explicit ReplayKit capture
session with camera and microphone disabled. Stop it from the same menu; entering
the background also stops it. Only video timestamps are consumed. Stale frames,
failed capture and disabled sessions stay unmeasured; no screen content is saved.
Terminal readiness prepares a terminal draw before observing the next screen frame.

Phone's UIKit application entry point scopes the original UIEvent through native
dispatch. Explicit filter/navigation handoffs retain it across later model Tasks;
scene activation still reaches SwiftUI's scene-phase environment.

Desktop actions capture the AppKit event timestamp before asynchronous work, so
queued main-thread time is included. Programmatic work has no synthetic input.
Kernel process start is a launch diagnostic, not the launch-request timestamp.
Agent clicks provide stimulus; the app journal must supply the measurement.
The earlier three-repository pilot includes accessibility/screenshot observer cost
and cannot establish a reactivity baseline. The independent
[agent-input recorder](agent-input.md) retains its diagnostic receipts; its wall
intervals do not enter the headline table.

Work receipts count attributed CLI reads, served reads/writes and projections, with SQL
statement/row totals from one-off reads/writes and subscription setup/pulls. SQL scopes
follow inherited workers and reused server connections. Each evaluation has an ID,
so an interaction counts shared production once. No SQL text or row values leave
the server. Ordinary CLI invocations keep request tracing off.

`sqlComplete` is false while a requested receipt is pending or unavailable; its
SQL totals stay null. These attempts cannot supply a complete work-count gate.
Counters freeze at the terminal observation. Server protocol 6 carries receipts;
protocol 5 still serves the app, with SQL attribution marked unavailable.

App bundles stamp their source revision on Desktop, phone and development builds.
Dirty or unknown sources remain per-launch and cannot prove a before/after change.

The existing DesktopVitals run-loop observer records busy main-thread turns of at
least 50 ms through the same daily journal. Its existing hang watchdog still logs
long hangs; there is no second watchdog thread. Busy-turn durations do not measure
scroll/streaming frame drops. The report retains raw stall receipts.

Internal launch/read/frame timings stay under diagnostics, grouped by build
revision. Slow frame wait/apply samples include only readings selected at 100 ms
combined latency. Their distribution excludes fast readings. No load correction
or controlled-comparison claim follows from ordinary-use observations. The
installed app needs this build to produce the new journal; it cannot reconstruct
historical measurements.

`record_live.py` collects signposts, process RSS/CPU samples and, when available,
Instruments hitch/hang traces. `--no-xctrace` keeps signposts and resource samples
without Instruments. `--template 'Time Profiler'` selects another Instruments
view. Missing trace tables are unmeasured, not zero. p95 requires twenty samples.
Navigation signposts end after the view observes a change; they do not prove
completed layout or on-screen presentation. CPU samples cover the app process,
not its children.

## Desktop real-DB latency benchmark

On macOS, pass `--native` on a display host to measure the mounted
`WorkWindowView`. Omit it for a headless server baseline. The report then
marks native responsiveness as unmeasured.

```sh
LOOPFLOW_TEST_LF=$PWD/target/release/lf \
uv run python scripts/benchmarks/desktop_latency.py \
  --db /tmp/task-snapshot/loopflow.db --runs 5 --rtt-ms 50 --native \
  --report /tmp/desktop-measure.html
```

SQLite's online backup API reads the source store and sibling `history.db`
when present. The selected `lf` (`LOOPFLOW_TEST_LF`, then `target/release/lf`
or `target/debug/lf`) migrates and serves only the disposable copy. A sandbox
restricts writes and socket connections. With `--native`, the driver checks
wire compatibility against `tests/fixtures/dto/server_schema.json`, builds
the release Swift tests and runs `DesktopLatencyMeasurement` under
`scripts/desktop-performance.sb`. The helper never captures the screen.

The report omits titles, prompts, credentials and raw database rows.
Stdout and HTML identify the checkout HEAD, `lf --version`, binary SHA-256,
wire revision, macOS and Swift versions, UTC time, trial count and RTT.
The command uses `$DB`, `$PEER_DB` and `$REPORT` in place of private paths.
Each measured row names its source, either the copied store or a synthetic
fixture. The driver adds a disposable Work for navigation and attendance.

- **UI echo** measures synchronous optimistic state changes for Attend,
  Unattend, Steer and Checkpoint answers.
- **Drawn frames** measures through AppKit layout and drawing. Cached tree
  timing starts at cache decode in a running process.
- **Server & SQLite phases** shows first readings, request times, write-lock
  waits and one CPU sample per phase. The quiet phase covers a fallback
  read period. During writes, six connections update Session rows at 4 Hz
  each. Lock wait ends when `BEGIN IMMEDIATE` succeeds.
- **Receipts & counts** separates Steer and Checkpoint replies from UI
  echo and reports redundant PTY resizes.
- **Unavailable observations** gives a reason for each missing observation,
  including frame presentation and dropped frames.

Compare runs with matching builds, store populations and RTT settings.
A missing budgeted server phase or fewer than `--runs` samples for any
required native metric on a route fails the run by name. The report still
records the available samples and error counts.

| Flag | Default | Purpose |
|---|---|---|
| `--db <path>` | `~/.lf/loopflow.db` | Source SQLite store copied read-only into a disposable `LF_HOME` |
| `--peer-db <path>` | none | Optional second store copied and launched as an isolated peer Machine in the same fleet |
| `--rtt-ms <ms>` | `0` | Simulated round-trip delay added by an in-process local Unix-socket byte relay (loopback only, no network listener) |
| `--runs <n>` | `5` | Measured iterations per metric per route (use at least `5` for alternating comparisons) |
| `--min-works <n>` | none | Pads smaller copied stores up to `<n>` synthetic active Works inside the disposable copy |
| `--native` | off | Build and run the sandboxed `WorkWindowView` native measurement (`DesktopLatencyMeasurement`) on a display host |
| `--report <path>` | `.lf/scratch/measure.html` | Comparison HTML file to write or append |

The `desktop_server` and `desktop_native` sections of
`scripts/performance-budgets.json` set the `#2164` release ceilings.
Timing verdicts compare p95 with those ceilings and the original `fb32aa`
targets, using `server_idle` for CPU targets. A target miss alone leaves
the exit code unchanged. Ceiling violations, errors, redundant resizes
and steady-state lock warnings fail the run. Attend and Unattend retain
the `open_echo_*` and `close_echo_*` budget keys.

The sidebar test switches between two attended Works with six local PTYs
streaming in a second window. Each PTY must advance across the switch.
The Session test presses Chat and TUI in the mounted pane header, once with
a waiting transcript and once with 80 items. It measures a synthetic local
Session independent of the server route. Switching to Chat releases the
terminal viewer and returning to TUI mounts a fresh surface at the same
frame geometry.
`toggle_pty_resizes` requires an initial size on each new surface and sums
the extra calls (`surfaceResizeCount - 1`) across both returns to TUI.
Wire 28 retained the surface, so its `toggle_pty_resizes` and
`chat_to_tui_draw` results are not comparable. The report marks resize
delivery to a real attached Session as unavailable.

| Workload | Release budget | Structural guard |
|---|---|---|
| Cached tree decode → first draw | `desktop_native` ceiling | 0 transport calls before first paint |
| Sidebar jump / Work switch (6 streaming PTYs) | `desktop_native` ceiling | 1 `machines.state` subscription total |
| Optimistic write echo (Attend / Unattend `⌘W`, Steer, Checkpoint) | `< 16 ms` p95 UI echo (`open_echo_action` / `close_echo_action` ceilings; target column for all four) | Local and `--rtt-ms` server ack tracked separately |
| All Work Outliner scroll, filter & `⌘K` palette query | `desktop_native` ceiling (`outliner_scroll_draw`, `outliner_filter_draw`; target column for `palette_query_draw`) | 0 `lf` spawns across core clicks |
| Session `TUI ↔ Chat` header toggle | `desktop_native` ceiling | 0 redundant PTY resize calls at steady geometry; Chat holds no terminal viewer |
| Background `lf` server CPU & concurrent writers | `desktop_server` ceilings (`server_idle` stays `<= 1%` / `<= 5%`) | 0 steady-state `slow_write_warnings`, 0 lock timeouts under 6 writers |

Lock holds logged before the server is ready (a one-time migration of a
pre-migration copy) are reported as `startup_slow_write_warnings` and do not
fail the run.

### Structural CI invariants

These deterministic, headless tests enforce the same hot-path invariants in CI
without wall-clock thresholds:

```sh
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib query_plans:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib read_stream:: < /dev/null
swift test --package-path swift --filter "WorkStoreTests|LiveWorkTransportTests|WorkDesktopTests|SessionChatViewTests|sixWorkPanesUseOneFleetSubscription|chatToggleDoesNotResizeSurface"
```

- `query_plans::`: 0 growing SQLite scans and 0 empty writes across
  `planning_tree`, `work_detail`, Machine Session candidates, `machine_facts`,
  `set_work_attended`, `checkpoint_reply` and `save_session_steer` (unanalyzed and
  with measured `sqlite_stat1`).
- `read_stream::`: 0 redundant `machine.state` or `machines.state` frames
  emitted when only `observed_at` advances.
- Swift Work and Session suites: 0 transport calls before first cached paint,
  1 `machines.state` subscription with 6 mounted Session panes, 1 `run.show`
  across remounts at the same live Run position on a Machine, 0 `lf` subprocess
  spawns across core Work clicks, Chat leaves the terminal unattached, and 0
  redundant size calls on a retained terminal at steady geometry.

On a display host, `GhosttyTerminalMountTests.retainedTerminalRemount`
checks that a fractional split sends one initial size, none on remount and
one on a real resize. The native benchmark checks fresh surfaces on both
returns from Chat.

## Isolated startup, snapshots and terminal feedback

```sh
# Isolated app bundle startup against copied state (writes run metadata + timings).
uv run python scripts/benchmarks/desktop-performance/launch.py run --work /tmp/desktop-launch --output /tmp/desktop-launch/run

# Consistent read-only SQLite backup (prints /tmp/task-snapshot/snapshot.json).
uv run python scripts/desktop_performance.py snapshot --database /path/to/Home/loopflow.db --output /tmp/task-snapshot

# Ghostty terminal-feedback fixture and optional mounted native diagnostics
# (prints /tmp/feedback-before/terminal-feedback.json).
uv run python scripts/desktop_performance.py terminal-feedback --output /tmp/feedback-before
uv run python scripts/desktop_performance.py terminal-feedback --mounted --output /tmp/feedback-after --baseline /tmp/feedback-before

# Summarize LF_PERF_OUTPUT CLI receipts (prints JSON totals; launches nothing).
uv run python scripts/desktop_performance.py volume /path/to/perf-receipts
```

`launch.py` builds an isolated app bundle and measures uncached, saved and failed
startup reads against copied state. `--built` reuses its bundle. `--home` selects
a prior private fixture. Native launches need a display host.

`snapshot` uses SQLite's online backup API to copy a store into a `0700`
directory alongside `snapshot.json` (capture timestamp, SHA-256, and per-table
row counts) for read-only inspection or benchmark inputs. `terminal-feedback`
prepares a paired ANSI renderer fixture without a provider account and, with
`--mounted`, runs `TerminalFeedbackTests` in release mode and records draw-call
and resource diagnostics. `volume` validates and sums `lf-*.jsonl` receipts
written under `LF_PERF_OUTPUT`, exiting nonzero if any receipt is partial or
malformed.

For focused input profiling, see [agent-input.md](agent-input.md).

## Compare each reactivity change

Collect the baseline on the parent revision and the candidate on the same quiet
host. Use identical measurement sources, fixture populations, build modes and
RTT settings, and archive the output directories outside the checkout.

```sh
# Qualify the host before a trial (writes preflight.json; exits nonzero if busy or headless).
uv run python scripts/desktop_performance.py preflight --output /tmp/lf-preflight

# Run parent and candidate against the same copied store and RTT setting
# (omit --native for a headless server-only comparison).
uv run python scripts/benchmarks/desktop_latency.py --db /tmp/task-snapshot/loopflow.db --runs 5 --rtt-ms 50 --native --report /tmp/desktop-measure.html
```

Keep `preflight.json` even when the host is busy. A successful preflight
covers the minute before the trial. Monitor thermal state, swap and unrelated
load throughout each trial. For Ghostty changes, compare paired
`terminal-feedback` fixtures with `--baseline`.

## Reactivity measurement coverage

The minimum inventory follows [ADEMark's methodology](https://github.com/zqkra/ademark/blob/main/METHODOLOGY.md)
and [test procedures](https://github.com/zqkra/ademark/blob/main/TESTS.md), retrieved
2026-11-14. Borrowed procedures are coverage requirements, not Loopflow results.
ADEMark's published v1 excludes C2–C6; its reliability methods are not published
passing results. The public site was unreachable from the research reader;
the public source supplied the methods. A subsequent direct HTTP fetch read the
site successfully. Source HEAD was `119a5f7b99247cffbe7f96bb2c36c03496cf3018`.

Use one pinned build/helper/provider/fixture per comparison, at least 20 successful
native observations per latency journey, plus every failed, interrupted or rejected
attempt. Keep warm/cold, deliberate five-agent load/idle, and foreground/background
separate. A quiet preflight observes 60 seconds below 0.1 core of pre-existing
process CPU, then checks display/capture/input access without prompting. It is a
host screen, not a whole-trial thermal/swap or contamination measurement. Retain
background CPU throughout native trials. Do not turn unrelated host load into the
five-stream fixture. Prefer a quiet mini that can run the app's deployment target.

| ID | Workflow and endpoint | Fixture/platform | Existing instrument; remaining gap |
|---|---|---|---|
| A1/A2 | Cold start/relaunch → visible accepted typing | Empty/saved owned workspace; Desktop, mobile launch/background return | `startup.py`, launch timings, input recorder; phone visible-input driver pending |
| A3/LF1 | New Task/thread → state, visible submitted text, input ready separately | Owned disposable request; both | Input recorder; automated new-Task surface driver pending on both hosts |
| A4 | Submit → first visible word | Fixed replay bytes and cadence; both | Replay-to-first-word driver pending |
| A5/A6 | Five idle threads: footprint, foreground/background CPU and power | Owned five-thread fixture; both | `record_live.py` process/CPU; coalition footprint/power and phone attribution pending |
| A7/A8 | Five streams: memory and key → visible echo P50/P95 | Fixed simultaneous replay streams; both | Native PTY echo/input recorder; five-stream fixture and hitch driver pending |
| A9/A10 | Quit +60 s processes/memory; five → twenty-thread cost | Same owned process tree; Desktop/mobile lifecycle policy | Process ancestry recorder; exit/scale sampling pending |
| A11/A12 | Open/scroll/switch 2,000 messages; memory slope | Pinned synthetic transcript, 30-minute soak; both | Native scroll driver and 2,000-message fixture pending |
| B1–B4 | Hello, request anatomy, fixed code question, repo-rule canary | Same model/config as bare CLI control; Desktop/helper/mobile | Usage/context fixtures; side-call token capture/redacted categorization pending |
| C1 | Orchestrated build → correctness, elapsed time, tokens | Pinned four-work-item repository; helper/Desktop | Graph fixtures; scored benchmark workload pending |
| C2–C6 | Follow-up delivery, composer lock, killed agent, network loss, restart | Owned replay processes and fault points; both | Transport/creation/recovery tests; native fault journeys pending |
| LF2 | Complete/reopen/move/claim → state, membership/count pixels, committed reconciliation | 10k Tasks, held/reordered responses; both | Domain receipts and model tests; native driver pending |
| LF3 | Cached/recent A→B→A → highlight, retained content, validated input | Retained/cold/evicted workspace; both | Native `session_return`, input recorder, navigation signposts; phone retention and per-gesture correlation pending |
| LF4 | Wave disclosure → local route/arrow, visible children | Warm/cold/held child reads; Desktop, phone picker | Disclosure driver and pixel correlation pending |
| LF5 | File/layout save, review/delivery → local feedback and confirmed result | Base-revision conflict, held writer; both where supported | `file_edit_refresh`, layout/PR fixtures; generalized operation projection pending |
| LF6 | Multi-window consistency; remote background/reconnect | Two windows/devices, epoch reset and lost reply; both | Transport fixtures; multi-window native journey pending |

Numeric experience budgets await a week of event-to-presented-frame live data.
The quiet-host comparison has yet to produce a qualified baseline.
Interleaved parent/candidate runs on the same loaded host use the app journal
to retain each run’s conditions. Correctness gates require local
selection/disclosure before held I/O, exact-identity attachment, no duplicate send,
and operation-local rollback.

`LF_PERF_OUTPUT` adds aggregate SQLite profile milliseconds and the number of
profile callbacks, without SQL text or values. Zero elapsed milliseconds can be
real because SQLite profile durations have millisecond resolution; callback count
proves that profiling ran. SQLite profile time may include waits inside SQLite and overlap nested
statements; it excludes Rust mutex wait and planning/Git/provider time. It does
not diagnose a lock bottleneck. Git Trace2 and provider milestones remain separate.

Separate repository discovery, Rust mutex waits, planning and provider calls from
SQLite profile time when collecting backend traces. A microbenchmark cannot
establish the latency of the native interaction.

### Wire-28 release baseline (775 Works, 5 trials, 50 ms RTT)

`desktop_native` draw ceilings are release baselines with headroom, not the
original 16 ms goals: the SwiftUI mount and page-jump draws measure 0.1–1 s
on this store. Only `open_echo_action` and `close_echo_action` keep the 16 ms
ceiling. The `desktop_server` quiet phase includes about 30 git observations
from live Workspaces (31 spawns in 35 s), so its spawn ceiling is 45.

### Protocol-35 release baseline

**Both runs exited 1.** The laptop copy failed `db_writes: spawns 1 > 0`.
The mini copy failed `quiet: store_opens 4 > 2`, counting physical SQLite
connections. All 22 native metrics had the requested
samples on each route, with zero errors and no native ceiling violations.
The original frame targets remain unmet.

Laptop and mini name the **source stores**. Both Step 5E snapshots ran
separately on the same host, each with one reachable disposable Machine.
The driver added one Work to each copy for navigation and attendance.

| Copy | Report time (2026-12-14 UTC) | Active Works | Cached Works | Trials per route |
|---|---|---:|---:|---:|
| Mini | 22:39:30 | 905 | 906 | 1 |
| Laptop | 22:42:15 | 857 | 858 | 5 |

- Checkout `7caf7534899cca8bf2222f18a3ad2e41cee2d496`, Swift release,
  macOS 26.7.4, Apple Swift 6.2.3 (`swiftlang-6.2.3.3.21 clang-1700.6.3.2`).
- Release `lf 0.16.1+7caf75348 (build 7caf75348 on v0.16.1)`, observed wire 35,
  executable SHA-256 `8ebe9c1ed8255396181169434dd984aacbe5d3ef407dd2aff3859f61ea56498e`.

Use separate reports and explicit snapshot paths. Omitting `--db` currently
selects the default Machine store and can display its copied content.

```sh
export LOOPFLOW_TEST_LF="$PWD/target/release/lf"
uv run python scripts/benchmarks/desktop_latency.py --db "$MINI_DB" --runs 1 --rtt-ms 50 --min-works 0 --native --report "$MINI_REPORT"
uv run python scripts/benchmarks/desktop_latency.py --db "$LAPTOP_DB" --runs 5 --rtt-ms 50 --min-works 0 --native --report "$LAPTOP_REPORT"
```

Times below are milliseconds. Laptop cells show **median / maximum** across
five trials. The runner uses the maximum for p95 at this sample count.
Mini cells show a single observation per route. Neither run estimates a
stable tail latency. A dash means no #2164 ceiling applies.

#### Synchronous UI echo

All four actions met the original 16 ms target on both routes. Only Attend
and Unattend have #2164 action ceilings.

| Metric | Source | #2164 | Target | Laptop local | Laptop 50 ms | Mini local | Mini 50 ms |
|---|---|---:|---:|---:|---:|---:|---:|
| `open_echo_action` | Copied store | <16 | <16 | 0.25 / 0.93 | 0.24 / 0.90 | 0.32 | 0.24 |
| `close_echo_action` | Copied store | <16 | <16 | 0.10 / 0.48 | 0.12 / 0.14 | 0.10 | 0.19 |
| `steer_echo_action` | Synthetic Session | — | <16 | 0.04 / 0.05 | 0.08 / 0.09 | 0.04 | 0.04 |
| `checkpoint_echo_action` | Synthetic checkpoint | — | <16 | 0.06 / 0.12 | 0.06 / 0.24 | 0.06 | 0.05 |

#### AppKit drawn frames

A ✓ marks a target hit. Every other timing missed its original target.
On the laptop copy, **14 of 15 missed locally and 15 of 15 at 50 ms RTT**.
Steer drew in 7.02 ms locally at worst and 16.77 ms on the delayed route.
The mini probe missed 12 of 15 locally and 11 of 15 on the delayed route.

| Metric | Source | #2164 | Target | Laptop local | Laptop 50 ms | Mini local | Mini 50 ms |
|---|---|---:|---:|---:|---:|---:|---:|
| `cached_tree_draw` | Copied store | <2500 | <100 | 430.43 / 490.69 | 553.24 / 585.88 | 630.74 | 565.11 |
| `work_page_switch_draw` | Copied store | <1500 | <16 | 31.64 / 66.70 | 81.37 / 117.89 | 36.35 | 121.17 |
| `outliner_return_draw` | Copied store | — | <16 | 131.26 / 173.91 | 121.54 / 177.57 | 247.43 | 82.11 |
| `open_echo_draw` | Copied store | <700 | <16 | 85.53 / 100.86 | 98.89 / 148.33 | 74.37 | 50.38 |
| `close_echo_draw` | Copied store | <1500 | <16 | 172.59 / 196.35 | 174.77 / 215.07 | 166.76 | 138.64 |
| `outliner_scroll_draw` | Copied store | <900 | <16.7 | 21.88 / 151.94 | 68.01 / 89.80 | 16.09 ✓ | 15.33 ✓ |
| `outliner_filter_draw` | Copied store | <550 | <16.7 | 169.19 / 220.71 | 155.83 / 205.12 | 219.22 | 137.89 |
| `palette_query_draw` | Copied store | — | <16.7 | 16.16 / 22.96 | 8.57 / 35.86 | 9.53 ✓ | 13.02 ✓ |
| `streaming_work_switch_draw` | 6 synthetic PTYs | <1500 | <16 | 148.42 / 176.99 | 160.43 / 165.66 | 143.78 | 65.07 |
| `steer_echo_draw` | Synthetic Session | <1400 | <16 | 5.19 / 7.02 ✓ | 10.93 / 16.77 | 5.40 ✓ | 8.45 ✓ |
| `checkpoint_echo_draw` | Synthetic checkpoint | <700 | <16 | 16.93 / 27.79 | 22.92 / 116.24 | 55.88 | 11.71 ✓ |
| `chat_to_tui_draw` | Synthetic PTY + Chat | <450 | <16 | 38.95 / 96.64 | 56.17 / 114.79 | 49.31 | 39.17 |
| `tui_to_chat_draw` | Synthetic PTY + Chat | <300 | <16 | 54.88 / 94.57 | 21.04 / 58.88 | 85.93 | 32.20 |
| `loaded_chat_to_tui_draw` | Synthetic PTY + Chat | — | <16 | 137.57 / 152.10 | 94.00 / 156.05 | 100.91 | 87.66 |
| `loaded_tui_to_chat_draw` | Synthetic PTY + Chat | — | <16 | 221.45 / 284.26 | 265.23 / 405.36 | 292.33 | 408.99 |

On the laptop copy's local route, Unattend took at most 0.48 ms to change
state and 196.35 ms through draw.
Returning to All Work without a write still took up to 173.91 ms. Cache
decode, store creation and first mount together took up to 585.88 ms
before any transport call. These timings isolate local work but cannot
divide that cost between decoding, layout and drawing.

Switching into an 80-item Chat took 221.45 ms at the local median versus
54.88 ms for waiting Chat. Both use an in-memory transcript and a local
PTY, so route differences here cannot establish an RTT effect. Returning
to TUI includes creating a new surface. Wire 28 retained that surface.

#### Receipts and server requests

Steer and checkpoint measure submission through saved and accepted replies.
The resize row counts redundant size calls after mount (target 0). The last
four rows are separate server requests under six synthetic Session writers
at 4 Hz each. Their times cannot be subtracted from the native draws.

| Metric | Source | Laptop local | Laptop 50 ms | Mini local | Mini 50 ms |
|---|---|---:|---:|---:|---:|
| `steer_ack` | Synthetic Session | 24.29 / 51.61 | 93.08 / 122.16 | 26.51 | 132.47 |
| `checkpoint_ack` | Synthetic checkpoint | 327.64 / 376.28 | 399.03 / 430.69 | 339.12 | 379.02 |
| `toggle_pty_resizes` | Synthetic PTY + Chat | 0.00 / 0.00 | 0.00 / 0.00 | 0.00 | 0.00 |
| `open_ack` | 6 synthetic writers | 3.82 / 4.22 | 57.75 / 59.57 | 11.04 | 54.64 |
| `close_ack` | 6 synthetic writers | 2.63 / 6.31 | 53.97 / 62.77 | 6.77 | 58.56 |
| `work_detail` | 6 synthetic writers | 13.71 / 43.93 | 70.16 / 84.39 | 11.62 | 64.43 |
| `machine_state` | 6 synthetic writers | 32.09 / 53.58 | 82.91 / 129.77 | 18.83 | 59.72 |

#### Server and SQLite phases

The quiet phase kept the Work and fleet feeds open. The write phase added the six
synthetic writers. Both copies missed the original CPU targets (≤1% quiet,
≤5% writing) while staying under the #2164 CPU ceilings (≤12%, ≤35%).
Peak thread counts stayed below 28. Bold counts exceeded #2164. Each phase
has one observation per run.

| Copy | Phase | Seconds | CPU | Peak threads | Spawns / limit | Opens / limit | Subscription frames |
|---|---|---:|---:|---:|---:|---:|---:|
| Laptop | Quiet | 35.1 | 5.16% | 19 | 2 / 45 | 1 / 2 | 2 |
| Laptop | Writes | 10.1 | 15.91% | 16 | **1 / 0** | 0 / 2 | 19 |
| Mini | Quiet | 35.1 | 2.62% | 19 | 0 / 45 | **4 / 2** | 4 |
| Mini | Writes | 10.1 | 7.15% | 17 | 0 / 0 | 0 / 2 | 47 |

| First reading on copied store | Laptop ms | Laptop statements / rows | Mini ms | Mini statements / rows |
|---|---:|---:|---:|---:|
| Machine state | 225.03 | 44 / 2413 | 10.48 | 28 / 112 |
| Work tree | 41.83 | 17 / 1477 | 20.94 | 17 / 1885 |
| Fleet | 85.22 | Unavailable | 13.16 | Unavailable |

Synthetic writers waited 0.02 / 10.63 / 84.65 ms for `BEGIN IMMEDIATE`
(laptop, 234 samples, median / p95 / maximum) and 0.03 / 5.08 / 255.79 ms
(mini, 208 samples). Neither run recorded a lock timeout or a slow-write
warning at startup or in steady state.

#### Server diagnosis

All four original laptop server-only repeats recorded one spawn during
writes. The counter includes attempted subprocess launches such as Git.
The release receipts have no call stacks.

On fresh disposable copies, the same release executable and a debug build
with temporary counter traces both reproduced the laptop spawn. Both
diagnostics also denied file reads under `/Users`. These checks used only
the server phases, with no native window. The instrumented build reported
`lf 0.16.1+cf9c795d1.dirty`.

- **Laptop.** During writes, settings resolution (`config::file_layers`)
  loaded a `WorkContextWalk`. Repository discovery reached an existing
  directory with no recognized worktree and fell back to
  `git worktree list --porcelain -z` in `main_repo_root`. The same call chain
  ran during quiet. The trace identifies the Git call, but cannot tie it
  to a specific poller or to the synthetic writes. Any fix needs to
  preserve discovery of bare repositories and separate Git directories.
- **Mini.** Both checks counted one quiet-phase open. In the trace,
  `refresh_local_usage_rollups` opened a read-only SQLite snapshot via
  `open_unmigrated`. The four-open failure did not recur. Its original
  call sites remain unknown.

#### Unavailable observations

Screen capture was disabled for both stores. The forced AppKit draws give
no presentation timestamps, frame cadence or dropped-frame counts. Cache
timing starts inside a running process, so launch-to-first-tree is unknown.
The synthetic PTY does not establish resize delivery to a real Session.
