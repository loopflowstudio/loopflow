# Telemetry

Your agents have been working: launched by hand, running Tasks, landing PRs.
This Machine keeps local turn history, transcripts collected from rentals, and
daily and hourly usage rollups synced from your other Machines over the
Personal hub channel. Telemetry shows what each conversation cost, what each
command did, what is running, and whether Loopflow's own records are sound.
Desktop's [Go → Repositories](surfaces.md#repositories) window plots these
rollups by repository for the last 24 hours, week and month.

Use `lf usage` for 30-day spend by Skill and Top Work. Desktop's **Brief**
pane shows routing spend for individual Work. Run `lf machine doctor`
(`lf doctor`) to check ledger health. Use `lf machine doctor --retention`
to check provider transcript retention.

Missing evidence stays missing. Usage a provider never reported reads as `-`,
never as zero, and a process with no exit record is unknown, not still running.

## Cost and context budgets

```bash
lf usage LOO-12                           # cross-Machine Hub spend rollup for LOO-12 and its descendants
lf usage LOO-12 --context                 # each step's input by source, with * for budget overruns
lf usage LOO-12 --days 0                  # all-time local-Machine turns under LOO-12 (prints local-Machine scope header)
lf usage session_21fe…                    # local and collected rental turns for one Session
lf usage --weekly                         # weekly trend by step, harness, Task, and turn time vs. context size
```

