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

# Benchmark Atlas against a read-only copy of a real store (local + 50 ms RTT).
uv run python scripts/benchmarks/atlas_latency.py --runs 5 --rtt-ms 50

# Compare native workspace journeys on the same host and build mode.
uv run python scripts/desktop_performance.py run --output /tmp/desktop-baseline
uv run python scripts/desktop_performance.py run --output /tmp/desktop-after --baseline /tmp/desktop-baseline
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

## Atlas real-DB latency benchmark

The macOS server baseline runs headless with a branch-built `lf`.
It measures live subscriptions, Work detail and Open/Close
receipts, plus quiet and active-writer server resource use.

```sh
# Copy ~/.lf/loopflow.db (read-only) into a temp LF_HOME and run 5 iterations
# locally plus over a simulated 50 ms Unix-socket RTT relay.
uv run python scripts/benchmarks/atlas_latency.py --runs 5 --rtt-ms 50

# Also build and run the mounted Atlas window against each private socket.
uv run python scripts/benchmarks/atlas_latency.py --native --runs 5 --rtt-ms 50

# Point at an explicit store copy, include a peer store (for example a copied
# mini-heart DB), pad small stores to 1,000 active Works, or write the HTML
# report outside the checkout.
LOOPFLOW_TEST_LF=$PWD/target/release/lf \
uv run python scripts/benchmarks/atlas_latency.py \
  --db /path/to/loopflow.db \
  --peer-db /path/to/mini-heart/loopflow.db \
  --min-works 1000 \
  --rtt-ms 50 \
  --runs 5 \
  --report /tmp/atlas-measure.html
```

Excerpt from a five-trial server baseline:

```text
metric                                 p50          p95          max   ok  err  detail
machine_state_first_reading      732.92 ms    732.92 ms    732.92 ms    1    0  3838 SQL statements, 5397 SQL rows
open_ack_local                    82.33 ms    260.32 ms    260.32 ms    5    0
open_ack_rtt_50ms                117.96 ms    141.05 ms    141.05 ms    5    0
cached_tree_draw               unavailable  unavailable  unavailable    0    0  use --native on a display host
```

`atlas_latency.py` uses the Desktop snapshot code and SQLite's online backup
API to copy `--db` (default `~/.lf/loopflow.db`) and sibling `history.db` when
present. The selected `lf` binary (`LOOPFLOW_TEST_LF`, else `target/release/lf`
or `target/debug/lf`) serves and migrates the disposable copy. A sandbox
restricts its writes and socket connections to the benchmark.

The server report includes SQL-work receipts where the feed supplies them and
one CPU sample per phase. The quiet phase covers a fallback read period. The
active phase holds the same feeds open while six connections update Session
rows at four writes per second each. SQLite wait covers acquisition of
`BEGIN IMMEDIATE`; request latency includes the wire and server response.
Compare matching builds, source populations, and RTT settings. The server
budget check returns nonzero for budget misses and still writes the report.

`--native` checks that the selected `lf` supports the Desktop wire revision
before building the Swift helper. If they do not overlap, point
`LOOPFLOW_TEST_LF` at a matching binary. Each trial and route starts a fresh
sandboxed Swift test process.
Each process mounts `AtlasView` from the same saved tree and Machine reports,
then starts live reads on the chosen socket. The cached tree draw reports
snapshot decode, projection and preferences, window creation, and first
AppKit layout and draw as separate rows as well as a total. The layout row
is split into creating the SwiftUI host, attaching it, ordering the window
front, and draining pending layout and draw. Attachment and ordering can
run layout themselves, so these rows time calls, not rendering subsystems.
Work Page switching is sampled at rest and while six mounted Ghostty PTYs
render output from disposable children. The return from a Work Page to All Work
is also timed without changing the open set. The Open and Close samples split the
synchronous optimistic action from the subsequent AppKit layout and draw drain.
The budget still applies to the whole action and draw. Each sample requires
the optimistic open state and destination, committed confirmation on the
Machine feed, and the persisted visit in the private fixture. The trial also
checks that Atlas persisted its cache.

