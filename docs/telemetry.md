# Telemetry

Your agents have been working: launched by hand, running Tasks, landing PRs.
This Machine keeps local turn history, transcripts collected from rentals, and
daily spend rollups synced from your other Machines over the Personal hub
channel. Telemetry shows what each conversation cost, what each command did,
what is running, and whether Loopflow's own records are sound. Desktop's
Telemetry view shows the same records; it keeps no copy of its own.

In **Go → Telemetry**, the usage card shows up to 30 of the latest inputs
across all repositories in the last 30 days, beside ledger health and provider retention.

Missing evidence stays missing. Usage a provider never reported reads as `-`,
never as zero, and a process with no exit record is unknown, not still running.

## Cost and context budgets

```bash
lf session usage --work LOO-12            # usage recorded under LOO-12 and its children
lf session usage --days 0 --work platform # all-time usage under platform (default window is 30 days)
lf session usage --work LOO-12 --context  # each step's input by source, with * for budget overruns
lf session usage --weekly                 # weekly trend by step, harness, Task, and turn time vs. context size
```

From a registered repository, usage and activity default to its Work tree.
Select a subtree by ID, tracker identifier, bare name, or a path such as
`platform/sync`. In `lf activity --json`, each entry gives the recorded Work
ID in `work` and its current address in `subject`.