`lf usage [TARGET]` accepts a Work selector, Session ID, or `loopflow://` URL
positionally (defaulting to the current repository's Work tree). With a Work
target and no local window flag, `lf usage <WORK>` returns cross-Machine Hub
rollups (`WorkSpend`). Adding `--days <N>` or `--weekly` queries local-Machine
Session turns and prints an explicit local-Machine scope header so the switch
off Hub rollups is always visible. Select a subtree by ID, tracker identifier,
bare name, or a path such as `platform/sync`.

Each row reports input, output, and cache-read tokens, cost (where the provider
reports it: Pi and OpenCode report per-turn cost; Claude, Codex and Antigravity
report tokens, plus Claude's running `total_cost_usd`; an Antigravity row
counts the conversation lf started, not its subagents'), finished streams (`FINAL`),
and any recording gaps (`GAPS`).

### Cross-Machine usage rollups

Before syncing the Personal channel, each Machine summarizes its own turns from
`~/.lf/history.db` into daily (`(machine, UTC day, work, skill, agent)`) and
hourly (`(machine, UTC hour, work, skill, agent)`) rollups in a single snapshot
and sends only its own rows through the hub (including turns drained from a
rental before it returns). Hourly rollup sync requires plan protocol v5: upgrade
the Hub and every Machine together. Raw repository paths are normalized to
canonical repository IDs so local paths never leave the Machine.
Turns without a usable start time are still local evidence, but cannot go in a
daily or hourly bucket. Each `~/.lf/history.db` carries a generation ID. If you
remove the file while Loopflow is stopped, the recreated file starts a new
generation. Buckets absent from that generation keep their previously synced
spend. A Work detail combines live local history with any preserved
prior-generation local rollups and shows synced spend from other Machines as
cached. New turns in the same bucket replace that bucket's previous measurement.
A date correction within one generation retracts the old bucket when it is empty.

[Repository usage](server.md#repository-usage-and-portfolio) reads synced
rollups even when `history.db` is unavailable. If a Machine last synced before
protocol v5 or retained daily buckets from a lost history generation, its
seven-day view may lack hourly turns. Check `missing_hourly_turns` before
comparing short windows with the monthly total.

Every spend summary — subtree spend on Work detail (`WorkDetail.spend`),
Skill × Agent breakdowns (`UsageReport.skills`), top Work (`UsageReport.top_works`),
and average spend per Work (`UsageReport.average_work_cost_usd`), as well as
`Session.usage` and `TranscriptTurn.usage` (`cost_usd: null`) — uses the shared
`TokenUsage` shape (`{ input_tokens, cached_input_tokens, output_tokens, cost_usd }`),
where `input_tokens` counts all input tokens (uncached, cache reads, and cache
writes) and `cached_input_tokens` is the cache-read share. Spend summaries keep
a completeness label beside `usage`:

| `completeness` | Meaning |
|---|---|
| `complete` | Every counted turn reported a provider cost |
| `partial` | Some turns reported a cost and others (for example Codex or Antigravity) reported tokens without a cost |
| `unavailable` | No counted turn reported a cost (`usage.cost_usd` is `null`, never `$0.00`) |

Averages cover Work with recorded turns in the selected period. Unpriced
(`null`-cost) Work does not contribute to the average, and `priced_work_count`
is shown alongside `work_count`. `lf usage <selector> --json` reports
subtree spend with `usage.cost_usd: null` for Machines where no turn recorded a cost.

When a rental disappears, its inputs and provider turns still appear under
their original Work and date. An input counts the turns recorded for the
selected Work subtree. A turn stays with the Work it was recorded against
when its Session changes binding. The usage table and Desktop Task History show the Machine as
`from modal-1`, for example. An input recorded on this Machine too is counted
once, as this Machine's. `--context` reads the collected Session's copied capture
and turns.

`lf usage <session-id> --json` totals the Session’s native turns
across Machines. A turn observed again after a continuation counts once.
A single origin has an `origin_machine_id` and, for a copy, a collection time.
A Session on several Machines lists each in `origins` with its collection time.

For work sessions and workers, turn-end hooks ask the server to record each
turn from the provider's transcript; at exit, the server settles held work
sessions and catches any missed turns, while bare chats, batches, and workers
read the transcript directly without needing the server.
Raw conversations started outside `lf` are shown live without recording usage
rows.

`lf usage --context` and `lf session show ID --context` break down each step's
input into instructions, memory, scratch, goal, steers, carried conversation,
and tool output. Across all harnesses, `MEMORY` and `ASSEMBLED` include Work
memory delivered inline by the first start hook. Entries available only in
the context manifest are excluded. Check your authoring targets with
`lf memory budget` ([Context budgets](config.md#context-budgets-and-assembly)).

The `WORK` column in `lf usage` shows labels such as `LOO-12` and `platform/sync`.

### Interactive TUI turns

When you launch `claude`, `codex`, `agy`, `pi`, or `opencode` with `lf`, completed turns
appear in `lf usage` and `lf usage --weekly` while the TUI is still open.
Use `lf usage LOO-12` (or `lf usage LOO-12 --days 30` for local turns) to see
usage from Sessions launched for that Task.
If you bind a Session later, turns started before the bind count toward the
repository. Turns started at or after the bind count toward the Task. Sessions
launched without a Task or Wave count toward their repository.

The server fills in missing Work attribution at startup and hourly. You can
also run `lf machine doctor --prune` to fill it immediately. For older turns with no
recorded start, reports use the saved usage time, then the completion time.

## Finished work

`lf work ls --closed --json` lists completed and abandoned Tasks with their saved
end time and reason. Use `lf run ls --work <ID> --json` for the saved Runs and
`lf usage <ID> --days 0 --json` for recorded local usage (or `lf usage <ID> --json`
for cross-Machine Hub rollups). Each run in Session usage also carries
`skill_version` (SHA-256 of the skill text).

### PR line survival

Measure how much landed source code survives 7, 30, and 90 days after merge,
grouped by the Flow that produced it:

```text
$ lf repo survival --since 120d
as of 2026-12-25 (HEAD @ 4a1bc15)
42 PRs of 49 first-parent commits; 7 direct or not recorded as PRs on this Machine
Flow known for 34 of 42 PRs (Runs recorded here since 2026-10-15)

MEDIAN BY FLOW
FLOW                       PRS       7D        30D        90D
code                        26   84% (22)   71% (14)    — (0)
feature                      8   91% (7)    78% (5)     — (0)
(no Run on this Machine)     5   80% (5)    64% (4)   58% (2)
(no Task)                    3   76% (3)    62% (3)   55% (1)

PR     MERGED      TASK     FLOW       ADDED   EXCL    7D   30D   90D  FATE
#1972  2026-12-21  LOO-12   code         140     18     —     —     —  —
#1968  2026-12-16  LOO-11   feature      210      0   94%     —     —  built_on (7d)
#1951  2026-11-20  LOO-09   code          85    120  100%    0%     —  reverted (30d, #1954)
#1920  2026-09-18  LOO-04   —             64      0   81%   67%   61%  untouched (90d)
…

Excluded non-source added lines: 1420 total (910 lockfile · 280 generated · 160 golden · 70 fixture)
```

`lf repo survival [--since D] [--ref REF] [--json]` is strictly read-only. It
walks full first-parent Git history of `--ref` (default `HEAD`) in one pass and
never writes to Git, SQLite, or the checkout. When run on a feature or Task
branch, pass `--ref origin/main` to measure landed history without unmerged
branch commits.

- **Horizons and `as_of`.** Survival shares at 7, 30, and 90 days are measured
  from each PR's merge timestamp against `as_of` (the tip commit's timestamp).
  JSON timestamps are Unix seconds. The `days_7`, `days_30`, and `days_90`
  shares and medians range from 0 to 1. Horizons not yet
  reached print `—` (`null` in JSON) and stay out of that horizon's median. PRs
  with `0` added source lines also report `—` (`null`) for survival and fate
  while remaining in the table with their excluded-line counts.
- **PR identification and direct commits.** Squash merges ending in `(#N)`,
  merge commits starting with `Merge pull request #N`, and commits whose SHA
  matches `pull_requests.merge_commit` in `~/.lf/loopflow.db` are reported as
  PRs. Other first-parent commits still update line ownership so edits, moves,
  and reverts they introduce stay accurate, and are counted as direct commits
  in the header. Machines with different recorded merges can report different
  PR counts for the same ref.
- **Moves, reverts, and fates.** Whole-file renames and intra-commit block/line
  moves preserve original PR ownership without inflating the moving PR's added
  lines. Within a commit, matching blocks of at least two trimmed lines and
  single lines of at least 16 bytes count as moves. Repeated text can match
  even in an inverse patch, so a reverted PR can retain some lines.
  File-scoped inverse diffs catch silent reverts. Each PR's fate
  is evaluated at its longest reached horizon (`90d` → `30d` → `7d`, reported
  as `fate_horizon_days`, or `null` for a reverted PR under 7 days old):
  - `reverted`: inverse-diff reverted by a later commit up to that horizon (or
    up to the tip if younger than 7 days).
  - `rewritten`: surviving share `< 50%`.
  - `built_on`: surviving share `>= 50%` with later non-move source additions in
    a file created by the PR or within ±10 lines of a surviving line it owns.
  - `untouched`: surviving share `>= 50%` with no such follow-on additions.
- **Excluded non-source lines.** Lockfiles, generated/vendored files (paths,
  binary files, `.gitattributes` `linguist-generated`/`linguist-vendored`, and
  first-10-lines generated headers), golden/snapshot files, and
  `fixture`/`fixtures`/`testdata` directories are excluded from survival shares
  and counted separately in `EXCL` and the footer (`excluded` in JSON).
- **Flow attribution and reconciliation.** When `~/.lf/loopflow.db` exists and
  the repository is registered, Loopflow opens it read-only and joins each PR
  to its Task and that Task's latest primary Run Flow (`runs.graph`). Synced
  Tasks with no local Run group under `(no Run on this Machine)`; unmatched PRs
  group under `(no Task)`. Every PR in `pull_requests` belongs to one `by_flow`
  row, and each horizon reports `{median, prs}` over PRs in that row that
  reached the horizon with `added_lines > 0`.
- **Windowing, JSON, and absent states.** `--since` accepts a relative window
  (`7d`, `24h`, `30m`, anchored to `as_of`) or an RFC3339 timestamp; it filters
  reported PRs, commit counts, and Flow medians while still walking full
  first-parent history so survival shares match an unfiltered run. `--json`
  emits the structured `SurvivalReport`. Shallow clones warn on stderr and set
  `shallow_clone: true`. Without `~/.lf/loopflow.db` or on an unregistered
  repository, the command succeeds with all PRs under `(no Task)`. Outside Git
  or with an unknown `--ref`, it exits non-zero.

## Conversation history and transcripts

```bash
lf session ls --finished --work LOO-12                        # newest-first finished Sessions (`--limit N`, `--since D`)
lf session transcript <id>                                    # recent bounded turns; --subscribe --json streams live
lf session show <id> --final                                  # the agent's final answer
lf session show <id> --context                                # what input was assembled
lf session show <id> --transcript                             # full conversation from the provider's files
lf session show <id> --instructions                           # which skills/guidance were included and why
lf session search "cleanupPeriodDays" --since 30d             # search recent and collected conversations
lf machine doctor --retention                                 # what providers still keep and what expires next
```

On the execution Machine, Loopflow reads conversations on demand from Claude,
Codex, Pi or Antigravity files, or from OpenCode’s SQLite database. A rental’s
collecting Machine keeps the turns it saw. The same transcript command reads
them after the rental disappears. `lf session search` also searches these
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
to 64 items and 256 KiB across Claude, Codex, OpenCode, Pi, and Antigravity
without resizing held terminals.
For collected copies, use `lf session show <id> --transcript`.

Each JSON page contains `session_id`, `session`, and `conversation`. Before a
provider thread exists, `conversation` is `null`. An empty provider page for a
running headless `implement` step looks like this:

```json
{"session_id": "session_21fe…",
 "session": {"interactive": false, "title": "LOO-12 implement", "skill": "implement", "ended_at": null, "harness": "claude", "model": "opus", "model_switch": null},
 "conversation": {
   "harness": "claude",
   "agent_session_id": "0199a213",
   "retention": {"path": "/…/0199a213.jsonl", "policy": {"kind": "claude_cleanup", "days": 30, "settings": null}, "expires_after": 1799100000},
   "window": {"source_gen": "gen_a91c", "older": null, "trailing_partial": false, "source_bytes": 0, "last_written_at": 1796508000},
   "content": {"kind": "read", "turns": []}
 }}
```

Each `tool` item's `content` in `--json` carries server-classified `effect`,
required-nullable `subject`, and required-nullable `duration_ms`:

```json
{"kind": "tool", "name": "Read", "effect": "reads", "status": "completed",
 "subject": {"kind": "file", "text": "rust/loopflow-harness/src/transcript/mod.rs"},
 "input": {"text": "rust/loopflow-harness/src/transcript/mod.rs", "total_bytes": 43, "more": null},
 "output": {"text": "…", "total_bytes": 6240, "more": "v1:chunk"},
 "duration_ms": 18}
```

- **Session metadata.** `session` carries `interactive` (`false` for headless
  Flow steps and batches), `title`, required-nullable `skill` (for example
  `"implement"`, or `null` when absent), required-nullable `ended_at` (Unix
  seconds of recorded Session completion, else the agent's recorded end, or
  `null` before either is recorded), and required-nullable `harness`, `model`,
  and `model_switch` (`"live_model_switch"` when a running interactive process
  exposes its model socket and has a recorded native thread, `"restart_required"`
  when the running process must restart to change models, or `null` when the
  Session is stopped or headless). For a stopped Session with a pending
  switch, `harness` and `model` reflect the pending target. Headless Sessions
  with a recorded end no longer accept direct steers. Without `--json`,
  the heading shows the title and any distinct skill, marked **Headless** and,
  once ended, **Ended**.
- **Earlier pages.** Pass `conversation.window.older` to `--before` until it is
  `null`. At the start of a provider thread, the next page opens the preceding
  conversation.
- **Tool effect, subject, and duration.** `effect` is one of `reads`, `runs`,
  `edits`, or `other`. Unrecognized and `mcp__*` tools stay `other` rather than
  being guessed as reads or edits. On Codex, where most calls run through
  `exec`, scripts calling `tools.apply_patch` are classified as `edits` while
  other `exec` calls stay `runs`. `subject` is always present:
  `{"kind": "file" | "command" | "query" | "url", "text": "…"}` (up to 256 UTF-8 bytes
  extracted by the Machine from structured tool arguments) or `null` when
  there is no usable subject. Multi-line or long `command` subjects take the
  first non-empty line, cut on a UTF-8 character boundary at 256 bytes; long
  `file`, `query`, and `url` targets are omitted rather than shortened so a path
  or URL is never truncated into a different target. Without
  `--json`, `lf session transcript` prints the subject after `Tool <name>` when
  present. `duration_ms` is always present: integer milliseconds when measured
  (`0` is a measured 0 ms call, distinct from `null`), or `null` while the tool
  is pending or running, when timestamps are missing or skewed, or when the
  provider does not record per-tool timing (Antigravity records none and emits
  `null`). Failed tools still report `duration_ms` when measured.
- **Long text.** A field previews up to 4 KiB. Pass its `more` token to
  `--more` for successive UTF-8 chunks of up to 64 KiB. Each chunk gives its
  byte offset, text, total bytes, and next token. A null token marks the end.
  Without `--json`, pages print paging hints and chunks print just their text.
- **Live updates.** Subscribe to the tail with `--subscribe`. Each update
  replaces the previous page, including when a headless Session ends and
  `session.ended_at` becomes non-null. While `window.trailing_partial` is `true`,
  the active turn stays `running` rather than switching to `ended`, so a
  completed state never arrives ahead of a half-written final record. An item's
  key (`source_gen`, `record_locator`, `part_ordinal`) stays stable as its tool
  result and `duration_ms` arrive. Echo
  paging and text tokens verbatim. A stale token returns `cursor_expired`, for
  example after file replacement or a Pi fork. An OpenCode row update preserves
  the paging boundary and can expire a chunk token for the old text. When routed
  with `--work <TASK>`, live subscriptions follow Task moves and emit an
  `unavailable` frame naming the Machine while it is offline.
- **Partial turns, provenance, and records.** If the opening of a turn is on an
  earlier page, its `key`, `started_at`, `usage`, and `provenance` are null.
  Each turn carries
  required-nullable `provenance` (`{"kind": "retried", "step": "…", "reason": "…"}`
  for a retry after a step failure, `{"kind": "continued"}` for an automatic
  continuation, or `null` for an ordinary turn; replaces `continuation`). A
  headless Session's first turn carries retry provenance when the preceding
  step failed at the same node in the same Run. A JSONL record larger than
  16 MiB appears as `omitted_record`.
- **Turn-boundary checkout snapshots.** For interactive and headless Sessions
  across `claude`, `codex`, `opencode`, `pi`, and `agy`, Loopflow captures
  non-destructive checkout snapshots at turn start and end under local hidden
  Git refs (`refs/lf/turns/<session_id>/<seq>`), using a temporary index
  excluding `.lf/` so `git status` and the working index stay unchanged. Each
  capture retains the newest 64 refs per Session and prunes turn refs older than
  14 days. Non-Git directories, missing checkouts, or checkouts exceeding the
  untracked budget (>500 files, >2 MiB for one file, or >16 MiB total) record a
  `missed_reason` without capturing checkout files. For a missing or non-Git
  checkout, Loopflow stores the receipt in the Machine’s local
  `turn-snapshot-misses.git`.
- **Conversation and content.** `conversation.harness` is `null` when the
  thread's provider was never recorded. In `conversation.content`, a `read`
  carries provider turns. A missing or expired source yields `facts_only`.
  An unknown provider or an open, query, or parse failure yields `unreadable`.
  Both fallback kinds carry a `reason` and recorded turn `facts`.
  [Example pages and text chunks](../tests/fixtures/dto/session_transcript.json)

Loopflow permanently records provider turns in `~/.lf/history.db`. Session
history (retries, failures, provider switches) and request captures share the
[Machine's retention window](config.md#loopflow-history-retention), which
defaults to 90 days.

Resumable Session inputs live in the main store separately from `history.db`, so
deleting or locking `history.db` degrades missing live usage to `null` (never `0`)
without blocking Session resume, Run admission, checkpoints, or steers, and
recreating `history.db` preserves prior synced daily and hourly rollups under their earlier
generation instead of zeroing them out.

Replay any captured request as new work (same prompt, model, and permissions,
current native login) without touching the original record:

```bash
lf session replay <run-id>
```

## Live runs and health

```bash
lf session ls            # live Sessions on this Machine (OS-confirmed PIDs)
lf run ls                # active and recent Runs (`--work W`, `--current`, `--limit N`)
lf run show <RUN_ID>     # step-by-step results, session_id, exit_code, and error
lf machine doctor             # installation, store, Loopflow history policy, lock contention, PTYs, and stray processes
lf machine doctor --plan      # read-only check of repository planning
lf machine doctor --retention # what providers (Claude, Codex, OpenCode, Pi) still keep in their native transcripts
lf machine doctor --disk      # read-only Loopflow disk accounting and prune preview
lf machine doctor --prune     # reclaim expired Loopflow history, captures, stale Home files, and abandoned worktrees
```

`lf machine doctor` checks each subsystem (`ok`, `warn`, or `fail`, plus
`--json`) and lists any stray agent processes left behind after a crash so you
can inspect and stop them by PID. See [disk cleanup](troubleshooting.md#disk-filling-up-stale-worktrees-and-branches)
for the files and worktrees covered by `--prune`.

## Reference

| Command | What it does |
|---|---|
| `lf usage [TARGET] [--days N]` | Cross-Machine Hub rollups for Work, native turns for a Session, or local-Machine turns with `--days` |
| `lf usage [TARGET] --context` / `--weekly` / `--binds` | Input breakdown by source / weekly context & latency trend / bind attribution |
| `lf usage --parent SESSION` | Usage of child runs issued by one Session |
| `lf memory budget [--work SELECTOR]` | Active memory and scratch against authoring budgets |
| `lf repo survival [--since D] [--ref REF]` | Merged-PR source line survival at 7, 30, and 90 days, fates, and per-Flow medians |
| `lf session ls --finished [--work SELECTOR] [--since D] [--limit N]` | Newest-first finished Sessions |
| `lf [--work TASK] session transcript ID [--before TOKEN \| --more TOKEN] [--subscribe]` | Bounded recent turns, backward paging, chunked field reads, and live tail stream (routes to the Task's Machine when `--work` is given) |
| `lf session show ID` | Inspect a live, dormant, finished, or copied Session (`--final`, `--input`, `--context`, `--transcript`, `--instructions`) |
| `lf session search TEXT [--since D] [--work SELECTOR]` | Search recorded and collected conversations |
| `lf session ls`, `lf run ls` | Live Sessions and recent Runs |
| `lf machine doctor [--plan\|--retention\|--disk\|--prune]` | Health audit, provider transcript retention, read-only Loopflow disk accounting, or reclaim expired history, Home files, and abandoned worktrees |

`lf doctor` resolves to `lf machine doctor`. Full flags:
[`lf session`](lf-reference.md#lf-session).

Next: [Orchestration](orchestration.md): customize Skills, compose Flows,
loops, and human review checkpoints.