Steer and Checkpoint samples time the optimistic Sending draw and the server
receipt separately. Each Checkpoint answer, including relayed trials, advances
its own parked one-step Flow to completion. The Chat ↔ TUI samples dispatch
`⇧⌘G` in the mounted Session pane, check that the Chat composer appears,
and verify both transitions on the same Ghostty surface with no
`ghostty_surface_set_size` calls at steady geometry.
The benchmark keeps the waiting-transcript samples and repeats the round trip
with 80 loaded messages as separate `loaded_*` samples. The loaded round trip
also checks that Chat reports the latest message as the reading position.
Both round trips count toward the zero-resize check.
The toggle total splits into shortcut dispatch, explicit AppKit layout and
display calls, and intervening run-loop passes. The `tui_to_chat_content_layout`
and `loaded_tui_to_chat_content_layout` rows isolate the content view's layout
calls within the explicit AppKit total. These are call timings, not
compositor presentation timings.

The Outliner samples move one viewport and edit the filter focused by `⌘K`.
The scroll total splits into the clip view action, explicit AppKit layout and
display calls, and intervening run-loop passes. Layout can also happen during
the action or run-loop passes. The report breaks down the explicit calls into
content view layout, window layout, and window display. These rows attribute
time to call sites, not to rendering subsystems. Run read starts, cache hits, and
joins of pending reads count only activity during that interval, not requests
started after it.
On a display host with screen-capture access, two extra rows time WindowServer
captures of the cached window and the scrolled Outliner. These timings include
capture overhead. The report leaves captures unavailable without access and
dropped frames unavailable until presentation cadence can be measured. Native
trials use a release Swift build with testing enabled. Use `--runs 20` to
judge a p95 near its budget.

| Flag | Default | Purpose |
|---|---|---|
| `--db <path>` | `~/.lf/loopflow.db` | Source SQLite store copied read-only into a disposable `LF_HOME` |
| `--peer-db <path>` | none | Optional second store copied and launched as an isolated peer Machine in the same fleet |
| `--rtt-ms <ms>` | `0` | Simulated round-trip delay added by an in-process local Unix-socket byte relay (loopback only, no network listener) |
| `--runs <n>` | `5` | Measured iterations per metric (use at least `5` for alternating comparisons) |
| `--min-works <n>` | none | Pads smaller copied stores up to `<n>` synthetic active Works inside the disposable copy |
| `--native` | off | Build and run the sandboxed native measurements on a macOS display host |
| `--report <path>` | `.lf/scratch/measure.html` | Comparison HTML file to write or append |

The `server_idle` and `atlas_desktop` sections in
`scripts/performance-budgets.json` supply thresholds for measured samples. The
full acceptance targets are:

| Workload | Budget | Structural guard |
|---|---|---|
| Cold launch → first painted tree | `< 100 ms` | 0 transport calls before first paint |
| Sidebar jump / Work switch (4–6 streaming Sessions) | `< 16 ms` p95 | 1 `machines.state` subscription total |
| Optimistic write echo (Open, Close `⌘W`, Steer, Checkpoint) | `< 16 ms` p95 UI echo | Local and `--rtt-ms` server ack tracked separately |
| All Work Outliner scroll & `⌘K` search | `< 16.7 ms` p95 | 0 dropped frames across 775–1,000 Works |
| In-place `TUI ↔ Chat` toggle (`⇧⌘G`) | `< 16 ms` p95 | 0 PTY resize (`ghostty_surface_set_size`) calls |
| Background `lf` server idle CPU & concurrent writers | `server_idle` budget (`<= 1%` quiet, `<= 5%` active writes) | 0 `SLOW_WRITE` holds, 0 lock timeouts under 4–6 writers |

Stdout and the HTML report record timings, row counts, error counts and
profiled function or query names only—never task titles, briefs, prompts,
credentials or raw database rows. The server-only run reports native metrics as
`unavailable`.

### Structural CI invariants

These deterministic, headless tests enforce the same hot-path invariants in CI
without wall-clock thresholds:

```sh
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib query_plans:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib read_stream:: < /dev/null
swift test --package-path swift --filter "AtlasStoreTests|LiveAtlasTransportTests|AtlasDesktopTests|SessionPaneChatTests|sixAtlasPanesUseOneFleetSubscription|chatToggleDoesNotResizeSurface"
```

- `query_plans::`: 0 growing SQLite scans and 0 empty writes across
  `planning_tree`, `work_detail`, Machine Session candidates, `machine_facts`,
  `set_work_open`, `checkpoint_reply` and `save_session_steer` (unanalyzed and
  with measured `sqlite_stat1`).
