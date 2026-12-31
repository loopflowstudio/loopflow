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
| Working notes (`.lf/scratch/`) | In the worktree, locally in `refs/lf/pruned-scratch/<branch>` after `lf worktree prune`, and (with backup enabled) in `refs/lf/scratch/<branch>` on `origin` after an `lf` branch push | `lf worktree create --work <ID>`, `lf worktree create <name>`, or `git show refs/lf/pruned-scratch/<branch>:plan.md` |

## 2. Diagnose what happened

```bash
lf doctor                                    # installation, store, history policy, provider retention, lock contention, PTYs, stray processes, disk, footprint, macOS file access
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
| Headless step stopped on an agent question | `lf steer <ID> "<answer>"` then `lf run <ID>` |
| Run is heading the wrong way | `lf steer <ID> "address the latest feedback"` |
| Need to stop it right now | `lf run pause <RUN_ID> --stop` |
| Need to hold the Flow and keep talking to the Task | `lf run pause <RUN_ID>` (`lf run <ID>` to resume) |
| Stopped at a failed step, ready to retry | `lf run <ID>` or `lf run <RUN_ID>` |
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

A claimed Task can be idle without a live step (`lf work claim` takes ownership
without starting a Run; `lf work unassign` releases its Run, Workspace, and Flow
position back to `unstarted`). Start by finding the primary Run and Workspace on
this Machine. The Work brief and comments are still available when nothing is
live.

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

Doctor reads the store without initializing it or applying migrations, so an
incompatible store still reports which Sessions and runs it can read. Even
when the store cannot open, `disk` checks free space and `footprint` reports
[allocated bytes](#disk-filling-up-stale-worktrees-and-branches). Both can
warn without changing the exit code.

The `history` check reports `history.retention_days` (default `90`, `0` keeps
forever) and warns if `~/.lf/config.yaml` is unreadable or expired history
has not been pruned. Run `lf doctor --retention` for provider transcripts.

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

## macOS file access

If an agent gets `Operation not permitted` opening a file on Desktop or in
Documents or Downloads, check **System Settings → Privacy & Security →
Files & Folders → Loopflow**. Turn on the folder if you previously chose
**Don’t Allow**.

Run `lf machine doctor` and look for `file-access`. An `ok` result with
Full Disk Access off is normal. macOS asks for each folder separately, and
doctor cannot tell which folders you allowed.

If doctor warns that agents run as a binary path, use the installed
`Loopflow.app`. macOS skips folder prompts for a standalone binary, and
Loopflow omits the System Settings link for that path.

If doctor warns that the running server did not answer, restart it with
`lf install server` and check `lf server status`.

For broader access, review [what Full Disk Access exposes](security.md#macos-file-access-tcc)
before choosing **Settings → Machines → Open System Settings** in Loopflow
Desktop and enabling **Loopflow**.

## Desktop cannot connect

```bash
lf server status   # readiness, socket, build, and connection error
lf doctor          # installation and store health
```

- **Reconnecting…** means Desktop is trying to reach the same terminal.
  Keep the pane open. If you see **Session unavailable** or **Shell unavailable**,
  click **Retry connection**. See [Desktop reconnect](sessions.md#name-bind-and-desktop-reconnect)
  for other messages.
- **Disabled background access**: re-enable Loopflow in macOS System Settings
  (or the Linux user service).
- **This Loopflow (…) can't read what the server (…) sent**: the app and the
  server are different builds. Run `lf install` (do not start a second
  `lf server run` by hand).
- **Remote Machine runs a different build or protocol revision.** Run
  `lf machine update <name>` or [match the remote build here](ops.md#keep-remote-machines-on-the-same-build).

## "Loopflow server is not running"

Task and Wave launches and Desktop shells require the local server. Plain
`lf`, `lf <skill>` and standalone Flows via `lf flow run` work without it.
Run [`lf server status`](server.md#server-readiness-and-stalled-work) to check
`listening`, `ready`, `work.state` and `error`.

| Launch failure | Error code | What to do |
|---|---|---|
| `server_not_running` | `unavailable` | Run `lf install server` locally or `lf --machine <machine> install server` remotely. |
| `work_stalled` | `unavailable` | Run `lf install server` to confirm the stall and replace the server while keeping held terminals running. |
| `work_unavailable` | `unavailable` | Fix the cause in `work.error`. Run `lf install` for a reader-floor mismatch. |
| `server_busy` | `busy` | All control slots are full. Wait briefly and retry. |
| `server_incompatible` | `incompatible` | Run `lf install` locally or `lf machine update <name>` remotely. |

If `lf install` reports that Loopflow was updated but its server is
unavailable, the new build is already selected. Check `lf server status`,
fix the reported startup error, and run `lf install server`. For an
interrupted update, run `lf install` to finish recovery.

## Rate limits and usage refusals

Headless Claude, Codex, and Pi runs retry transient failures on the same agent
after 2, 5, 15, and 30 seconds, then move to the next configured agent.
OpenCode and Antigravity handle their own upstream retries. If the last agent
exhausts its transient retries, the step stops.

In a Flow step, an account-wide usage limit or revoked login on any harness
waits 1 minute, then 5 minutes, retrying the same agent in a fresh process with
the Machine's current login (once per provider) before moving on. A model-scoped
usage limit (`provider_model_usage_limit`, such as Claude's Fable limit or
Antigravity's per-model quota) skips that login-refresh wait and moves
immediately to the next configured model or provider.

Loopflow classifies a Codex failure as a usage limit when Codex reports an
explicit usage or spend error, or when the turn fails without a typed cause
and an observed usage window is at 100%. A usage-window update alone leaves
the turn running. Loopflow classifies Pi failures from Pi's structured RPC
error events, `prompt` rejections, startup stderr, and stream
disconnects—never from assistant answer text.

For each retry, fallback, wait, or stop, `~/.lf/logs/lf.log` records the
classification and the provider's sanitized error. Waits and fallbacks also
print the evidence in the step log, and `lf session show <SESSION_ID>` reports
the actual `agent:` used beside the `fallback:` route.

```text
claude:fable: model usage limit (provider_model_usage_limit: You've reached your Fable limit. Switch to another model to continue.); continuing on claude:opus
codex: provider_usage_limit: You’ve hit your usage limit. Try again at Dec 12th, 2026 5:29 AM.
Waiting until 8:14 AM before trying again
codex:gpt-6.2-astra: provider usage limit after 2 retries (provider_usage_limit: You’ve hit your usage limit. Try again at Dec 12th, 2026 5:29 AM.); continuing on claude:fable
codex:gpt-6.2-astra: provider transport after 4 retries (provider_transport: stream disconnected before completion); continuing on claude:fable
pi:anthropic/claude-sonnet-4-6: provider usage limit after 2 retries (provider_usage_limit: 400 {"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API."}}); continuing on pi:openai/gpt-5
```

`lf machine auth ls` shows recorded refusals. Moves after
transient retries appear in the Run log and `~/.lf/logs/lf.log` without marking the Machine refused.

| Error prefix | Meaning | Flow step behavior |
|---|---|---|
| `provider_model_usage_limit:` | Model-scoped quota limit reached (for example Claude `seven_day_fable` / `"You've reached your Fable limit"`, or Antigravity `"exhausted your quota on this model"`) | Skips the 1m/5m login-refresh wait and moves immediately to the next model or provider; if pinned or all entries are spent, waits 5, 15, 30, and 60 minutes retrying from the first entry before stopping with pin or order advice |
| `provider_usage_limit:` | Account usage or spend limit reached (replaces `provider_rate_limited:`, which may still appear in earlier records) | Waits 1, then 5 minutes and retries the same agent in a fresh process (once per provider), then moves to the next agent; if all entries are spent, waits 5, 15, 30, and 60 minutes retrying from the first entry |
| `provider_model_unavailable:` | Model unsupported, misspelled, or gated on unavailable usage credits (for example `"requires usage credits"`) | Moves immediately to next entry; stops immediately with no wait when pinned or exhausted |
| `provider_credential_invalidated:` | Login revoked or unrefreshable | Waits 1, then 5 minutes and retries the same agent in a fresh process (once per provider), then skips to the next provider (or stops with sign-in advice); for Pi and OpenCode, entries on a different upstream provider (for example `pi:openai/gpt-5` after `pi:anthropic/claude-sonnet-4-6`) still run; a provider already signed out before launch skips immediately without waiting |
| `pi_signed_out:` | Pi has no API key or no configured models for the selected upstream provider | Skips immediately without waiting to the next entry on a different upstream provider or harness, or stops telling you to run `pi` and enter `/login` |
| `provider_rate_limit:` | Transient request rate limit (e.g. HTTP 429) | Retries, then moves on |
| `provider_capacity:` | Provider overloaded or temporary capacity unavailable | Retries, then moves on |
| `provider_unavailable:` | Temporary server error (5xx) | Retries, then moves on |
| `provider_transport:`, `codex_disconnected:`, `pi_disconnected:` | Connection dropped. Codex socket, initialize, and thread start or resume timeouts, and Pi RPC stream disconnects or startup timeouts, also count as transport failures and show their own diagnostic. | Retries, then moves on |
| `codex_typed_error:` | Codex named a cause that does not route to another attempt (for example a bad request or HTTP 401) | Stops with Codex's error |
| `pi_model_error:`, `pi_extension_error:`, `pi_protocol_error:` | Unrecognized or non-routable Pi model error (such as a content filter or context-length limit), extension failure, or malformed RPC output | Stops with Pi's error |
| `codex_error:`, `opencode_error:`, `agy_error:` | Untyped provider error | Codex prose can identify a disconnect or another known failure, but never a usage limit. Antigravity's `"exhausted your quota on this model"` classifies as `provider_model_usage_limit:` (moves immediately). OpenCode's `"Insufficient balance"` and Antigravity's `"RESOURCE_EXHAUSTED"` / `"out of credits"` count as `provider_usage_limit:` (wait 1, then 5 minutes before moving on); an unrecognized error stops the step |

An explicit Codex startup rejection or an unclassified Pi startup error stops
with the client's error.

```bash
lf set --global agents claude,codex
lf config show --skill kickoff --explain     # check resolved order and whether pinned (`agent`) or preferred (`default_agent`)
lf session show <SESSION_ID>                 # confirm actual model used and fallback reason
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
`lf set --global default_agent claude` (or `lf set --global agents claude,codex`),
or choose the Machine’s default in [Loopflow Mobile](surfaces.md#loopflow-mobile)
when you start Work.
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

- **Conversation failed to start after `lf work create --run`:** the Task is
  already saved. The command prints the saved Task receipt alongside the launch
  failure (`launch_error` in `--json` and served `work.create`) and exits
  non-zero. Fix the reported server issue and reopen the saved Task with
  `lf resume --work <ID>` instead of running `lf work create` again.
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

## Checkout missing or removed

```text
$ lf run LOO-12
Checkout missing at /Users/you/src/payments. Found at /Users/you/src/payments-api. Choose Reconnect in Repositories or run lf repo --relocate repo_30115cfb3a8ecb51494082029703a1fa from /Users/you/src/payments-api.

$ cd /Users/you/src/payments-api && lf repo --relocate repo_30115cfb3a8ecb51494082029703a1fa
$ lf run LOO-12
```

Reconnect on the Machine that runs the Work. Loopflow needs a readable main
Git checkout at the saved path. An empty folder or linked worktree counts as
missing.

- If the error lists matching folders under `repo_root` (default `~/src`),
  choose **Reconnect** beside the copy to keep. Look under the refused
  action on Desktop, below the Task header on Mobile, or under the answer
  choices in Mobile’s **Waiting** sheet. You can also reconnect in Desktop’s
  [Go → Repositories](surfaces.md#fix-or-remove-a-missing-checkout) or in
  [Mobile’s New Work](surfaces.md#loopflow-mobile).
- If the moved folder isn’t listed, choose **Locate…** in Desktop. You can
  also run `lf repo --relocate <repo-id>` from any moved checkout.
- If the error starts with `Checkout unreadable at <path>.`, use the OS error
  to fix permissions or a symlink loop. On macOS, check
  [file access](#macos-file-access). Loopflow recognizes the checkout as soon
  as it can read it again. To use another checkout, run
  `lf repo --relocate <repo-id>` there.
- For a removed checkout, choose **Add repo** or run `lf repo --relocate <repo-id>`
  inside the checkout. Restoring the folder alone leaves it removed.
- For a deleted checkout, run the suggested `git clone` command if available.
  Enter the clone and run `lf repo --relocate <repo-id>`. Use
  `lf repo --bind <repo-id>` if this Machine never registered the repository.
- To forget the registration instead, choose **Remove** on the missing row.
  Files and folders at the saved path stay in place.

After fixing or reconnecting, repeat the action that failed. Loopflow won’t
start a Run, turn on Auto, or submit a checkpoint answer automatically.

See [Missing or removed checkout](server.md#missing-or-removed-checkout) for
the server wire error and receipt rules.

## Temporary-directory checkout refused

If you see `refusing to register temporary checkout`, Loopflow has kept a
throwaway checkout out of your persistent Work list. This applies to `/tmp`,
`/var/tmp`, `$TMPDIR`, macOS `/var/folders/*/*/T`, and symlinks into them.

Move the checkout outside temporary storage to track it in your usual store.
For a disposable experiment, run the commands in a subshell so they share a
temporary store and leave your regular `LF_HOME` unchanged.

```bash
(
  LF_HOME="$(mktemp -d)" || exit 1
  export LF_HOME
  lf repo
  lf work create "Try an idea"
)
```

Plain `lf` on `main` and Git delivery commands such as `lf ws commit` work in
place without registering the checkout.

## Context too large

```bash
lf --explain qa --docs src/small/            # preview resolved scope and settings without launching
lf memory budget                             # memory and scratch budgets
lf usage <ID> --context                      # breakdown by source against budgets
```

Narrow `--docs` or `context.docs` in `.lf/config.yaml`, retire stale memory
entries with `lf memory retire <id>`, or trim the scratch directory.

## A live Session lost its checkout

```text
$ lf session show session_675c
session_675c · active · Fix paging
agent: claude:opus
ws: /Users/you/.lf/workspaces/app-30115cfb/spike (unavailable: Checkout is missing on disk)
status: running · checkout missing
next: lf session transcript session_675c · lf session steers session_675c
```

Stop the Session, then run `lf resume <session>` to continue in the
repository's main checkout. To keep working at the original path, recreate
the worktree before resuming. Resuming a running Session leaves it in place.

If another tool removes a live checkout, `lf session show` and `lf session ls`
append ` · checkout missing` to the running status, preserving restart details.
Their JSON includes `status_line` and `workspace.unavailable` even for standalone
Sessions.

Claude, Codex, Antigravity, Pi and OpenCode hooks tell the agent which
directory disappeared and where to find the main checkout when available.
The notice repeats on a new prompt or compaction and clears when the
directory returns. If Codex tries to enter the deleted directory before
starting a hook, the OS can prevent the hook from running. The CLI still
reports the missing checkout.

## Disk filling up, stale worktrees, and branches

```text
$ lf machine doctor
...
warn  disk          Disk is low: 1.7 GB free; disk cleaner removed nothing against a 66.8 GB shortfall.
ok    footprint     1421.0 MiB of a 10 GiB limit: store 277.0 MiB, WAL 42.0 MiB, migration backups 211.0 MiB, Session captures 397.0 MiB, binaries 494.0 MiB. Checkouts and build output are not counted: lf doctor --disk.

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

Run `lf doctor --json | jq .footprint` for allocated bytes in each category.

| Field | Paths counted |
| --- | --- |
| `store_bytes` | `loopflow.db` and `history.db` |
| `wal_bytes` | Both databases’ `-wal` and `-shm` files |
| `migration_backups_bytes` | `loopflow.db.backup-*`, including sidecars and interrupted snapshots |
| `captures_bytes` | `runs/` and `machines/*/runs/` |
| `binaries_bytes` | `bin/` and, for the default Home only, `~/.lf-machine/install/{artifacts,gates}` |

The check reads filesystem metadata without opening or copying SQLite.
It counts hardlinks once and skips symlink targets. APFS clones can share
blocks even though each reports its full allocation.

Doctor warns above 10 GiB. It also warns if the scan stops at 200,000 entries
or 2 seconds (`truncated`) or encounters unreadable paths (`unreadable_paths`).
Treat incomplete totals as lower bounds. Doctor measures captures last so a
large capture tree leaves the other counts intact.

For the rest of Home, including checkouts and build output, run
`lf doctor --disk`. Preview cleanup there before running `lf doctor --prune`.

```bash
lf machine doctor --disk                     # read-only breakdown of ~/.lf and worktrees, plus what --prune reclaims
lf machine doctor --prune                    # reclaim expired Loopflow history, captures, stale Home files, and abandoned worktrees
lf worktree prune --dry-run                  # preview worktree cleanup for one repository (`lf wt prune`)
lf worktree prune --builds --dry-run         # preview build-output cleanup in completed worktrees
lf worktree prune --branches --dry-run       # preview merged branch cleanup
```

```text
$ lf machine doctor --disk
Home · 1433.6 MiB free · --prune reclaims about 388.0 MiB
     80076.8 MiB  workspaces · 340.0 MiB reclaimable
       312.0 MiB  runs · 48.0 MiB reclaimable
       187.0 MiB  scratch
        42.0 MiB  history.db
        18.0 MiB  loopflow.db
History · 90 days
  1840 expired rows
  142 expired captures · 48.0 MiB
prune  /code/app.loo-41 · 340.0 MiB · 0.0 MiB build output · Task LOO-41 finished
keep  /code/app.loo-88 · 22630.4 MiB · 20275.2 MiB build output · Task LOO-88 is unfinished
keep  /code/app.loo-52 · 512.0 MiB · 0.0 MiB build output · open PR
keep  /code/app.spike · 610.0 MiB · 0.0 MiB build output · Session spike can be resumed
```

Use `lf doctor --disk` to preview cleanup without writing to Home, SQLite,
or Git. Check the paths marked `prune`, including side checkouts outside
`workspaces_dir`. Both `--disk` and `--prune` support `--json`.

The report counts allocated bytes once per hardlink within each breakdown, and
the `reclaimable_allocated_bytes` total counts each reclaimable file, worktree,
and build root once (Home entries containing prunable worktrees also show their
share). APFS clones can share blocks, so actual space recovered may be lower.
Truncated scans show partial sizes.

`lf doctor --prune` shows sizes before cleanup and the outcome of each
attempted worktree removal. Run `--disk` again to measure what remains.

### What cleanup removes

At startup and every hour, the Machine server applies the same cleanup rules
as `lf doctor --prune`.

- Expire Session history, legacy observations, request captures, and retained
  review pages (`review/`) after the
  [configured retention window](config.md#loopflow-history-retention). Keep
  turns, hourly spend rollups and captures held by live or dormant Sessions.
- Rotate `logs/lf.log` at 32 MiB, keeping four files. Remove finished
  `terminal-*.log`, `graph-*.log` and inactive `screens/*.screen` files after
  30 days without changes. Remove legacy `screens/*.ghostsnp` files immediately.
- Remove completed `context-deliveries/*.json` after seven days, migration
  backups seven days after the next schema takes over, and stale unlocked locks.
- Remove abandoned worktrees and their local branches across registered
  repositories. Clean up idle build output in completed worktrees that stay.

Refreshing the default branch, deleting remote branches (`--branches`) and
forcing removal (`--all`) require a manual `lf worktree prune`.

An unreadable history policy pauses history and capture expiry. If `lsof`
cannot inspect open files, worktrees and builds stay. `lf doctor --prune`
reports configuration and removal failures and exits nonzero. The server logs
removals and warnings to `~/.lf/logs/lf.log` and continues to the next repository.

### Pruning build output

Run `lf wt prune --builds --dry-run` to see each candidate and why other
directories were retained. Drop `--dry-run` to remove eligible output while
keeping the checkouts. Add `--json` for machine-readable results.

Pruning and `lf doctor --disk` look beside each tracked `Cargo.lock` for
`target` (for example, `managym/target`). If a checkout tracks no lockfiles
named `Cargo.lock`, they check its root `target`. They also check `.build`,
`swift/.build`, `node_modules`, `website/node_modules`, and `.venv`.

Only ignored, untracked output in completed, idle linked worktrees qualifies.
Pruning skips the current checkout, open files, paths through symlinks and
Loopflow state. By default, output must be at least 24 hours old
(`--retention-hours`). Each run removes up to 8 directories (`--maximum-roots`)
and 64 GiB (`--maximum-bytes`).

### Which checkouts stay

The server, `lf doctor --prune` and `lf worktree prune` keep unfinished Tasks,
dirty checkouts, detached HEADs and open PRs. Run `lf worktree prune --dry-run`
to see why each checkout stays.

- A running Loopflow Session (Task, Wave, Repository, standalone, interactive,
  batch, starting, or daemon-hosted) or held terminal protects its checkout
  across every `lf` removal path — `lf worktree prune`, `lf doctor --prune`,
  hourly server pruning, `lf worktree rm` (with or without `--force`),
  completed Task retirement, `lf abandon`, and `lf work unassign`. Loopflow
  checks both the selected and production Homes, re-checks under the worktree
  lease right before deleting, and keeps the checkout if a store cannot be
  read.
- Any other OS process using the checkout as its working directory or holding
  a file or mapped binary there protects it from pruning (`lsof`), even after
  Task completion or with `--all`, without blocking completed Task retirement.
- An open PR protects its branch even if the Task finished, moved to another
  Machine or has newer local commits. A merged or closed PR releases a
  checkout only when its head matches the local commit.
- If `gh` cannot return a complete answer for a GitHub origin, candidates stay
  with `GitHub PR state unavailable`. Other origins skip the GitHub check.
  Manual `--all` overrides PR, dirty checkout, detached HEAD and age checks.
- A dormant Session protects a stale checkout against age and `--all` pruning,
  while `lf worktree rm`, completed Task retirement, and finished, merged,
  closed-PR, or moved pruning can still remove the checkout (`lf resume`
  continues it in the main checkout). Never-launched Sessions and exited
  interactive Sessions hold no checkout.
- Clean standalone worktrees without a Task or PR expire after seven days
  without HEAD or scratch changes. Use `lf worktree create --persistent`
  to keep one indefinitely.

Before removal, pruning saves unpushed commits under
`refs/lf/pruned/<branch>/<commit>` and working notes under
`refs/lf/pruned-scratch/<branch>`. Ignored files can be lost. To discard
saved notes after removal, pass the full branch name to `lf worktree rm`.

`--disk` includes unfinished Tasks' build output in `build_allocated_bytes`.
`--prune` leaves it in place. For idle caches such as `target`, `node_modules`,
`.venv` and `DerivedData`, run `scripts/disk-cleanup.sh`. It skips caches held
by running processes. For cleaner warnings, inspect
`~/Library/Logs/loopflow-disk-cleanup.json`.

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
