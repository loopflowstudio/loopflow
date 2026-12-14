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

### Protocol-35 release baseline (858 Works, 5 trials, 50 ms RTT, `--native`)

Snapshot role: laptop Step 5E copy. Build: release `lf` from the 7caf753489 checkout, wire revision 35.
Command: `desktop_latency.py --db $DB --runs 5 --rtt-ms 50 --min-works 0 --native --report $REPORT`.
Every required native metric has 5 samples and 0 errors on both routes; no screen was captured.
Times are p50 / max in ms. A mini-snapshot one-trial run populated the same rows and exited 0.

Exit status 1: the `db_writes` phase recorded 1 `lf` spawn against its ceiling of 0
(reproduced on three server-only reruns of this snapshot; the mini snapshot records 0).
No native ceiling was exceeded. The spawn is unexplained: it lands in the window of a
15 s periodic `git worktree list` in the server's tracker poll (`plan_sync::watch_trackers`),
but I did not confirm that is the counted spawn. It is not a `WorkWindowView` cost, so it is
reported here rather than fixed.

UI echo (the action's own echo; ceilings and targets: 16 ms):

| metric | local | rtt 50 ms |
|---|---|---|
| Attend (`open_echo_action`) | 0.25 / 0.93 | 0.24 / 0.90 |
| Unattend (`close_echo_action`) | 0.10 / 0.48 | 0.12 / 0.14 |
| Steer (`steer_echo_action`) | 0.04 / 0.05 | 0.08 / 0.09 |
| Checkpoint (`checkpoint_echo_action`) | 0.06 / 0.12 | 0.06 / 0.24 |

Drawn frame (AppKit draw, not presentation); ceiling → p50 / max, all within ceiling and all missing the target
unless the row says otherwise:

| metric (ceiling; target) | local | rtt 50 ms |
|---|---|---|
| `cached_tree_draw` (2500; 100) | 430 / 491 | 553 / 586 |
| `work_page_switch_draw` (1500; 16) | 32 / 67 | 81 / 118 |
| `outliner_return_draw` (none; 16) | 131 / 174 | 122 / 178 |
| `streaming_work_switch_draw` (1500; 16) | 148 / 177 | 160 / 166 |
| `open_echo_draw` Attend (700; 16) | 86 / 101 | 99 / 148 |
| `close_echo_draw` Unattend (1500; 16) | 173 / 196 | 175 / 215 |
| `steer_echo_draw` (1400; 16) | 5 / 7 (meets) | 11 / 17 |
| `checkpoint_echo_draw` (700; 16) | 17 / 28 | 23 / 116 |
| `outliner_scroll_draw` (900; 16.7) | 22 / 152 | 68 / 90 |
| `outliner_filter_draw` (550; 16.7) | 169 / 221 | 156 / 205 |
| `palette_query_draw` (none; 16.7) | 16 / 23 | 9 / 36 |
| `chat_to_tui_draw` (450; 16) | 39 / 97 | 56 / 115 |
| `tui_to_chat_draw` (300; 16) | 55 / 95 | 21 / 59 |
| `loaded_chat_to_tui_draw` (none; 16) | 138 / 152 | 94 / 156 |
| `loaded_tui_to_chat_draw` (none; 16) | 221 / 284 | 265 / 405 |

`toggle_pty_resizes` is 0 redundant calls on both routes. The Chat toggles are not comparable with wire 28
(Chat releases the terminal viewer, so TUI mounts a fresh surface). Presentation time, frame cadence and dropped
frames are unavailable; see the report's unavailable table for each reason.
