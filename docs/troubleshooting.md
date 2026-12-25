# Troubleshooting

Something stopped. Three questions, in order: what survived, what went wrong,
what to run next. Every command here is complete and runnable as written.

## 1. What survived

A crash, a reboot or a closed terminal loses less than it looks like.

| Survives | Where it lives | Resume with |
|---|---|---|
| Conversations (interactive & headless) | `~/.lf/loopflow.db`, `~/.lf/history.db`, and native provider transcripts | `lf resume <ID>` or `lf resume <SESSION>` |
| Task worktree, branch, PR, and thread | Under `~/.lf/workspaces/` (or `workspaces_dir`, and existing paths) and on GitHub/tracker | `lf run <ID>` |
| Task work sessions and runs | The server restarts conversations of attended manual Tasks after crashes. Interrupted or paused runs stay stopped. | `lf work show <ID>` |
| Stopped Runs | Recorded as history with per-step outcomes, exit codes, and errors | `lf run ls --work <ID>` · `lf run show <RUN_ID>` |
| Uncommitted files | In the worktree (`lf worktree prune` saves unpushed work to `refs/lf/pruned/…` first) | `lf worktree ls` |
| Working notes (`.lf/scratch/`) | In the worktree and, with backup enabled, in `refs/lf/scratch/<branch>` on `origin` after an `lf` branch push | `lf worktree create --work <ID>` or `lf worktree create <name>` |

## 2. Diagnose what happened

```bash
lf doctor                                    # installation, store, history policy, lock contention, PTYs, stray processes, disk
lf doctor --disk                             # read-only Loopflow disk accounting and prune preview
lf server status --diagnostics --json        # server threads, SQLite opens, spawns, and held facts
lf work show <ID>                            # saved plan and local execution (with active run_id)
lf run show <RUN_ID>                         # per-step outcomes, session_id, exit_code, and error
lf session show <SESSION_ID> --final         # agent's final output
lf session ls                                # live conversations
lf machine state --json                      # primary Runs and Workspaces across registered Machines
```

## 3. Common fixes

| Symptom | Command |
|---|---|
| Task is waiting for your input | `lf resume <ID>` |
| Run is heading the wrong way | `lf steer <ID> "address the latest feedback"` |
| Need to stop it right now | `lf run pause <RUN_ID> --stop` |
| Need to hold the Flow and keep talking to the Task | `lf run pause <RUN_ID>` (`lf run <ID>` to resume) |
| Stopped at a failed step, ready to retry | `lf run <ID>` |
| Need to redo an earlier step | `lf run <ID> --from <step>` |

## A Task stopped advancing

**Symptom:** the Task is not done, but nothing is moving, or its agent
exited.

```bash
lf work show <ID>
lf usage <ID> --days 0 --json                  # every local Session input the Task ever made
lf session ls --work <ID>
```

Dirty files under a live Flow are ongoing progress. An idle Task Run does not
prove helper Sessions are idle, and a finished launcher does not prove its
interactive Session closed: check Sessions separately.

`lf run pause <RUN_ID> --stop` stops a running Flow. An agent step and jobs in
its worker’s OS session exit. A command already in progress finishes, then the
run exits 130. If nothing is running, stop reports that.

`lf run pause <RUN_ID>` holds off new Runs and worker recovery until the next
explicit run. The conversation stays available. If status still reads `Pausing`
after an interrupted cleanup, repeat the pause command. See
[Pause a Task](work.md#pause-a-task).

If the Task's worktree never finished being created, status keeps the Task and
names the exact path and branch to restore before launching.

## The Task is idle, but waiting on something

Read the Run's state separately from Work ownership (`lf work claim`,
`lf work unassign`). Start by finding the primary Run and Workspace on this
Machine. The Work brief and comments are still available when nothing is live.

```bash
lf work show WORK
lf machine state --json
lf run show RUN_ID --json
```

Resolve the named fact: open the conversation, inspect the child, repair CI,
merge. There is no run slot or PR-limit counter to clear.

## Doctor reports a failure

```bash
lf doctor --json
```

