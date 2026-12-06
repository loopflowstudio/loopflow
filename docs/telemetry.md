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

`lf work status <selector>` sums costs recorded on this Machine for the
selected Work and its descendants. The `spend_usd` field is `null` when
no turn recorded a cost.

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
lf session transcript session_21fe… --json                    # newest bounded page (≤64 items, ≤256 KiB)
lf session transcript session_21fe… --before <older> --json   # previous page (crosses earlier provider threads)
lf session transcript session_21fe… --more <token> --json     # next 64 KiB chunk of a cut body or tool output
lf session transcript session_21fe… --subscribe --json        # stream live tail updates as NDJSON
```

```json
{
  "session_id": "session_21fe…",
  "harness": "claude",
  "agent_session_id": "0199a213-81c0…",
  "source_state": {"kind": "read"},
  "retention": {
    "path": "/Users/…/.claude/projects/…/0199a213.jsonl",
    "policy": {"kind": "claude_cleanup", "days": 30, "settings": null},
    "expires_after": 1799100000
  },
  "window": {
    "source_gen": "gen_a91c…",
    "older": "v1:…",
    "trailing_partial": false,
    "source_bytes": 148200,
    "last_written_at": 1796508000
  },
  "turns": [
    {
      "key": {"source_gen": "gen_a91c…", "record_locator": "142100:612", "part_ordinal": 0},
      "id": "turn_42",
      "state": "ended",
      "started_at": "2026-12-05T18:10:04Z",
      "ended_at": "2026-12-05T18:10:19Z",
      "model": "claude-opus-5-5",
      "usage": {"input_tokens": 41200, "cached_input_tokens": 38000, "output_tokens": 1100},
      "continuation": false,
      "items": [
        {
          "key": {"source_gen": "gen_a91c…", "record_locator": "142100:612", "part_ordinal": 0},
          "native_id": "msg_01…",
          "at": "2026-12-05T18:10:04Z",
          "content": {
            "kind": "request",
            "from": "person",
            "body": {"text": "Check why the retry test flaked", "total_bytes": 31, "more": null}
          }
        },
        {
          "key": {"source_gen": "gen_a91c…", "record_locator": "142712:9480", "part_ordinal": 0},
          "native_id": "toolu_01…",
          "at": "2026-12-05T18:10:06Z",
          "content": {
            "kind": "tool",
            "name": "Bash",
            "status": "completed",
            "input": {"text": "{\"command\":\"cargo test retry\"}", "total_bytes": 30, "more": null},
            "output": {"text": "running 12 tests…", "total_bytes": 9120, "more": "v1:…"}
          }
        }
      ]
    }
  ]
}
```

`lf session transcript` reads the same provider stores read-only across Claude,
Codex, OpenCode, Pi, and Antigravity, while bounding every page to 64 items and
256 KiB and trimming long text fields to 4 KiB UTF-8 previews. Use the Loopflow
Session ID on the Machine that recorded it. For collected copies, use
`lf session history show <id> --transcript`.

- **Paging and chunks.** Pass `window.older` to `--before` to walk backward;
  when a page reaches a thread's first record, `older` continues into the
  Session's earlier provider conversation (with that conversation's `harness`
  and `agent_session_id` on the page) and is `null` only at the earliest
  conversation's start. Pass any non-null `more` token to `--more` to read the
  remaining text in 64 KiB UTF-8 chunks (`{"offset", "text", "total_bytes",
  "more"}`) until `more` is `null`. Both tokens are opaque server strings and
  fail with `cursor_expired` if their source generation or record no longer
  matches, for example after replacing the file or forking a Pi branch.
  Without `--json`, the page prints turns and any paging hints, while
  `--more` writes just the chunk text.
  In OpenCode, updating a tool result in place preserves its item key and
  paging boundary but can expire a chunk token for the old text.
  `--subscribe` streams live tail updates and cannot be combined with `--before`
  or `--more`.
- **Stable keys and partial turns.** Each item's composite `key`
  (`source_gen`, `record_locator`, `part_ordinal`) stays stable while a pending
  tool call resolves in place. When a turn began before the page window, the
  page's first turn carries `"key": null`, `"started_at": null`, and
  `"usage": null` rather than partial token totals; walk `window.older` to read
  its opening items. Single JSONL records above 16 MiB appear as
  `omitted_record` instead of disappearing.
- **Explicit source state.** `source_state` distinguishes `no_conversation`,
  `read`, `facts_only` (missing or expired provider files, carrying Loopflow's
  recorded turn `facts`), and `unreadable` (open, query, or parse failure,
  carrying recorded `facts` so live views can keep their last good page).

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
| `lf session transcript ID [--before TOKEN \| --more TOKEN] [--subscribe]` | Bounded recent turns, backward paging, chunked field reads, and live tail stream |
| `lf session history show ID` | Inspect one Session (`--final`, `--context`, `--transcript`, `--events`, `--instructions`) |
| `lf session history search TEXT` / `lf session retention` | Search conversations / check provider retention |
| `lf replay ID` | Re-run a captured request as new work |
| `lf session list`, `lf graph list` | Live Sessions and Graph runs |
| `lf machine doctor [--plan]`, `lf machine prune` | Health audit / prune expired history and compact DBs |

`lf usage`, `lf history`, and `lf doctor` resolve to the same commands. Full
flags: [`lf session`](lf-reference.md#lf-session).

Next: [Orchestration](orchestration.md): customize Skills, compose Graphs,
loops, and human review checkpoints.
