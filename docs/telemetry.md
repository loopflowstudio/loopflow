# Telemetry

Your agents have been working: launched by hand, running Tasks, landing PRs.
This Machine keeps local turn history, transcripts collected from rentals, and
hourly usage rollups synced from your other Machines over the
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
`~/.lf/history.db` into UTC hourly rollups (`(machine, UTC hour, work, skill, agent)`)
in a single snapshot and sends only its own rows through the hub (including turns
drained from a rental before it returns). Hourly-only rollup sync requires plan
protocol v7: upgrade the Hub and every Machine together. Raw repository paths
are normalized to canonical repository IDs so local paths never leave the Machine.
Turns without a usable start time are still local evidence, but cannot go in an
hourly bucket. Each `~/.lf/history.db` carries a generation ID. If you
remove the file while Loopflow is stopped, the recreated file starts a new
generation. Hourly buckets absent from that generation keep their previously
synced spend. A Work detail combines live local history with any preserved
prior-generation local rollups and shows synced spend from other Machines as
cached. New turns in the same hour replace that bucket's previous measurement.
A timestamp correction within one generation retracts the old bucket when it is empty.

[Repository usage](server.md#repositories-and-usage) reads synced hourly
rollups even when `history.db` is unavailable, deriving the 24-hour, 7-day,
and 30-day windows from the same hourly buckets.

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

Run `lf repo survival [--since D] [--ref REF] [--json]` to measure the share
of each PR’s added source lines that survive 7, 30, and 90 days after merge.
Use `--ref origin/main` to leave unmerged branch commits out of the report.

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

The report reads first-parent history through the selected tip (default
`HEAD`). The tip timestamp sets `as_of` and anchors relative windows such as
`7d`, `24h`, or `30m`. An RFC3339 start also works. `--since` filters the
tables and commit counts after tracking the full history. Shallow clones
produce a warning and set `shallow_clone: true`.

**Reading the tables.** Parentheses beside each median count PRs with a
measured share. A dash (`null` in JSON) means the horizon hasn’t arrived or
the PR added no source lines. JSON uses Unix seconds and shares from 0 to 1.
`EXCL` counts additions to lockfiles, goldens, snapshots, fixtures
(`fixture`, `fixtures`, `testdata`), and generated or vendored files identified
by path, binary status, the first ten lines, or the checkout’s current
`linguist-generated` and `linguist-vendored` attributes.

**Moves and fate.** Renames preserve credit. Within one commit, matching
blocks of two or more trimmed lines and individual lines of at least 16
trimmed bytes also keep their original owner. Repeated text can match even
in an inverse patch, so a reverted PR can retain some lines.

Fate reflects the longest reached horizon (`fate_horizon_days`).

- `reverted` means a later commit reversed the change in the affected files
  by that horizon. Before day 7, the report checks through the tip and leaves
  the horizon null. Other fates require a measured share.
- `rewritten` means fewer than half the added lines survived.
- With at least half surviving, `built_on` means a later commit added new
  lines in a file the PR created or within ten lines of a surviving PR line.
  Otherwise the report shows `untouched`.

**PR and Flow coverage.** Loopflow recognizes subjects ending in `(#N)` or
starting with `Merge pull request #N`. For registered repositories it also
reads recorded merge SHAs from the local store, so PR counts can vary by
Machine. Other commits still affect survival and count as direct commits.

Each PR belongs to one Flow row based on its Task’s latest primary Run here.
Linked Tasks without a local Run appear under `(no Run on this Machine)`.
Unmatched PRs appear under `(no Task)`, including all PRs when the repository
is unregistered or the store is absent. The command opens an existing store
read-only and never creates one.

## Conversation history and transcripts

```bash
lf session ls --finished --work LOO-12                        # newest-first finished Sessions (`--limit N`, `--since D`)
lf session transcript <id>                                    # recent bounded turns (local or collected); --subscribe --json streams live
lf session show <id> --final                                  # the agent's final answer
lf session show <id> --context                                # what input was assembled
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
lf session transcript session_21fe…                                # newest bounded page in plain text
lf session transcript session_21fe… --json                         # newest bounded page (≤64 items, ≤256 KiB)
lf session transcript session_21fe… --before <older> --json        # previous page (crosses earlier provider threads)
lf session transcript session_21fe… --more <token> --json          # next 64 KiB chunk of a cut body or tool output
lf session transcript session_21fe… --subscribe --json             # stream live tail updates as NDJSON
lf --work LOO-12 session transcript session_21fe… --subscribe --json  # route to whichever Machine runs LOO-12
```

```text
$ lf session transcript session_21fe…
session_21fe… · claude 0199a213
  ~/.claude/projects/…/0199a213.jsonl
  Kept by claude until after 2027-01-25 · Claude removes conversations idle 30 days (default); set cleanupPeriodDays in its settings.json to keep more

Turn · ended
Request: Keep the retry budget at 3
Tool Read rust/loopflow-harness/src/transcript/mod.rs · completed
Input: rust/loopflow-harness/src/transcript/mod.rs
Reply: Updated the retry cap to 3 and added a unit test.

Older · lf session transcript session_21fe… --before s1:…
```

Use the Loopflow Session ID on the Machine that recorded it, or pass
`--work <TASK>` to route through the Machine running that Task. Pages hold up
to 64 items and 256 KiB across Claude, Codex, OpenCode, Pi, and Antigravity
without resizing held terminals.
The same command reads collected rental copies after a rental disappears, using
the same bounded page and chunk limits. If a Session has both a local record
and a collected copy (for example, a rental Session continued locally), the
local record wins.

Each JSON page contains `session_id`, `session`, and `conversation`. Before a
provider thread exists, `conversation` is `null`. An empty provider page for a
running headless `implement` step looks like this:

```json
{"session_id": "session_21fe…",
 "session": {"interactive": false, "title": "LOO-12 implement", "skill": "implement", "ended_at": null, "agent": {"harness": "claude", "model": "opus", "harness_label": "Claude", "label": "Claude · opus"}, "model_switch": null},
 "conversation": {
   "harness": "claude",
   "agent_session_id": "0199a213",
   "retention": {"path": "/…/0199a213.jsonl", "policy": {"kind": "claude_cleanup", "days": 30, "settings": null}, "expires_after": 1799100000},
   "window": {"source_gen": "gen_a91c", "older": null, "trailing_partial": false, "source_bytes": 0, "last_written_at": 1796508000},
   "content": {"kind": "read", "turns": []}
 }}
```

Each `tool` item's `content` in `--json` carries server-classified `effect`,
required-nullable `subject`, required-nullable `working_directory`, and
required-nullable `duration_ms`:

```json
{"kind": "tool", "name": "Read", "effect": "reads", "status": "completed",
 "subject": {"kind": "file", "text": "rust/loopflow-harness/src/transcript/mod.rs"},
 "working_directory": null,
 "input": {"text": "rust/loopflow-harness/src/transcript/mod.rs", "total_bytes": 43, "more": null},
 "output": {"text": "…", "total_bytes": 6240, "more": "v1:chunk"},
 "duration_ms": 18}
```

- **Session metadata.** `session` carries `interactive` (`false` for headless
  Flow steps and batches), `title`, required-nullable `skill` (for example
  `"implement"`, or `null` when absent), required-nullable `ended_at` (Unix
  seconds of recorded Session completion, else the agent's recorded end, or
  `null` before either is recorded), and required-nullable `agent`
  (`HarnessModel` carrying `harness`, required-nullable `model`,
  `harness_label`, and `label`, or `null` when no harness is recorded) and
  `model_switch` (`"live_model_switch"` when a running interactive process
  exposes its model socket and has a recorded native thread, `"restart_required"`
  when the running process must restart to change models, or `null` when the
  Session is stopped or headless). For a stopped Session with a pending
  switch, `agent` reflects the pending target. Headless Sessions
  with a recorded end no longer accept direct steers. Without `--json`,
  the heading shows the title and any distinct skill, marked **Headless** and,
  once ended, **Ended**.
- **Earlier pages.** Pass `conversation.window.older` to `--before` until it is
  `null`. At the start of a provider thread, the next page opens the preceding
  conversation.
- **Tool effect and subject.** `effect` is one of `reads`, `runs`,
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
  present.
- **Working directory.** For `runs` tools, `working_directory` combines the
  recorded base (`workdir`, `cwd`, `Cwd`, `working_directory`, `workingDirectory`,
  or Claude’s record `cwd`) with one leading literal `cd` followed by `&&` or `;`.
  With a base of `/repo`, `cd swift && swift test` reports `"/repo/swift"`.
  Without a base it reports `"swift"`. Later `cd` commands are ignored.
  The field is `null` for other tool effects, unknown directories, paths over
  1024 UTF-8 bytes, and unsupported targets such as `$VAR`, `~`, `-`, and globs.
- **Duration.** `duration_ms` reports integer milliseconds when measured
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
  Both fallback kinds carry a `reason` and recorded turn `facts`. Without
  `--json`, pages print the provider file path when present, the keep-until
  date and policy when `expires_after` is set, and Claude's
  `cleanupPeriodDays` guidance when an expired Claude conversation falls back
  to `facts_only`. Plain-text `lf session show <id> --history` renders the
  newest bounded transcript page with the same `--before` hint when older turns
  exist.
  [Example pages and text chunks](../tests/fixtures/dto/session_transcript.json)
- **Collected rental copies.** A copy collected from a disappeared rental uses
  the same `SessionTranscriptPage` shape (`retention.path` is `null`,
  `retention.policy` is `{"kind": "kept"}`, `window.last_written_at` is the
  collection timestamp, and `session.model_switch` is `null`). `--before` walks
  earlier pages and earlier collected threads, and `--more` expands cut text.
  If turns were collected without transcript text, `conversation.content` is
  `facts_only` (`No transcript text was collected from <origin>`); if neither
  turns nor transcript text were collected, `conversation` is `null`. A newer
  rental collection expires earlier cursors with `cursor_expired`. For a
  collected copy's origin Machine and collection time, read `session.origin`
  and `copied_at` from `lf session show <id> --history --json`, or
  `origin_machine_id` and `collected_at` from `lf usage <id> --json`.
  Search hits include the origin Machine only.

Loopflow permanently records provider turns in `~/.lf/history.db`. Session
history (retries, failures, provider switches) and request captures share the
[Machine's retention window](config.md#loopflow-history-retention), which
defaults to 90 days.

Resumable Session inputs live in the main store separately from `history.db`, so
deleting or locking `history.db` degrades missing live usage to `null` (never `0`)
without blocking Session resume, Run admission, checkpoints, or steers, and
recreating `history.db` preserves prior synced hourly rollups under their earlier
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
lf machine doctor             # installation, store, Loopflow history policy, disk footprint, lock contention, PTYs, and stray processes
lf machine doctor --plan      # read-only check of repository planning
lf machine doctor --retention # what providers (Claude, Codex, OpenCode, Pi) still keep in their native transcripts
lf machine doctor --disk      # read-only Loopflow disk accounting and prune preview
lf machine doctor --prune     # reclaim expired Loopflow history, captures, stale Home files, and abandoned worktrees
```

`lf machine doctor` checks each subsystem (`ok`, `warn`, or `fail`, plus
`--json`) and lists any stray agent processes left behind after a crash so you
can inspect and stop them by PID.

The `footprint` check reports Loopflow's allocated on-disk size across five
buckets — store (`loopflow.db` and `history.db`), WAL sidecars, migration
backups, Session captures, and installed binaries — without opening or copying
SQLite. Checkouts and build output under `workspaces/` are excluded to keep
`lf doctor` fast; use `lf machine doctor --disk` for the full Home and worktree
breakdown, and `lf machine doctor --prune` to reclaim expired captures and old
backups.

```text
$ lf machine doctor --json | jq '{footprint, check: (.checks[] | select(.name == "footprint"))}'
{
  "footprint": {
    "store_bytes": 290455552,
    "wal_bytes": 44040192,
    "migration_backups_bytes": 221249536,
    "captures_bytes": 416284672,
    "binaries_bytes": 517996544,
    "total_bytes": 1490026496,
    "warning_threshold_bytes": 10737418240,
    "truncated": false,
    "unreadable_paths": 0
  },
  "check": {
    "name": "footprint",
    "status": "ok",
    "detail": "1421.0 MiB of a 10 GiB limit: store 277.0 MiB, WAL 42.0 MiB, migration backups 211.0 MiB, Session captures 397.0 MiB, binaries 494.0 MiB. Checkouts and build output are not counted: lf doctor --disk."
  }
}
```

`footprint` warns (exits `0`) when total allocated bytes exceed `10 GiB`, when
the capture walk hits its scan budget (`200,000` entries or `2 s`), or when any
path cannot be read. On APFS, cloned files report their full allocated blocks.
See [disk cleanup](troubleshooting.md#disk-filling-up-stale-worktrees-and-branches)
for bucket paths, `--disk` accounting, and what `--prune` removes.

## Reference

| Command | What it does |
|---|---|
| `lf usage [TARGET] [--days N]` | Cross-Machine Hub rollups for Work, native turns for a Session, or local-Machine turns with `--days` |
| `lf usage [TARGET] --context` / `--weekly` / `--binds` | Input breakdown by source / weekly context & latency trend / bind attribution |
| `lf usage --parent SESSION` | Usage of child runs issued by one Session |
| `lf memory budget [--work SELECTOR]` | Active memory and scratch against authoring budgets |
| `lf repo survival [--since D] [--ref REF]` | Merged-PR source line survival at 7, 30, and 90 days, fates, and per-Flow medians |
| `lf session ls --finished [--work SELECTOR] [--since D] [--limit N]` | Newest-first finished Sessions |
| `lf [--work TASK] session transcript ID [--before TOKEN \| --more TOKEN] [--subscribe]` | Bounded recent turns (local or collected), backward paging, chunked field reads, and live tail stream (routes to the Task's Machine when `--work` is given) |
| `lf session show ID` | Inspect a live, dormant, finished, or copied Session (`--final`, `--input`, `--context`, `--instructions`) |
| `lf session search TEXT [--since D] [--work SELECTOR]` | Search recorded and collected conversations |
| `lf session ls`, `lf run ls` | Live Sessions and recent Runs |
| `lf machine doctor [--plan\|--retention\|--disk\|--prune]` | Health audit, provider transcript retention, read-only Loopflow disk accounting, or reclaim expired history, Home files, and abandoned worktrees |

`lf doctor` resolves to `lf machine doctor`. Full flags:
[`lf session`](lf-reference.md#lf-session).

Next: [Orchestration](orchestration.md): customize Skills, compose Flows,
loops, and human review checkpoints.