Doctor checks installation selection, store compatibility, Loopflow history
retention, stray processes, and disk health separately. It reads storage
without initializing it or applying migrations, so an incompatible store still
reports which Sessions and runs it can read. Default `lf doctor` skips the full
`workspaces/` walk to stay fast; run `lf doctor --disk` for per-directory and
per-worktree byte accounting, or `lf doctor --retention` for provider transcript
retention. The `history` check reports the active `history.retention_days`
policy (default `90`, `0` keeps forever) and warns if `~/.lf/config.yaml` is
unreadable or expired history has not been pruned. The `disk` check still runs
when the store cannot open and warns without failing the command.

If `lf doctor` reports that the store requires a newer reader, keep
`loopflow.db` and run `lf install` to get a compatible build. The `store`
check names the required migration and, when recorded, the build that last
migrated the database.

Binary freshness compares against locally cached `origin/main`, without
fetching. That reference may be stale, and merged source may be newer than the
stable release. `lf install` installs that stable release; Doctor
itself installs nothing.

Contention reads the last day of `logs/lf.log`: `database is locked` failures
and any write that held the store lock for 3 s or more, grouped by the lf
binary that logged them, with the holder's pids and the function that held the
lock. Lines from binaries older than this check group as `unidentified (older lf)`.

## Desktop cannot connect

```bash
lf server status   # readiness, socket, build, and connection error
lf doctor          # installation and store health
```