- `read_stream::`: 0 redundant `machine.state` or `machines.state` frames
  emitted when only `observed_at` advances.
- Swift Atlas and Session pane suites: 0 transport calls before first cached
  paint, 1 `machines.state` subscription with 6 mounted Session panes, 1
  `run.get` across remounts at the same live Run position on a Machine, 0 `lf`
  subprocess spawns across core Atlas clicks, and 0 PTY resizes on `TUI ↔ Chat`
  toggle at steady pane geometry.

## Isolated startup and workspace checks

```sh
uv run python scripts/benchmarks/desktop-performance/launch.py run --work /tmp/desktop-launch --output /tmp/desktop-launch/run
uv run python scripts/benchmarks/desktop-performance/startup.py capture --repo /path/to/repo --output /tmp/startup-capture
uv run python scripts/benchmarks/desktop-performance/startup.py run --capture /tmp/startup-capture --output /tmp/startup-run

uv run python scripts/desktop_performance.py snapshot --database /path/to/Home/loopflow.db --output /tmp/task-snapshot
uv run python scripts/desktop_performance.py run --snapshot /tmp/task-snapshot --lf /path/to/lf --repo /path/to/repo --issue TASK-ID --samples 21 --output /tmp/task-before
uv run python scripts/desktop_performance.py report /tmp/task-before
```

`launch.py` builds an isolated app bundle and measures uncached, saved and failed
startup reads against copied state. `--built` reuses its bundle; `--home` selects
a prior private fixture. Native launches need a display host. `startup.py`
replays captured reader responses without a display and makes no rendering claim.

The ordinary run uses DTO fixtures and `/bin/cat`. Snapshot runs and
`verify-fixture` use the supplied `lf` to create a Task and a resumable Session
in a private `LF_HOME`. A stand-in `claude` echoes input without an account or
network access.

Workspace journeys use mounted controls, bitmap capture and text recognition.
They cover hierarchy interactions, retained panes, Task details and file editing.
Session return also checks focus, draft submission and PTY replies. Capture/OCR
adds observer overhead; these endpoints are not compositor-paint measurements.
Use `--samples 1` for a short behavioral check and `--soak-seconds 3600` for the
longer recorder. Reports retain failed and interrupted attempts and distinguish
planned observations that never started. Source drift or mismatched populations
invalidates comparison. `report` reconstructs results after interruption.

Snapshots are copied before each run. Copied production records permit local
reads only; provider connection and execution are refused. If only indexes
differ from the candidate schema, prepare a separate fixture:

```sh
uv run python scripts/desktop_performance.py prepare-snapshot --snapshot /tmp/task-snapshot --schema-database /tmp/candidate/loopflow.db --output /tmp/task-compatible
```

Preparation verifies typed row equivalence and exact candidate schema. It does
not convert tables/history or migrate the installed store. Use the same prepared
fixture on both sides of a comparison. Build and disk capacity are prerequisites
for the native test runners, not performance results.

For focused input profiling, see [agent-input.md](agent-input.md).

## Compare each reactivity change

Collect the baseline on the parent revision and the candidate on the same quiet
host. Use identical measurement sources, fixture populations, provider stubs,
build mode, sampling and recorder settings. Archive the full directories outside
the checkout. Different application/CLI source builds are expected; changing the
measurement contract requires collecting both sides again.

```sh
uv run python scripts/desktop_performance.py run --optimized --samples 21 --output /tmp/reactivity-parent
# Check out and build the candidate, retaining the same harness and fixtures.
uv run python scripts/desktop_performance.py run --optimized --samples 21 --output /tmp/reactivity-candidate --baseline /tmp/reactivity-parent
uv run python scripts/desktop_performance.py report /tmp/reactivity-candidate --baseline /tmp/reactivity-parent
```

Review every scenario's failures and P50/P95 deltas in `report.md`, with raw
attempts in `attempts.jsonl` and build/host identity in `run.json`. Positive
deltas are slower. A complete report establishes that these journeys ran, not
that the whole app is faster. No automatic regression budget is scored. An
unavailable comparison, failed observation or missing P95 is an open measurement,
never a passing performance gate. Preserve `preflight/preflight.json` for rejected
runs too. A post-build preflight qualifies only the period before the trial;
thermal state, swap and unrelated whole-trial load still require review.

