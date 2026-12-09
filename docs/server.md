# Connect clients

```bash
lf server status               # check local client server readiness and any connection error
lf server diagnostics --json   # live threads, SQLite opens, spawned commands, and held facts
lf install                     # update Loopflow and keep its server registration in sync
```

Loopflow Desktop and held Task conversations connect through a local client
server on your Machine. `lf install` registers and updates it automatically:
no manual daemon setup or Tailscale configuration needed for local use.
`lf server status` is read-only: it reports readiness, the socket path, and the
running build as JSON without installing or modifying anything. `ready` means
the server answers at a protocol revision this `lf` speaks, whichever build is
asking; `executable_sha256` names the server's own executable.

Server protocol revision 30 adds `checkpoint.get` for exact-generation
readback, required-nullable `machine` pinning on `run.admit`, `creation.get`,
and `checkpoint.reply`, atomic `draft` and `expected_draft_revision` fields on
`session.reading.handoff` (with `machine_id` on `SessionContinuity`),
local-socket-only authority on `server.diagnostics`, and per-page Loopback
capability grants. Revision 29 added required-nullable `disk` to `MachineState`,
so Desktop and `lf machine state` can show a low-disk or stalled-cleaner
sentence for each Machine. Update the Desktop app, iPhone app, CLI, and servers
on the Machines you connect to together so they can negotiate the same revision.

## Pick the right command

| You want to… | Use |
|---|---|
| Run work on another computer | `lf machine add mini`, then `lf --machine mini …` |
| Check Desktop's connection to Loopflow | `lf server status` |
| Check server threads, store opens, and spawns | `lf server diagnostics --json` |
| Install or update Loopflow and its server | `lf install` |
| Focus a Desktop window or script its panes | `lf desktop` |

Machine commands choose **where work runs**. The client server lets local
clients (Desktop, `lf open`, `lf resume`, browser review pages from
`lf page open`, the phone) reach Work and held
conversations on this Machine, and the Tasks that run on your other Machines:
it opens a Task's files, changes, shells and Sessions on the Machine that owns
it, over SSH connections it keeps open for a minute after use. Work trees and the board read this Machine's store (`work.tree`);
`machines.state` (`lf machine state`, and `lf machine ready` with
`status: ["ready"]`) combines this Machine with every live registered Machine.
Ordinary CLI commands work without the server; opening a Task or Wave
conversation is the exception because the server starts its held agent.

Connected views share the server's live observations of processes, Git state,
PR/CI status, and repository files, updating automatically as things change on
disk or on GitHub.

## Keep working through a connection loss

