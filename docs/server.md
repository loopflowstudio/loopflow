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

Server protocol revision 16 carries Work IDs as strings in Session, memory,
and activity readings. Planning rows carry direct Work parents and effective
tracker links. Update the app, CLI, and Machines you connect to
together so they can negotiate the same revision.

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
it, over SSH connections it keeps open for a minute after use. Work lists and
the board read this Machine's store; `machines.state` and `machines.ready`
(`lf machine state`, `lf machine ready`) combine this Machine with every live
registered Machine. Ordinary CLI commands work without the server;
opening a Task or Wave conversation is the exception because the server starts
its held agent.

Connected views share the server's live observations of processes, Git state,
PR/CI status, and repository files, updating automatically as things change on
disk or on GitHub.

## Keep working through a connection loss

- **Lists and edits.** When Desktop reconnects, live Work subscriptions resume
  automatically from the last reading (or refresh cleanly if the server
  restarted). Task edits (Complete, Claim, Move) show immediately and retry
  under the same request ID so each runs at most once. After ~10 seconds
  without the server, edit controls disable until it returns
  ([Changes show at once](surfaces.md#changes-show-at-once)).
- **Conversations.** Agents run in a **holder** process beside the server, not
  inside it. When `lf install` restarts the server or a connection drops,
  agents keep running, Desktop shows **Reconnecting…**, input pauses, and the
  pane catches up from buffered output once reconnected. Selection, copy, Find,
  and scrollback stay usable throughout. Click **Retry connection** if automatic
  retries stop, or **Refresh session** in the pane strip if the status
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
to a different repo).

- **Task created; start unconfirmed:** the Task exists, but launch confirmation
  was lost. Inspect its status and Graph history before starting anything.
- **Conversation change unconfirmed:** a new-thread request was interrupted
  while stopping the previous provider. Use **Inspect** to check its receipt;
  recovery never repeats the stop.

CLI scripts get the same guarantee with `lf work create --request-id <id>` and
`lf server receipt <id> --json`.

## Execution reads and writes

Clients (Desktop, iPhone, and browser review pages) read execution state from
the local server through typed reads, event-driven subscriptions, and atomic
writes. `lf machine state` and `lf machine ready` combine this Machine with
every live registered peer, keeping disconnected peers visibly `cached` or
`unreachable` instead of showing empty state or stopped Runs:

```text
$ lf machine ready
Laptop
  LOO-12: ship-review is waiting for your answer.
    lf run answer step_00000000000000000000000000000001 --generation 2 continue --work LOO-12
mini
  LOO-15: explore is waiting for your answer.
    lf run answer step_00000000000000000000000000000009 --generation 1 continue --work LOO-15
gpu-box: unreachable (Connection refused)

$ lf run answer step_00000000000000000000000000000009 --generation 1 continue --work LOO-15 --json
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

```json
// checkpoint.reply request — set `work` to forward to the Work's owning Machine;
// `work: null` answers only in this Machine's store
{
  "kind": "checkpoint.reply",
  "directory": "/repo",
  "work": "task_00000000000040008000000000000001",
  "run_step_id": "step_00000000000000000000000000000001",
  "generation": 2,
  "value": "continue",
  "session": null
}
```

| Operation | What it returns or changes |
|---|---|
| `machines.state` | All-Machines execution view (`lf machine state --json`, `--subscribe`): returns `Vec<Remote<MachineState>>` — this Machine first, then every live registered peer sorted by `MachineId` (excluding ended rentals and blank routes). Each peer entry is `live { value }`, `cached { at, value }` (last reading held in memory after a live subscription disconnects), or `unreachable { machine, last_seen_at, reason }`. Refused from peer SSH connections (`invalid`). |
| `machines.ready` | All-Machines Flow-driven inbox (`lf machine ready --json`, `--subscribe`): returns `Vec<Remote<ReadyList>>` with the same Machine order and `live` / `cached` / `unreachable` states as `machines.state`. Refused from peer SSH connections (`invalid`). |
| `machine.state` | Single Machine's `MachineState` (one Machine speaking for itself; also what peers are asked): a `WorkState` for every Work this Machine still carries — a live primary Run, a live Workspace, a Session whose state is anything except `closed`, or an `open` view here (`open`, `primary_run`, waiting `checkpoints` with derived `addressee`, `workspaces` with their PR, landing and CI incident, and `sessions`) — plus unbound Workspaces and Sessions. |
| `ready.list` | Single Machine's Flow-driven `ReadyList` (one Machine speaking for itself; also what peers are asked). Currently lists unanswered checkpoints addressed to you. The contract also names blocked landings and quota limits, which this reader does not list yet. Session turn completions stay on `SessionStatus`. |
| `run.get`, `session.get`, `steer.get` | Full `Run` (named or frozen ephemeral Flow + steps), `Session` (presence, bind-once `work_id`, viewers, `Usage`, and recorded `routed_agent` / `fallback_reason`, which stay `null` for unrecorded or legacy Sessions), or `Steer` (`origin_id`, `sentence`, `retractable`, and per-Session `deliveries`). `steer.get` accepts one-shot reads and live subscriptions, follows `task` to its owning Machine, and replaces `steer.delivery`. A saved repository steer has `target: null` until the repository has a corresponding Work. |
| `steer.preview` | Who would read a steer sent now to a `target` Work or Session, with the same per-Session sentences as a saved steer's receipt: the resolver delivery uses runs on a steer that is rolled back, so nothing is saved. A Wave or repository target previews its subtree in this Machine's store (matching delivery); a Task running on another Machine is previewed there, and an unreachable Machine is `unavailable`, never an empty list. `null` when the target is not here. |
| `checkpoint.reply` | Atomic `(run_step_id, generation)` compare-and-swap answer + cursor advance (`accepted` or `already_answered`); a generation that no longer waits is a `conflict`. Pass `work` to forward to the Work's owning Machine; with `work: null`, answers locally (a step absent from this store returns `not_found` naming `--work`). `value` is `continue` (take the step's own proposal) or a loop decision (`advance`, `iterate`, `blocked`) where the checkpoint closes a loop; anything else is `invalid`. The winner's Run starts in a detached `lf run answer` process. `session` names the answering Session (`null` is you, who may always answer); `session` is accepted only over the local Unix socket while the checkpoint is addressed to that Session — Tailscale mobile, loopback review pages, and forwarded SSH peers cannot set `session` (`invalid`). `answered_by` records `person` or `session`. `answered_from` names the Machine that first received the reply, including when it forwards to another Machine. `lf run answer` from inside an agent's conversation answers as that Session. |
| `steer.retract` | Atomically retracts a steer before any Session claims it; refused once claimed. |
| `work.open` | Sets a Work's `open \| closed` state on the Machine that runs the Work (forwarding to the owning Machine when called from another Machine, bumping `planning` only, never `runs` or `sessions`) and answers when it was opened there, `null` once closed. Opening an open Work keeps its first time. |

`machine.state` and `ready.list` read one Machine only and re-read on every
`planning`, `sessions`, `graphs`, or `processes` store revision without polling.
`machines.state` and `machines.ready` ask each live peer only those
single-Machine reads:

- **One-shot reads** fan out concurrently across live peers with a 3-second
  per-peer deadline so a blackholed peer never stalls local output. A peer that
  does not answer in time is `unreachable` (or `cached` if an active
  subscription on this server already holds its last reading).
- **Subscriptions** keep one shared peer stream per live Machine (retrying
  every 5 seconds). When a peer disconnects after answering, its entry flips to
  `cached` with its last reading (`<label>: as of <time>` in CLI output) so
  waiting checkpoints stay visible; attempting to answer a cached checkpoint
  while that Machine is down returns `unavailable` naming the Machine.

Completing, abandoning, or deleting Work ends its live primary Run and clears
its `open` view on its Machine. Its waiting checkpoints leave `ready.list` and
`machines.ready` immediately. A Workspace or Session can still keep it in
`machine.state` / `machines.state`. When `lf work abandon` removes the
checkout, it retires the Workspace at once.

```text
$ lf machine state
Laptop
  LOO-12 (open): Waiting at ship-review on feature.
  LOO-14: Checked out at /Users/you/.lf/workspaces/app-30115cfb/loo-14.
mini: as of 14:22
  LOO-15 (open): Waiting at explore on feature.

$ lf work abandon LOO-12
$ lf machine state
Laptop
  LOO-14: Checked out at /Users/you/.lf/workspaces/app-30115cfb/loo-14.
mini: unreachable (Connection refused)

$ lf run status run_00000000000000000000000000000012
feature ended.
  1. explore (Succeeded)
  2. ship-review (Interrupted)
```

`run.get`, `lf run status`, and `lf run ls` report `A later Run replaced <flow>.`
once a newer primary Run supersedes it. Named Projects completed only by their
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

## Browser review pages

Beside the private Unix socket, `lf server` listens on a loopback-only TCP port
(`127.0.0.1`, the same port each start when it is free) with a 32-byte random
token held only in memory. Running
`lf page open .lf/scratch/ship-review.html` outside Desktop asks the server over
the local Unix socket for a capability URL
(`http://127.0.0.1:<port>/<token>/f/<path>`) and opens it in your browser so
`⌘↩` and action buttons speak directly to `lf server` over WebSocket.

- `lf server status` never prints the token, and the token is never written to
  disk.
- Restarting or stopping `lf server` (including during `lf install`) rotates
  the token. Any open browser tab shows a banner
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