The committed-write fixture changes normalized `tasks` rows and uses the normal
revision triggers. Its `home-copy-v3-task-rows` contract replaces the obsolete
planning-JSON fixture; old fixture results cannot be compared with this one.

## Reactivity measurement coverage

```sh
# Run on the measured host before collecting a comparison. Retains a rejection;
# never stops unrelated work or requests native permissions.
uv run python scripts/desktop_performance.py preflight --output /tmp/lf-preflight

# Headless supporting measurement; includes 10,000 synthetic Tasks and Sessions.
# Record host preflight and build mode beside this output.
swift build --package-path swift --build-tests --jobs 4
uv run python scripts/test_network.py --desktop env LF_WORKSPACE_PERF_OUTPUT=/tmp/lf-projection.json swift test --skip-build --disable-sandbox --package-path swift --filter WorkspacePerformanceTests

```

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
| A4 | Submit → first visible word | Fixed replay bytes and cadence; both | Owned provider stub exists; replay-to-first-word driver pending |
| A5/A6 | Five idle threads: footprint, foreground/background CPU and power | Owned five-thread fixture; both | `record_live.py` process/CPU; coalition footprint/power and phone attribution pending |
| A7/A8 | Five streams: memory and key → visible echo P50/P95 | Fixed simultaneous replay streams; both | Native PTY echo/input recorder; five-stream fixture and hitch driver pending |
| A9/A10 | Quit +60 s processes/memory; five → twenty-thread cost | Same owned process tree; Desktop/mobile lifecycle policy | Process ancestry recorder; exit/scale sampling pending |
| A11/A12 | Open/scroll/switch 2,000 messages; memory slope | Pinned synthetic transcript, 30-minute soak; both | Native scroll/soak recorder; 2,000-message fixture pending |
| B1–B4 | Hello, request anatomy, fixed code question, repo-rule canary | Same model/config as bare CLI control; Desktop/helper/mobile | Usage/context fixtures; side-call token capture/redacted categorization pending |
| C1 | Orchestrated build → correctness, elapsed time, tokens | Pinned four-work-item repository; helper/Desktop | Graph fixtures; scored benchmark workload pending |
| C2–C6 | Follow-up delivery, composer lock, killed agent, network loss, restart | Owned replay processes and fault points; both | Transport/creation/recovery tests; native fault journeys pending |
| LF2 | Complete/reopen/move/claim → state, membership/count pixels, committed reconciliation | 10k Tasks, held/reordered responses; both | Domain receipts and model tests; native driver pending |
| LF3 | Cached/recent A→B→A → highlight, retained content, validated input | Retained/cold/evicted workspace; both | Native `session_return`, input recorder, navigation signposts; phone retention and per-gesture correlation pending |
| LF4 | Wave disclosure → local route/arrow, visible children | Warm/cold/held child reads; Desktop, phone picker | Hierarchy native journeys; actual disclosure/pixel correlation pending |
| LF5 | File/layout save, review/delivery → local feedback and confirmed result | Base-revision conflict, held writer; both where supported | `file_edit_refresh`, layout/PR fixtures; generalized operation projection pending |
| LF6 | Multi-window consistency; remote background/reconnect | Two windows/devices, epoch reset and lost reply; both | Transport fixtures; multi-window native journey pending |

Numeric experience budgets await a week of event-to-presented-frame live data.
The quiet-host comparison workflow below remains available but parked: it has
not produced a qualified baseline. Interleaved parent/candidate runs on the same
loaded host will use the app journal, retaining each run’s conditions. Correctness gates require local
selection/disclosure before held I/O, exact-identity attachment, no duplicate send,
and operation-local rollback. Headless projection time is not gesture or paint time.

`LF_PERF_OUTPUT` adds aggregate SQLite profile milliseconds and the number of
profile callbacks, without SQL text or values. Zero elapsed milliseconds can be
real because SQLite profile durations have millisecond resolution; callback count
proves that profiling ran. SQLite profile time may include waits inside SQLite and overlap nested
statements; it excludes Rust mutex wait and planning/Git/provider time. It does
not diagnose a lock bottleneck. Git Trace2 and provider milestones remain separate.

Separate repository discovery, Rust mutex waits, planning and provider calls from
SQLite profile time when collecting backend traces. A microbenchmark cannot
establish the latency of the native interaction.