- **Reconnecting… / Session unavailable**: agents run in a separate
  `lf holder run` process, so they keep working while the server restarts. Keep
  the pane open. If it stays paused, see [Desktop reconnect](sessions.md#name-bind-and-desktop-reconnect).
- **Disabled background access**: re-enable Loopflow in macOS System Settings
  (or the Linux user service).
- **This Loopflow (…) can't read what the server (…) sent**: the app and the
  server are different builds. Run `lf install` (do not start a second
  `lf server run` by hand).
- **Remote Machine runs a different build or protocol revision.** Run
  `lf machine update <name>` or [match the remote build here](ops.md#keep-remote-machines-on-the-same-build).

## "Loopflow server is not running"

```bash
lf install server
lf server status
```

Task/Wave launches and Desktop shells require the local server (plain `lf`,
`lf <skill>`, and standalone Flows via `lf flow run` do not). For a remote Machine, run
`lf --machine <machine> install server`.

If `lf install` reports that Loopflow was updated but its server is
unavailable, the new build is already selected. Check `lf server status`,
fix the reported startup error, and run `lf install server`. For an
interrupted update, run `lf install` to finish recovery.

## Rate limits and usage refusals

Headless Claude and Codex runs retry transient failures on the same agent
after 2, 5, 15, and 30 seconds, then move to the next configured agent. Pi,
OpenCode, and Antigravity handle their own upstream retries. If the last agent
exhausts its transient retries, the step stops.

In a Flow step, a usage limit or revoked login on any harness waits 1 minute,
then 5 minutes, retrying the same agent in a fresh process with the Machine's
current login (once per provider) before moving on.

Loopflow classifies a Codex failure as a usage limit when Codex reports an
explicit usage or spend error, or when the turn fails without a typed cause
and an observed usage window is at 100%. A usage-window update alone leaves
the turn running.

For each retry, fallback, wait, or stop, `~/.lf/logs/lf.log` records the
classification and the provider's sanitized error. Waits and fallbacks also
print the evidence in the step log.

```text
codex: provider_usage_limit: You’ve hit your usage limit. Try again at Dec 12th, 2026 5:29 AM.
Waiting until 8:14 AM before trying again
codex:gpt-6.2-astra: provider usage limit after 2 retries (provider_usage_limit: You’ve hit your usage limit. Try again at Dec 12th, 2026 5:29 AM.); continuing on claude:fable
codex:gpt-6.2-astra: provider transport after 4 retries (provider_transport: stream disconnected before completion); continuing on claude:fable
```

`lf machine auth ls` shows recorded refusals. Moves after
transient retries appear in the Run log and `~/.lf/logs/lf.log` without marking the Machine refused.

| Error prefix | Meaning | Flow step behavior |
|---|---|---|
| `provider_usage_limit:` | Account usage or spend limit reached (replaces `provider_rate_limited:`, which may still appear in earlier records) | Waits 1, then 5 minutes and retries the same agent in a fresh process (once per provider), then moves to the next agent; if all entries are spent, waits 5, 15, 30, and 60 minutes retrying from the first entry |
| `provider_model_unavailable:` | Model unsupported or misspelled | Moves to next `agents` entry |
| `provider_credential_invalidated:` | Login revoked or unrefreshable | Waits 1, then 5 minutes and retries the same agent in a fresh process (once per provider), then skips to the next provider (or stops with sign-in advice); a provider already signed out before launch skips immediately without waiting |
| `provider_rate_limit:` | Transient request rate limit (e.g. HTTP 429) | Retries, then moves on |
| `provider_capacity:` | Provider overloaded or capacity unavailable | Retries, then moves on |
| `provider_unavailable:` | Temporary server error (5xx) | Retries, then moves on |
| `provider_transport:`, `codex_disconnected:` | Connection dropped. Codex socket, initialize, and thread start or resume timeouts also count as transport failures and show their own diagnostic. | Retries, then moves on |
| `codex_typed_error:` | Codex named a cause that does not route to another attempt (for example a bad request or HTTP 401) | Stops with Codex's error |
| `codex_error:`, `opencode_error:`, `agy_error:` | Untyped provider error | Codex prose can identify a disconnect or another known failure, but never a usage limit. OpenCode's "Insufficient balance" or Antigravity's "exhausted your quota" counts as a usage limit (waits 1, then 5 minutes before moving on); an unrecognized error stops the step |

An explicit Codex startup rejection stops with the error from the rejected
request.

```bash
lf set --global agents claude,codex
lf config show --skill qa --explain
```

If credentials expired or an account hit its limit, signing in again or
switching the native login on the execution Machine picks up automatically on
the next retry while a step is waiting; if the step has already stopped,
continue with `lf run <ID>`. See [Native authentication](subscriptions.md).

## Agent not found

```bash
npm install -g @anthropic-ai/claude-code && claude
```

With multiple harnesses installed and no default set, run
`lf set --global default_agent claude` (or `lf set --global agents claude,codex`).
For OpenCode, install OpenCode 2+ (`npm install -g @opencode/cli`). For
Antigravity, `brew install --cask antigravity-cli`.

## Antigravity asks "Run this command?" for `lf`

Only under `yolo: false`: in a conversation you attend, `agy` then sandboxes
commands away from `~/.lf`, so `lf` fails inside it with "Operation not
permitted" and `agy` asks to run it outside. Answer `2` to allow `lf` for the
conversation, or launch with `--yolo`:

```bash
lf -a agy --yolo implement
```

Headless steps (`lf run`, `lf -b`) are not sandboxed.

## Claude refuses to skip permissions

Claude exits at launch with `--dangerously-skip-permissions cannot be used with
root/sudo privileges`, or says bypass mode is disabled by your organization's
managed settings. lf asks Claude to skip prompts by default, and Claude refuses
as root or under a managed `disableBypassPermissionsMode`.

```bash
LF_SETTINGS='{yolo: false}' lf     # this conversation keeps Claude's prompts
lf set --global yolo false         # every conversation you attend
```

Unattended runs still skip prompts and meet the same refusal: run them as a
non-root user, or set `IS_SANDBOX=1` inside a container you trust.

## A steer arrived late or a turn is missing from history

```bash
lf server status
grep 'recording gap' ~/.lf/logs/lf.log | tail
```

If the server is slow or restarting, turn hooks time out after 2 seconds so
your conversation never stalls, logging a `recording gap` and a `store-gap`
entry in history. Steers read directly from the store and retry after 15
seconds if undelivered. If `lf server status` reports a protocol revision error, run
`lf install`; to refresh hooks in an older running Session, quit its agent and
run `lf resume`.

## Setup failed or unconfirmed Task creation

- **Setup failed in a new Task's conversation** (`Setup stopped: checkout failed`):
  fix the reported Git/worktree error and run `lf resume <ID>` to retry
  setup.
- **Lost reply on creation / `outcome_unknown`:** inspect before retrying so
  you don't duplicate work:

```bash
lf server receipt REQUEST_ID --json
lf work show <ID> --json
lf run ls --work <ID>
```

## Context too large

```bash
lf --explain qa --docs src/small/            # preview resolved scope and settings without launching
lf memory budget                             # memory and scratch budgets
lf usage <ID> --context                      # breakdown by source against budgets
```

Narrow `--docs` or `context.docs` in `.lf/config.yaml`, retire stale memory
entries with `lf memory retire <id>`, or trim the scratch directory.

## Disk filling up, stale worktrees, and branches

```text
$ lf machine doctor
...
warn  disk          Disk is low: 1.7 GB free; disk cleaner removed nothing against a 66.8 GB shortfall.

$ lf machine state
mini
  Disk is low: 1.7 GB free; disk cleaner removed nothing against a 66.8 GB shortfall.
  LOO-14: Checked out at /Users/you/.lf/workspaces/app-30115cfb/loo-14.
```

`lf machine doctor` (`lf doctor`), `lf machine state`, `lf ready`, and
Loopflow Desktop report a `disk` notice whenever free space on the volume
holding `LF_HOME` drops below 50 GB (`50,000,000,000` bytes). On a Machine with
the opt-in hourly cleaner
(`~/Library/LaunchAgents/com.loopflow.disk-cleanup.plist`) installed, they also
warn when its last real run (`~/Library/Logs/loopflow-disk-cleanup.json`)
removed nothing against a positive shortfall or no run has finished in 4 hours.
Where the cleaner is not installed, only free space is checked; Docker being off
is never a warning. A missing, unreadable, older-format, or fresh `--dry-run`
receipt surfaces as an `unknown` notice rather than healthy or an error
(`lf doctor` warns and exits `0`).

```bash
lf machine doctor --disk                     # read-only breakdown of ~/.lf and worktrees, plus what --prune reclaims
lf machine doctor --prune                    # reclaim expired Loopflow history, captures, stale Home files, and abandoned worktrees
lf worktree prune --dry-run                  # preview worktree cleanup for one repository (`lf wt prune`)
lf worktree prune --branches --dry-run       # preview merged branch cleanup
```

```text
$ lf machine doctor --disk
Home · 1433.6 MiB free
     80076.8 MiB  workspaces
       312.0 MiB  runs · 48.0 MiB reclaimable
       187.0 MiB  scratch
        42.0 MiB  history.db
        18.0 MiB  loopflow.db
History · 90 days
  1840 expired rows
  142 expired captures · 48.0 MiB
prune  /code/app.loo-41 · 340.0 MiB · 0.0 MiB build output · Task LOO-41 finished
keep  /code/app.loo-88 · 22630.4 MiB · 20275.2 MiB build output · Task LOO-88 is unfinished
keep  /code/app.spike · 610.0 MiB · 0.0 MiB build output · Session spike can be resumed
```

`lf machine doctor --disk` (shortcut `lf doctor --disk`, `--json` supported) is
strictly read-only — it writes nothing to `$LF_HOME`, SQLite, or Git metadata —
and serves as the preview for `--prune`. It lists every top-level entry of
`$LF_HOME` by allocated bytes (`st_blocks`, hardlink-deduplicated; on APFS
clones, summed allocated bytes are an upper bound on free space recovered),
reports the active `history.retention_days` policy and expired Loopflow history
or captures, and classifies every worktree across this Machine's repositories
(both under `workspaces_dir` and beside main checkouts) alongside its ignored
build output (`build_allocated_bytes`). Worktrees under Home appear in both
breakdowns. Count them once. The prune report shows sizes before cleanup and
an outcome for each attempted worktree removal. Run `--disk` again to see
the remaining allocation. A truncated scan reports partial sizes.

`lf machine doctor --prune` (`lf doctor --prune`, `--json` supported) reclaims
unused Loopflow disk space in one pass:

- Expired `history.db::session_history` rows and legacy `loopflow.db`
  observations past `history.retention_days` (default `90` days in
  `~/.lf/config.yaml`; `0` keeps forever — see
  [Loopflow history retention](config.md#loopflow-history-retention)). Permanent
  `history.db::turns` rows and daily spend rollups are never removed.
- Expired capture directories under `$LF_HOME/runs/` and
  `$LF_HOME/machines/*/runs/` past the same retention window (never removing a
  capture referenced by a live or dormant Session).
- Stale Home files: rotated `logs/lf.log` (32 MB, 4 files), finished
  `terminal-*.log` and `graph-*.log` untouched for 30 days, completed
  `context-deliveries/*.json` after 7 days, legacy `screens/*.ghostsnp` and
  inactive `screens/*.screen` untouched for 30 days, old `loopflow.db.backup-*`
  snapshots 7 days after the next schema took over, and unlocked stale lock
  files under `workspace-locks/` and lock directories.
- Abandoned worktrees across this Machine's registered repositories, plus build
  output in completed worktrees.

Worktree pruning (`lf machine doctor --prune` and `lf worktree prune`) saves
unpushed commits under `refs/lf/pruned/<branch>/<commit>` first and preserves
unfinished Tasks, active processes, open PRs, and live Sessions' checkouts:

- A **running agent** (or live held terminal) is a hard keep: its checkout is
  never removed, even if its Task finished or `--all` is passed.
- A **dormant Session** (idle-stopped, resumable) keeps a stale unowned checkout
  (including under `--all`), but does not block removing a finished Task's,
  merged, closed-PR, or moved checkout.
- A never-launched primary Session row or an exited interactive Session does
  not hold a checkout.

If `~/.lf/config.yaml` cannot be parsed, `--prune` skips age-based history and
capture expiry, still runs the non-age cleanup (dead-owner liveness, non-history
Home files, and worktrees), reports the config error, and exits non-zero. If an
individual worktree removal fails, it is reported without aborting the rest of
the pass and `--prune` exits non-zero.

Build output inside unfinished Tasks' checkouts appears as
`build_allocated_bytes` in `--disk` but is not removed by `--prune` (which
cleans build directories only for completed ownership). `scripts/disk-cleanup.sh`
reclaims idle build caches (`target`, `node_modules`, `.venv`, `DerivedData`)
not held by any running process; when a cleaner warning fires, inspect
`~/Library/Logs/loopflow-disk-cleanup.json` or run `scripts/disk-cleanup.sh`
directly.

The server's hourly maintenance runs the same `history.retention_days` and Home
file retention rules automatically (rotating logs, pruning expired history,
captures, screens, backups, and stale locks), and never prunes Git worktrees on
its own.

**Do not rely on the automatic clone for cutover rollback.** `lf install`
can delete it on settlement when no older build is running. It omits
`history.db` and install state. For an independent rollback point that
survives until verification, see `docs/dev/cutover-rollback.md`.

## Processes (`lf holder run`, strays, and `ps`)

```bash
ps -axo pid,etime,command | grep -E '[ /]lf( |$)'
lf machine doctor --json                     # lists stray agent processes by PID
lf server status --diagnostics --json        # server threads, SQLite opens, spawns, and held facts
```

Expect one `lf server run` for `~/.lf`, one `lf holder run` per build with open
work sessions (each launches its provider—`claude`, `codex`, `opencode`, `pi`,
or `agy`—directly with no nested `lf` inside the terminal, and exits a minute
after its last conversation ends), one `lf` per attached terminal view, and
one `lf` per active Flow or headless run. Servers started for a custom `LF_HOME`
exit after 10 minutes idle or when that directory is removed, taking their
holders with them. Stop leftovers individually by PID, never `pkill lf`, which
kills live work in other checkouts.

## A named area has no active pass

Operating passes are finite (`lf --work <area> wave-operate`). Nothing runs between
passes unless scheduled in your own crontab or macOS LaunchAgent.

Next: [`lf` reference](lf-reference.md) for every command and flag.