- **Lists and edits.** When Desktop or iPhone loses the server—or starts while
  the server is unreachable or stalls before delivering a first reading—live
  Work and Machine subscriptions keep retrying with bounded backoff, keep the
  last cached view visible, and confirm unchanged baselines on reconnect without
  dropping the watch (incompatible protocol revisions and typed refusals stop
  and surface the error). Task edits (Complete, Claim, Move) show immediately
  and retry under the same request ID so each runs at most once. After ~10
  seconds without the server, edit controls disable until it returns
  ([Changes show at once](surfaces.md#changes-show-at-once)).
- **Conversations.** Agents run in a **holder** process beside the server, not
  inside it. When `lf install` restarts the server or a connection drops,
  agents keep running, Desktop shows **Reconnecting…**, input pauses, and the
  pane catches up from buffered output once reconnected. Selection, copy, Find,
  and scrollback stay usable throughout. Click **Retry connection** if automatic
  retries stop, or **Refresh session** in the pane title menu if the status
  connection is lost; neither restarts the agent or replays uncertain
  keystrokes.
- **Closing Desktop.** Quitting Desktop leaves the server, holders, and running
  Graphs untouched. After a logout or reboot, the server automatically restarts
  active Task work sessions and runs
  ([after a kill or reboot](sessions.md#auto-recovery-after-a-kill-crash-or-reboot)).

## Recover a submitted creation

Desktop saves Task creations, **Create Task from this conversation**, and
new-thread requests locally before sending them. If Desktop quits before seeing
the reply, reopening checks the server's receipt on the original Machine and
offers **Show result** once confirmed (never duplicating the Task or sending it
to a different repo). Forwarded `run.admit` requests likewise record their
destination Machine on the gateway before dispatch: retrying `run.admit` or
checking `creation.get` after a dropped reply stays pinned to that original
Machine (reporting an unknown outcome if it is unreachable rather than
admitting a duplicate Run on a Machine the Work moved to later).
Use `lf server receipt <request-id> --json` on the gateway to look up that
receipt without retrying. If you already know its execution Machine ID,
`--origin-machine <id>` reads only that Machine.

- **Task created; start unconfirmed:** the Task exists, but launch confirmation
  was lost. Inspect its status and Graph history before starting anything.
- **Conversation change unconfirmed:** a new-thread request was interrupted
  while stopping the previous provider. Use **Inspect** to check its receipt;
  recovery never repeats the stop.

CLI scripts get the same guarantee with `lf work create --request-id <id>` and
`lf server receipt <id> --json`.

## Execution reads and writes

Desktop, iPhone, and browser review pages use the same execution reads and
writes as the CLI. For example, Laptop can show a checkpoint on mini and
forward the reply.

On iPhone, **Ready** subscribes to `machines.state` with `status: ["ready"]`
over the paired Machine's existing connection. It keeps the last report from
each offline Machine and enables answers only when that Machine reports live.
The phone sends `checkpoint.reply` with the Work ID, the reporting `machine`,
the displayed step and generation, and `session: null`. If a reply drops in
flight, iPhone checks `checkpoint.get` on the origin Machine instead of
auto-resending. Opening a reported Session's transcript pins the read to the
reporting Machine.

```text
$ lf machine ready
Laptop
  LOO-12 (watching): ship-review is waiting for your answer.
    lf run answer step_00000000000000000000000000000001 --generation 2 continue --work task_00000000000040008000000000000012
mini
  LOO-15: explore is waiting for your answer.
    lf run answer step_00000000000000000000000000000009 --generation 1 continue --work task_00000000000040008000000000000015
gpu-box: unreachable (Connection refused)

$ lf machine ready --json
[
  {
    "machine": "home_00000000000000000000000000000001",
    "label": "Laptop",
    "reading": {
      "kind": "live",
      "value": {
        "observed_at": 1796507000,
        "works": [
          {
            "work_id": "task_00000000000040008000000000000012",
            "watching": true,
            "status": "ready",
            "primary_run": { "...": "..." },
            "checkpoints": [ { "run_step_id": "step_00000000000000000000000000000001", "generation": 2, "...": "..." } ],
            "workspaces": [],
            "sessions": [],
            "sentence": "Waiting for your reply at ship-review."
          }
        ],
        "unbound_workspaces": [],
        "unbound_sessions": [],
        "provider_limits": [],
        "disk": null
      }
    }
  },
  {
    "machine": "home_00000000000000000000000000000003",
    "label": "gpu-box",
    "reading": {
      "kind": "unreachable",
      "last_seen_at": null,
      "reason": "Connection refused"
    }
  }
]

$ lf run answer step_00000000000000000000000000000009 --generation 1 continue --work task_00000000000040008000000000000015 --json
{
  "kind": "accepted",
  "answer": {
    "run_step_id": "step_00000000000000000000000000000009",
    "generation": 1,
    "answered_at": 1796507000,
    "answered_value": "continue",
    "answered_from": "home_00000000000000000000000000000002",
    "answered_by": { "kind": "person" }
  }
}
```

| Operation | What it returns or changes |
|---|---|
| `work.tree` | Subscribable planning tree (`{ root, depth, include_ended }`) returning `WorkList`. Starts at `My Work` when `root` is null. Depth counts levels below the root and is capped at 64. The root stays visible when ended subtrees are pruned (`include_ended: false`). Each `Work` carries optional typed modalities (`repository`, `tracker`, `doc`, `chat`) plus `ended`, `rank`, and `owner`. |
| `machines.state` | Returns an array of `MachineReading<MachineState>` for this Machine and registered peers with a route. Accepts the same `status` filter as `machine.state`. `lf machine state --json` passes `status: null` and `lf machine ready --json` passes `status: ["ready"]`. |
| `machine.state` | Returns local `MachineState` with `observed_at`, `works`, `unbound_workspaces`, `unbound_sessions`, `provider_limits`, and `disk` (`null` when healthy, or `{ condition: "warning" | "unknown", sentence }`). The `works` entries are `WorkExecution` records for Work with local activity, a watch, or a hold. A `status` filter retains matching `works`, clears both unbound lists, and passes active provider waits and `disk` through. |
| `run.get` | Takes `run` and optional `machine`. Returns a Run with `status` (`RunStatus`), its named or frozen ephemeral Flow, and steps whose `stop` is a typed `checkpoint` or `external_wait` (or `null`). |
| `harness.catalog` | Installed harnesses (`claude`, `codex`, `agy`, `opencode`, `pi`), each harness's `model_switch` capability (`live_model_switch` or `restart_required`), discovered models, and any per-harness `models_error`, cached on the owning Machine. Takes nullable `work` and `machine` selectors. Pass `refresh: false` to use the cache or `refresh: true` to re-probe. |
| `session.get` | Takes `session` and optional `machine`. Returns a Session with `status` (`SessionStatus`), bind-once `work_id`, nullable `run_id`, `run_step_id`, and `ended_at`, viewers, `usage` (`TokenUsage`), and recorded route. Unrecorded `routed_agent` and `fallback_reason` are `null`. A subscription follows this Session, including viewer changes from its held terminal. If the Session is absent, it reads `null` and ends. |
| `session.image.save` | Saves a PNG or JPEG of up to 20 MiB decoded in the Session’s checkout. An explicit `machine` takes precedence over the `work` owner. With both selectors null, the server uses the local Session. Requests over 1 MiB use an upload ticket. Completed or moved Sessions return `conflict`, and symlinked scratch directories return `invalid`. |
| `session.live_tail` | Reads or subscribes to new screen rows from a held interactive Session. Takes `session`, nullable `work`, and nullable `machine`. With both selectors null, the operation reads locally. |
| `session.turn_diffs` | Lists up to 64 checkout-snapshot intervals (`before_oid`, `after_oid`, `recorded_at`, file counts, `missed_reason`, and joined transcript `turn` key) for a Session, bounded under 32 KiB. Patch hunks for an interval come from `task.diff` with `base` and `head` set to those OIDs. |
| `session.turn_fork` | Takes `session` and `after_oid`, a capture listed by `session.turn_diffs`. Files a child Work of the Session's Work, starts its checkout at the HEAD recorded with that capture, and restores the captured tree as uncommitted changes. Returns the child's `work`, `identifier`, and `url` (a `loopflow://` address that opens it). Retrying a lost response files a second child. |
| `session.switch` | Changes an interactive Session's `agent` (`harness[:model]`) on its owning Machine. Takes `session` and nullable `work` and `machine` selectors. Pass `confirm_restart: false` unless a restart has been confirmed. Switches OpenCode and Pi live when the running process serves its model socket. A confirmed idle restart uses the same native thread or seeds a new thread across harnesses. A busy Session schedules `after_turn`, and a stopped Session records `updated_for_next_start`. |
| `work.proof` | Takes `work` and follows it to the checkout Machine. Returns up to 64 recent verification receipts across up to 24 Sessions, reading at most 500 tool items or 16 transcript pages per Session. `truncated` signals a read or result limit. Each receipt has an `outcome` (`passed`, `failed`, `running`, or `unknown`) and `stale_after_edits` based on captured checkout intervals. Shell pipelines stay `unknown`. An `unavailable` reason can accompany partial receipts. |
| `task.file` | Reads a Task file from the checkout or at the optional revision `at`. With `max_bytes`, a larger file returns `state: "truncated"` and its size without content or binary data. Chat sets `max_bytes` to 262144 for inline review pages. |
| `work.link` | Resolves a `loopflow://` address through the same Rust resolver as `lf open --link --json`. The target carries nullable `path` and `line` fields. The URL accepts a checkout-relative `?path=<file>` and an optional one-based `&line=<n>`. |
| `steer.get` | A saved steer with its `origin_id`, receipt `sentence`, per-Session `deliveries`, and `retractable` flag, or `null` if absent. One-shot reads and subscriptions follow `work` to its Machine (or route to an explicit `machine`). A repository steer has a null target until its repository has a Work. |
| `steer.preview` | The Sessions delivery would reach, with their receipt sentences. Wave and repository targets cover their subtree on the saving Machine (or an explicit `machine`). A Work preview follows its owner. An absent target returns `null`. An unreachable owner returns `unavailable`. |
| `checkpoint.get` | Read-only check for an exact `(run_step_id, generation)` on its owning or pinned `machine`. Returns `waiting`, `answered` (with the winning `CheckpointAnswer`), `stale`, or `not_found`. |
| `checkpoint.reply` | Atomically answers a step at its waiting generation and starts its continuation. Accepts required-nullable `machine` to pin the reporting Machine (`conflict` if the Work moved or is owned elsewhere). The winner gets `accepted`. Repeat replies get `already_answered` with the winning answer. A stale step or generation returns `conflict`. |
| `steer.retract` | Atomically retracts a steer before any Session claims it (accepts an optional `machine`). |
| `work.open` | Sets `watching` (`true` or `false`) on the owning Machine and returns the updated `WorkExecution`. When the bit changes, the Machine advances its planning revision. |

An explicit `machine` pins an operation to that Machine. With `machine: null`,
operations that accept `work` can follow the Work to its owner. A gateway
Machine does not need a local checkout of the repository to forward pathless
Work-routed reads (such as transcripts, files, or steer previews): it routes
from its planning store while the owning Machine still verifies repository
membership.

Every SSH peer connection verifies the peer's saved `MachineId` at the
connection handshake before forwarding any read, write, Run admission, or
terminal bridge, refusing a missing or mismatched identity without dispatching
work. `machines.state` returns this Machine first, followed by registered peers
in Machine ID order. Ended rentals and peers without a route are excluded. Each
peer receives unfiltered `machine.state` (`status: null`); a peer identity
mismatch reports `unreachable` (never `cached`), and the local server applies
any `status` filter before delivery. A local read failure reports this Machine
as `cached` or `unreachable` without hiding healthy peer rows. These reads
watch the `planning`, `sessions`, `graphs`, and `processes` revisions. Asking a
peer for `machines.state` over SSH returns `invalid`.

- Each entry is a `MachineReading<MachineState>` with top-level `machine`,
  `label`, and `reading` (`MachineState` carries no duplicate `machine` field).
- One-shot reads contact peers concurrently with a three-second deadline.
  The reader marks each answer `live { value }`. On failure it returns
  `cached { at, value }` if an active subscription holds the last reading, or
  `unreachable { last_seen_at, reason }` otherwise.
- `--subscribe` watches local store revisions and shares one unfiltered
  `machine.state` stream per peer across all subscribers (including filtered
  `lf machine ready` and unfiltered `lf machine state` consumers). Disconnected
  streams retry every five seconds. Under steady writes, the Machine feed groups
  changes into one snapshot with a cooldown of up to one second. An explicit
  subscription checkpoint requests a fresh snapshot immediately. A newer
  `observed_at` alone does not emit a reading. A subscription freshness check
  (`mark`) reuses peer readings confirmed in the past five seconds. It gives
  older live peers two seconds to confirm in parallel, then marks unconfirmed
  readings `cached` without closing their streams. Idle streams aren't demoted
  between checks. Active provider waits expire on a live feed. Disk notices
  (`disk`) travel on each Machine's `MachineState` alongside `provider_limits`,
  pass through `status` filters, and print under the Machine label in
  `lf machine state` and `lf machine ready`. Cached checkpoints stay visible
  with an “as of” time. Answering while their owner is offline returns
  `unavailable` and names the Machine.

Forwarded terminal attach tickets expire no later than the owning Machine's
ticket or 60 seconds, whichever is earlier. An attachment to a different
terminal is refused. For up to five minutes after expiry, the requesting admission
can receive `conflict` with `reason: "ticket_expired"` and request a fresh attach.
An unknown ticket and a ticket issued to another admission both return
`not_found`.

Rust derives `WorkExecution.status` in order of precedence. A local pause gives
`held` (`"Held here."`). An unanswered checkpoint addressed to you or a blocked
PR landing on one of the Work's live Workspaces gives `ready`, including when
you are watching that Work; `WorkExecution.sentence` states the cause
(`"Waiting for your reply at <question>."`, `"Landing blocked: <landing.sentence>"`,
or both joined with `"; "`). A running or waiting primary Run gives `running` or
`waiting`. Everything else is `idle`.

Send `work` with every `checkpoint.reply`, and set `machine` to the reporting
Machine when pinning the reply to a specific owner (or `null` to follow `work`
without pinning). A pinned `machine` that no longer owns the Work returns
`conflict` rather than executing on a different Machine. A null Work answers
locally; a step missing from the local store in that case returns `not_found`
with the `--work` hint. Send `continue` to take the step's proposal. A
checkpoint that closes a loop also accepts `advance`, `iterate`, or `blocked`.
Other values return `invalid`.

```json
{
  "kind": "checkpoint.reply",
  "directory": "/repo",
  "work": "task_00000000000040008000000000000015",
  "machine": "home_00000000000000000000000000000002",
  "run_step_id": "step_00000000000000000000000000000009",
  "generation": 1,
  "value": "continue",
  "session": null
}
```

When a reply loses its connection before a response arrives, check the exact
step and generation on the origin Machine with `checkpoint.get` instead of
resending blindly. The pinned read still goes to that Machine after the Work
moves and reports what it recorded, regardless of who submitted the answer.

```json
{
  "kind": "checkpoint.get",
  "run_step_id": "step_00000000000000000000000000000009",
  "generation": 1,
  "work": "task_00000000000040008000000000000015",
  "machine": "home_00000000000000000000000000000002"
}
```

```json
{
  "kind": "answered",
  "answer": {
    "run_step_id": "step_00000000000000000000000000000009",
    "generation": 1,
    "answered_at": 1796507000,
    "answered_value": "continue",
    "answered_from": "home_00000000000000000000000000000002",
    "answered_by": { "kind": "person" }
  }
}
```

`session: null` answers as the person. Only a local Unix socket client can
name an addressed Session. Mobile, browser and forwarded SSH clients get
`invalid` if they supply a Session. The answer records the party in
`answered_by` and the Machine that first received the reply in `answered_from`.
Inside an agent conversation, `lf run answer` answers as that Session.

For `session.image.save`, the owning Machine sanitizes the `name` hint, adds
eight random hex digits, and picks the extension from the image bytes. It
returns the checkout-relative path and byte count. The scratch directory is
excluded from Git across the clone.

```json
{
  "kind": "session.image.save",
  "session": "session_21fe0000000000000000000000000001",
  "work": "task_00000000000040008000000000000015",
  "machine": null,
  "name": "Screenshot 2026-12-08",
  "content_base64": "<standard base64 PNG or JPEG bytes>"
}
```

```json
{
  "path": ".lf/scratch/attachments/Screenshot-2026-12-08-a1b2c3d4.png",
  "byte_count": 430112
}
```

Completing, abandoning, or deleting Work closes any waiting stop, ends its live
primary Run, and clears `watching` on its Machine, so its waiting checkpoints
leave `lf machine ready` (`machines.state` with `status: ["ready"]`) immediately.
Reopening restores a paused Run by opening a fresh waiting step with a new
`run_step_id`, so a delayed reply naming the pre-completion step returns
`conflict`. A Workspace or Session can still keep it in `machine.state` /
`machines.state`. When `lf work abandon` removes the checkout, it retires the
Workspace at once.

```text
$ lf machine state
Laptop
  LOO-12 (watching): Waiting for your reply at ship-review.
  LOO-14: Checked out at /Users/you/.lf/workspaces/app-30115cfb/loo-14.
mini: as of 14:22
  LOO-15 (watching): Waiting for your reply at explore.

$ lf work abandon LOO-12
$ lf machine state
Laptop
  LOO-14: Checked out at /Users/you/.lf/workspaces/app-30115cfb/loo-14.
mini: unreachable (Connection refused)

$ lf run show run_00000000000000000000000000000012
feature ended.
  1. explore (Succeeded)  session_9f2a…
  2. ship-review (Interrupted)
```

`run.get`, `lf run show` (`lf run status`), and `lf run ls` report `A later Run replaced <flow>.`
once a newer primary Run supersedes it, and surface each step's stored `session_id`,
`exit_code`, and `error` (plain and `--json`). Named Projects completed only by their
tracker and Tasks canceled only upstream stay open here.

## Updates and disabled background access

`lf install` updates the Machine without ending compatible held conversations
or running Graphs. Existing agents keep their build. New conversations use the
updated build. The supervisor runs `lf server run`.

An additive update restarts the server after migrating the store. An update
that changes the planning protocol stops the server and prevents supervisor
restarts before migration. Desktop shows **Reconnecting…** during the cutover.
If the server was running, promotion waits for the selected build to answer
and read the store. An inactive server stays off until needed.

- If migration fails before commit, promotion restores the prior installation
  and resumes its server if it was running.
- If the update is interrupted, run `lf install` to finish recovery.
- If replacement startup fails after commit, the new build stays selected.
  Inspect `lf server status`, then run `lf install server` to retry.

To restore disabled background access, enable Loopflow in macOS System
Settings or enable its user service on Linux. Status checks, Retry, and
`lf install` respect that setting.

Only the default Machine (`~/.lf`) is registered with macOS Background Items or
systemd. A server started for a custom `LF_HOME` runs as an ordinary detached
process: it exits after 10 minutes with no connected clients, held terminals, or
unfinished Graphs or agents, or once its `LF_HOME` directory is removed. Holders
started for that home also close their PTYs and exit when the directory is
removed; holders in an existing home still outlive server restarts and
`lf install`.

## Runtime diagnostics

```bash
lf server diagnostics --json
```

```json
{
  "threads": 16,
  "store_opens": 4,
  "spawns": 2,
  "held_facts": 11
}
```

- `threads`: live OS threads in the server process.
- `store_opens`: cumulative SQLite connections opened since this server started (pooled connections are reused without incrementing this count).
- `spawns`: cumulative subprocesses spawned by the server (such as `git` or `gh` checks for held observations).
- `held_facts`: external facts (checkout Git state, files, processes, transcripts) currently held by open subscriptions.

`server.diagnostics` is served only over the local Unix socket; Tailscale and
loopback browser connections receive `invalid`.

## Browser review pages

Beside the private Unix socket, `lf server` listens on a loopback-only TCP port
(`127.0.0.1`, the same port each start when it is free). Running
`lf page open .lf/scratch/ship-review.html` outside Desktop asks the server over
the local Unix socket to mint a per-page 32-byte random capability URL
(`http://127.0.0.1:<port>/<token>/f/<path>`, held only in memory, up to 256
active grants per server lifetime) and opens it in your browser so `⌘↩` and
declared action buttons speak directly to `lf server` over WebSocket.

- Each page token serves only its minted HTML build over HTTP (`404` for any
  other path or changed file). Run `lf page open` again after rebuilding. The
  token restricts its WebSocket to the page's stamped dock steer
  target and the `data-lf` operations compiled into `#lf-page` (only
  `task.create`, `task.update`, `task.steer`, `task.report`, `session.steer`,
  and `memory.*` are ever granted)
  (pages without `#lf-page` receive zero WebSocket operations).
- `lf server status` never prints tokens, and tokens are never written to disk.
- Restarting or stopping `lf server` (including during `lf install`) invalidates
  all page tokens. Any open browser tab shows a banner
  (`Loopflow server disconnected — run lf page open <path>`) and falls back to
  copying replies to the clipboard until reopened. The port stays the same, so
  the reopened page keeps your unsent notes and the receipts of actions it ran.
- Loopback serving covers checkouts on this Machine. For a Task owned by
  another Machine, open the page in Loopflow Desktop.

See [Review pages](surfaces.md#review-pages) and
[Security](security.md#local-client-server).

## Phone access

```bash
lf server mobile            # approve this Machine and print its HTTPS address
lf server mobile --status   # show the saved approval and current readiness
lf server mobile --off      # close phone connections
```

A phone signed into the same Tailscale account can open **Session**, **Files**
(the whole tree), **Changes** and **Shell** for each Task.
The paired server routes them to the Machine running the Task. **Session**
streams a reflowed transcript for interactive and headless Sessions and saves
steers while they are active. Reading on the phone preserves a held terminal’s
size; interactive Sessions also offer **Use terminal here** for raw terminal
access. [Loopflow for iPhone](surfaces.md#loopflow-for-iphone)

Before a Task has a checkout, its workspace shows **Not started**. If its
Machine stops answering, the error names the Machine and offers a retry. When
a Task moves, its views follow it. An open Shell keeps running on the old
Machine. Reopening it after the move shows it as ended and offers **New shell**.

In Desktop, open **Settings → Mobile** (**⌘,**) to toggle phone access, check
readiness, or scan the pairing QR code with your phone. The green sidebar dot
and pairing code follow the same status while Settings is open.

Setup requires a user-owned, untagged Machine with MagicDNS and HTTPS
certificates enabled. For a custom daemon socket, set `TS_SOCKET` for the
setup command and for an `lf server run` you start yourself. Service
installation does not forward the setup command's `TS_SOCKET`.

The server checks Tailscale directly through its LocalAPI. If Tailscale stops,
signs out, or changes owner, phone connections close and local Sessions keep
running. When the approved account returns, the saved QR address works again.
Retries start after five seconds and back off to once every 30 seconds.

Local server access and SSH Machines work independently of phone access.
Saved phone access and new setup wait for the server to read its Machine
identity. The server keeps the first successful read until it restarts.
`lf server mobile --status` shows why the identity is unavailable, including
any read error. Use `lf server mobile --off` to cancel pending setup.
If stalled Work occupies every blocking worker, `--off` waits for one to
save the disabled setting.
Without phone access enabled, the server listens only on the private Unix
socket and loopback `127.0.0.1` (never on a non-loopback network interface).

Next: [Surfaces](surfaces.md) · [Connection troubleshooting](troubleshooting.md#desktop-cannot-connect).
