# Telemetry

Your agents have been working: launched by hand, running Tasks, landing PRs.
This Machine keeps local records and the history it collected from rentals.
Telemetry shows what each conversation cost, what each command did, what is running, and
whether Loopflow's own records are sound. Desktop's Telemetry view shows the
same records; it keeps no copy of its own.

In **Go → Telemetry**, the usage card shows up to 30 of the latest inputs
across all repositories in the last 30 days, beside ledger health and provider retention.

Missing evidence stays missing. Usage a provider never reported reads as `-`,
never as zero, and a process with no exit record is unknown, not still running.

## Cost and context budgets

```bash
lf session usage --task LOO-12            # every Session that worked on LOO-12
lf session usage --days 0 --wave infra    # all-time usage for one Wave (default window: 30 days)
lf session usage --task LOO-12 --context  # each step's input by source, flagging over-budget items with *
lf session usage --weekly                 # weekly trend by step, harness, Task, and turn time vs. context size
```

Each row reports input, output, and cache-read tokens, cost (where the provider
reports it: Pi and OpenCode report per-turn cost; Claude, Codex and Antigravity
report tokens, plus Claude's running `total_cost_usd`; an Antigravity row
counts the conversation lf started, not its subagents'), finished streams (`FINAL`),
and any recording gaps (`GAPS`).

When a rental disappears, its inputs and provider turns still appear under
their original Work and date. An input counts the turns recorded for the
selected Work, so a Task filter leaves out turns from before the Session joined
the Task. The usage table and Desktop Task History show the Machine as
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
lf task status LOO-12 --json | jq .summary
```

Once a Task completes or is abandoned, its `summary` records how and when it
ended, the Graph it ran, how many times each loop iterated (`loop_passes`),
whether auto was on or off at the end (`auto`, `null` if never set), wall time from its first Graph run, and the
headline from its last `reflect` step. Every run in `lf session usage --json`
also carries `skill_version` (SHA-256 of the skill text) so you can compare
runs across skill edits.

## Conversation history and transcripts

```bash
lf session history --task LOO-12                              # chronological turns and outcomes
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

Loopflow stores its own records separately from active state in
`~/.lf/history.db`: one row per provider turn (kept permanently) and 90 days of
Session history (captured requests, context breakdowns, terminal receipts,
retries, failures, and provider switches), pruned hourly by the server or on
demand with `lf machine prune`. Earlier captures already on disk under
`~/.lf/runs/` remain readable.

Replay a captured request as new work (same prompt, model, and permissions,
current native login) without touching the original record:

```bash
lf replay <run-id>
```

Captured requests and `--context` / `--instructions` breakdowns follow
`history.db`'s 90-day retention (older captures still under `~/.lf/runs/`
remain readable). When a capture has been pruned or is missing, `lf session
history show <id>` reports `Replay: unavailable` and omits unavailable context
metrics rather than reporting zero, and `lf replay <run-id>` exits with an
error naming the missing capture.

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
| `lf session usage [--task\|--wave] [--days N]` | Recorded token/cost usage per Session |
| `lf session usage --context` / `--weekly` | Input breakdown by source / weekly context & latency trend |
| `lf session usage --parent SESSION` | Usage of child runs issued by one Session |
| `lf session history [--task\|--wave]` | Chronological Session activity |
| `lf session history show ID` | Inspect one Session (`--final`, `--context`, `--transcript`, `--events`, `--instructions`) |
| `lf session history search TEXT` / `lf session retention` | Search conversations / check provider retention |
| `lf replay ID` | Re-run a captured request as new work |
| `lf session list`, `lf graph list` | Live Sessions and Graph runs |
| `lf machine doctor [--plan]`, `lf machine prune` | Health audit / prune expired history and compact DBs |

`lf usage`, `lf history`, and `lf doctor` resolve to the same commands. Full
flags: [`lf session`](lf-reference.md#lf-session).

Next: [Orchestration](orchestration.md): customize Skills, compose Graphs,
loops, and human review checkpoints.