Each row reports input, output, and cache-read tokens, cost (where the provider
reports it: Pi and OpenCode report per-turn cost; Claude, Codex and Antigravity
report tokens, plus Claude's running `total_cost_usd`; an Antigravity row
counts the conversation lf started, not its subagents'), finished streams (`FINAL`),
and any recording gaps (`GAPS`).

### Cross-Machine daily spend rollups

Before syncing the Personal channel, each Machine summarizes its own turns from
`~/.lf/history.db` into daily rollups by `(machine, UTC day, work, skill, agent)`
and sends only its own rows through the hub (including turns drained from a
rental before it returns). Raw repository paths are normalized to canonical
repository IDs so local paths never leave the Machine.
Turns without a usable start date are still local evidence, but cannot go in a
daily bucket. A Work detail uses live local history when it can read it and
shows synced spend from other Machines as cached.

Every spend summary — subtree spend on Work detail (`WorkDetail.spend`),
Skill × Agent breakdowns, top tasks, and average spend per task — keeps token
totals and a completeness label beside `cost_usd`:

| `completeness` | Meaning |
|---|---|
| `complete` | Every counted turn reported a provider cost |
| `partial` | Some turns reported a cost and others (for example Codex or Antigravity) reported tokens without a cost |
| `unavailable` | No counted turn reported a cost (`cost_usd` is `null`, never `$0.00`) |

Averages cover tasks with recorded turns in the selected period. Unpriced
(`null`-cost) tasks do not contribute to the average, and the measured count
is shown alongside the total. `lf work status <selector>`
shows subtree spend and leaves `spend_usd` as `null` when no turn recorded a
cost.

When a rental disappears, its inputs and provider turns still appear under
their original Work and date. An input counts the turns recorded for the
selected Work subtree. A turn stays with the Work it was recorded against
when its Session changes binding. The usage table and Desktop Task History show the Machine as
`from modal-1`, for example. An input recorded on this Machine too is counted
once, as this Machine's. `--context` reads the collected Session's copied capture
and turns.

`lf session usage --session <id> --json` totals the Session’s native turns
across Machines. A turn observed again after a continuation counts once.
A single origin has an `origin_machine_id` and, for a copy, a collection time.
A Session on several Machines lists each in `origins` with its collection time.

For work sessions and workers, turn-end hooks ask the server to record each
turn from the provider's transcript; at exit, the server settles held work
sessions and catches any missed turns, while bare chats, batches, and workers
read the transcript directly without needing the server.
Raw conversations started outside `lf` are shown live without recording usage
rows.

`--context` breaks each step's input into instructions, memory, scratch, goal,
steers, carried conversation, and tool output. Check or adjust your authoring
targets with `lf context` ([Context budgets](config.md#context-budgets-and-assembly)).

## Task summaries

```bash
lf work status LOO-12 --json | jq .summary
```

Once a Task completes or is abandoned, its `summary` records how and when it
ended, the Graph it ran, how many times each loop iterated (`loop_passes`),
whether auto was on or off at the end (`auto`, `null` if never set), wall time from its first Graph run, and the
headline from its last `reflect` step. Every run in `lf session usage --json`
also carries `skill_version` (SHA-256 of the skill text) so you can compare
runs across skill edits.

## Conversation history and transcripts

```bash
lf session history --work LOO-12                              # chronological turns and outcomes
lf activity --work platform                                   # activity across an area
lf session transcript <id>                                    # recent bounded turns; --subscribe --json streams live
lf session history show <id> --final                          # the agent's final answer
lf session history show <id> --context                        # what input was assembled
lf session history show <id> --transcript                     # full conversation from the provider's files
lf session history show <id> --instructions                   # which skills/guidance were included and why
lf session history search "cleanupPeriodDays" --since 30d     # search recent conversations
lf session retention                                          # what providers still keep and what expires next
```

On the execution Machine, Loopflow reads conversations on demand from Claude,
Codex, Pi or Antigravity files, or from OpenCode’s SQLite database. A rental’s
collecting Machine keeps the turns it saw. The same transcript command reads
them after the rental disappears. `lf session history search` also searches these
copies. A collected hit shows its origin (for example, `from modal-1`). With
`--json`, its `origin` carries the Machine ID and label. Local hits carry
`"origin": null`. The time window and Work filters select Sessions by inputs
recorded on the origin Machine.
Claude removes conversations idle longer than
`cleanupPeriodDays` (30 days by default in Claude's `settings.json`); Codex,
OpenCode, and Pi keep everything.

### Live bounded transcripts

```bash
lf session transcript session_21fe… --json                         # newest bounded page (≤64 items, ≤256 KiB)
lf session transcript session_21fe… --before <older> --json        # previous page (crosses earlier provider threads)
lf session transcript session_21fe… --more <token> --json          # next 64 KiB chunk of a cut body or tool output
lf session transcript session_21fe… --subscribe --json             # stream live tail updates as NDJSON
lf --work LOO-12 session transcript session_21fe… --subscribe --json  # route to whichever Machine runs LOO-12
```

Use the Loopflow Session ID on the Machine that recorded it, or pass
`--work <TASK>` to route through the Machine running that Task. Pages hold up
to 64 items and 256 KiB across Claude, Codex, OpenCode, Pi, and Antigravity.
For collected copies, use `lf session history show <id> --transcript`.

Each `tool` item's `content` in `--json` carries server-classified `effect` and
required-nullable `duration_ms`:

```json
{"kind": "tool", "name": "Read", "effect": "reads", "status": "completed",
 "input": {"text": "rust/loopflow-harness/src/transcript/mod.rs", "total_bytes": 43, "more": null},
 "output": {"text": "…", "total_bytes": 6240, "more": "v1:chunk"},
 "duration_ms": 18}
```

- **Earlier pages.** Pass `window.older` to `--before` until it is null.
  At a provider thread's start, the next page opens the preceding conversation
  and names its `harness` and `agent_session_id`.
- **Tool effect and duration.** `effect` is one of `reads`, `runs`, `edits`, or
  `other`. Unrecognized and `mcp__*` tools stay `other` so views never fold
  unknown calls as reads. On Codex, where most calls run through `exec`, scripts
  calling `tools.apply_patch` are classified as `edits` while other `exec` calls
  stay `runs`. `duration_ms` is always present: integer milliseconds when
  measured (`0` is a measured 0 ms call, distinct from `null`), or `null` while
  the tool is pending or running, when timestamps are missing or skewed, or when
  the provider does not record per-tool timing (Antigravity records none and
  emits `null`). Failed tools still report `duration_ms` when measured.
- **Long text.** A field previews up to 4 KiB. Pass its `more` token to
  `--more` for successive UTF-8 chunks of up to 64 KiB. Each chunk gives its
  byte offset, text, total bytes, and next token. A null token marks the end.
  Without `--json`, pages print paging hints and chunks print just their text.
- **Live updates.** Subscribe to the tail with `--subscribe`. Each update
  replaces the previous page. An item's key (`source_gen`, `record_locator`,
  `part_ordinal`) stays stable as its tool result and `duration_ms` arrive. Echo
  paging and text tokens verbatim. A stale token returns `cursor_expired`, for
  example after file replacement or a Pi fork. An OpenCode row update preserves
  the paging boundary and can expire a chunk token for the old text. When routed
  with `--work <TASK>`, live subscriptions follow Task moves and emit an
  `unavailable` frame naming the Machine while it is offline.
- **Mid-turn output (`in_flight`).** Subscribed tail pages (`--subscribe`,
  without `--before`) for a live interactive Codex Session include an ephemeral
  `in_flight` overlay while a turn streams:

  ```json
  "in_flight": {
    "turn_id": "turn_8a1c",
    "items": [
      {"key": {"source_gen": "live_inc_4f2a9c10e7b31802", "record_locator": "turn_8a1c/msg_09", "part_ordinal": 0},
       "native_id": "msg_09", "at": null,
       "content": {"kind": "message", "phase": null,
                   "body": {"text": "Checking the retry helper", "total_bytes": 25, "more": null}}},
      {"key": {"source_gen": "live_inc_4f2a9c10e7b31802", "record_locator": "turn_8a1c/call_12", "part_ordinal": 0},
       "native_id": "call_12", "at": null,
       "content": {"kind": "tool", "name": "exec", "effect": "runs", "status": "running",
                   "input": {"text": "cargo test -p loopflow-execution", "total_bytes": 32, "more": null},
                   "output": {"text": "test codex_live_tap::mid_turn ... ok\n", "total_bytes": 5120, "more": null},
                   "duration_ms": null}}
    ]
  }
  ```

  `in_flight` is always present and `null` on older pages, bare one-shot reads
  without an active subscriber, headless or raw Codex Sessions, and Claude,
  Antigravity, OpenCode, and Pi Sessions. Live items use the same
  `TranscriptItem` shape (`message`, `thought`, `tool`) and `effect` rules as
  canonical rows, stay strictly in memory (never written to disk or SQLite),
  and come from a passive read-only connection to the Session's local
  `codex app-server` socket that ignores approval requests and leaves the TUI
  undisturbed if closed. Bounds are 8 items, 4 KiB per item (`more` is always
  `null`; prose and thought keep leading bytes, streaming tool output keeps
  trailing bytes, and `total_bytes` larger than the text byte length signals
  truncation), and 16 KiB total inside the 256 KiB page limit. Each live item
  disappears as its matching `native_id` flushes to `turns`; settled items hold
  for up to 2 s (or until the next turn starts) so the final reply does not
  blink before rollout flush, while disconnect, process exit, server restart
  (a new `live_<incarnation>` in `source_gen`), or an unsupported protocol
  clears `in_flight` to `null` without affecting `source_state` or canonical
  reads.
- **Partial turns and records.** If the opening of a turn is on an earlier page,
  its `key`, `started_at`, and `usage` are null. A JSONL record larger than
  16 MiB appears as `omitted_record`.
- **Source state.** `no_conversation` means the Session has no provider thread
  yet. A `read` page contains provider turns. A missing or expired source
  yields `facts_only`. An open, query, or parse failure yields `unreadable`.
  Both carry Loopflow's recorded turn facts so a live view can retain its last
  good page. [Example pages and text chunks](../tests/fixtures/dto/session_transcript.json)

Loopflow stores its own lightweight records separately from active state in
`~/.lf/history.db`: one row per provider turn (kept permanently) and 90 days of
Session history (retries, failures, provider switches), pruned hourly by the
server or on demand with `lf machine prune`.

Replay any captured request as new work (same prompt, model, and permissions,
current native login) without touching the original record:

```bash
lf replay <run-id>
```

## Live runs and health

```bash
lf session list                           # live Sessions on this Machine (OS-confirmed PIDs)
lf graph list --runs --state current      # live Graph runs
lf graph show <RUN_ID>                    # step-by-step results for any Graph run
lf machine doctor                         # installation, store, lock contention, PTYs, and stray processes
lf machine doctor --plan                  # read-only check of repository planning
```

`lf machine doctor` checks each subsystem (`ok`, `warn`, or `fail`, plus
`--json`) and lists any stray agent processes left behind after a crash so you
can inspect and stop them by PID.

## Reference

| Command | What it does |
|---|---|
| `lf session usage [--work SELECTOR] [--days N]` | Recorded token/cost usage per Session |
| `lf session usage --context` / `--weekly` | Input breakdown by source / weekly context & latency trend |
| `lf session usage --parent SESSION` | Usage of child runs issued by one Session |
| `lf session history [--work SELECTOR]` | Chronological Session activity |
| `lf [--work TASK] session transcript ID [--before TOKEN \| --more TOKEN] [--subscribe]` | Bounded recent turns, backward paging, chunked field reads, and live tail stream (routes to the Task's Machine when `--work` is given) |
| `lf session history show ID` | Inspect one Session (`--final`, `--context`, `--transcript`, `--events`, `--instructions`) |
| `lf session history search TEXT` / `lf session retention` | Search conversations / check provider retention |
| `lf replay ID` | Re-run a captured request as new work |
| `lf session list`, `lf graph list` | Live Sessions and Graph runs |
| `lf machine doctor [--plan]`, `lf machine prune` | Health audit / prune expired history and compact DBs |

`lf usage`, `lf history`, and `lf doctor` resolve to the same commands. Full
flags: [`lf session`](lf-reference.md#lf-session).

Next: [Orchestration](orchestration.md): customize Skills, compose Graphs,
loops, and human review checkpoints.
