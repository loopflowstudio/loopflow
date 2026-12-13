# Connect clients

```bash
lf server status               # check local client server readiness and any connection error
lf server status --diagnostics --json   # live threads, SQLite opens, spawned commands, and held facts
lf install                     # update Loopflow and keep its server registration in sync
```

Loopflow Desktop and held Task conversations connect through a local client
server on your Machine. `lf install` registers and updates it automatically:
no manual daemon setup or Tailscale configuration needed for local use.
`lf server status` is read-only: it reports readiness, the socket path, and the
running build as JSON without installing or modifying anything. `ready` means
the server answers at a protocol revision this `lf` speaks, whichever build is
asking; `executable_sha256` names the server's own executable.

Server protocol revision 34 (`x-revision: 34`, `x-min-revision: 34`) builds on
the four-state `WorkExecution.status` (`waiting`, `working`, `stopped`, `idle`)
paired with required `failed: bool`, `lf ready` filtering on
`status: ["waiting"]`, and the unified `<noun>.<verb>` RPC catalog matching the
CLI (`work.*`, `workspace.*`, `run.*`, `session.*`, `steer.*`, `flow.*`,
`skill.*`, `memory.*`, `machine.*`, `config.*`, `server.*`, and
`server.mobile.*`). Client `request` and `subscribe` frames carry a clean
envelope without `select` or `sender` (CLI `--select` filters at the output
edge). Over SSH, peer Machines use dedicated `peer_read` and `peer_subscribe`
frames carrying only `repository` (zero `sender`, `selection`, or `secrets`) for
forwarded reads and subscriptions, `peer_request` with `sender` strictly for
forwarded writes, and plain `request` / `subscribe` for resident peer
operations. Every operation uses typed IDs (`work_id`, `workspace_id`, `run_id`,
`session_id`, `steer_id`) with zero client `directory` parameters, separates
frame `id`, envelope `idempotency_key`, and body `creation_id` with explicit
per-operation replay rules, exposes `WorkExecution.attended` and
`MachineState.read_at` owner fences, and publishes every operation's authority
and routing metadata (`x-effect`, `x-subscribable`, `x-callers`, `x-audience`,
`x-replay`, `x-runs`) from a single checked catalog in
`lf server describe --json`. Update the Desktop app, iPhone app, CLI, and
servers on the Machines you connect to together so they speak revision 34
(clients on revision 33 or earlier receive `incompatible`).

## Pick the right command

| You want to… | Use |
|---|---|
| Run work on another computer | `lf machine add mini`, then `lf --machine mini …` |
| Check Desktop's connection to Loopflow | `lf server status` |
| Check server threads, store opens, and spawns | `lf server status --diagnostics --json` |
| Install or update Loopflow and its server | `lf install` |

Machine commands choose **where work runs**. The client server lets local
clients (Desktop, `lf open`, `lf resume`, browser review pages from
`lf page show`, the phone) reach Work and held
conversations on this Machine, and the Tasks that run on your other Machines:
it opens a Task's files, changes, shells and Sessions on the Machine that owns
it, over SSH connections it keeps open for a minute after use (infrequent
control writes — `run.admit`, `run.answer`, `run.continue`, `run.pause`,
`work.auto`, `work.claim`, and `work.unassign` — open a fresh SSH pipe rather
than reusing a pooled idle pipe). Work trees and the board read this Machine's store (`work.ls`);
`machines.state` (`lf machine state`, and `lf ready` with
`status: ["waiting"]`) combines this Machine with every live registered Machine.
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
  and retry under the same envelope `idempotency_key` (with bounded backoff up
  to 60 seconds) so each runs at most once. After ~10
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
  Flows untouched. After a logout or reboot, the server automatically restarts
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
  was lost. Inspect its status and Run history before starting anything.
- **Conversation change unconfirmed:** a new-thread request was interrupted
  while stopping the previous provider. Use **Inspect** to check its receipt;
  recovery never repeats the stop.

CLI scripts get the same guarantee with `lf work create --request-id <id>` and
`lf server receipt <id> --json`.

## Execution reads and writes

Desktop, iPhone, and browser review pages use the same execution reads and
writes as the CLI. For example, Laptop can show a checkpoint on mini and
forward the reply.

On iPhone, **Ready** subscribes to `machines.state` with `status: ["waiting"]`
over the paired Machine's existing connection. It keeps the last report from
each offline Machine and enables answers only when that Machine reports live.
The phone sends `run.answer` with `work_id`, the reporting `machine`,
the displayed `run_step_id` and `generation`, and `session_id: null`. If a reply drops in
flight, iPhone checks `checkpoint.get` on the origin Machine instead of
auto-resending. Opening a reported Session's transcript pins the read to the
reporting Machine.

```text
$ lf ready
Laptop
  LOO-12 (attended): ship-review is waiting for your answer.
    inspect: lf work show LOO-12
    lf run LOO-12 --generation 2
mini
  LOO-15: explore is waiting for your answer.
    inspect: lf work show LOO-15
    lf run run_00000000000000000000000000000015@1
gpu-box: unreachable (Connection refused)

$ lf ready --json
[
  {
    "machine": "home_00000000000000000000000000000001",
    "label": "Laptop",
    "reading": {
      "kind": "live",
      "value": {
        "observed_at": 1796507000,
        "read_at": { "planning": 12 },
        "works": [
          {
            "work_id": "task_00000000000040008000000000000012",
            "attended": true,
            "status": "waiting",
            "failed": false,
            "primary_run": { "...": "..." },
            "checkpoints": [ { "run_step_id": "step_00000000000000000000000000000001", "generation": 2, "...": "..." } ],
            "workspaces": [],
            "sessions": [],
            "primary_session_id": null,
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

$ lf run run_00000000000000000000000000000015@1 --json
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
| `work.ls` | Subscribable planning tree (`{ root, depth, include_ended }`) returning `WorkList`. Starts at `My Work` when `root` is null. Depth counts levels below the root and is capped at 64. The root stays visible when ended subtrees are pruned (`include_ended: false`). Each `Work` carries optional typed modalities (`repository`, `tracker`, `doc`, `chat`) plus `ended`, `rank`, and `owner`. |
| `work.show` | Subscribable planning detail for one `work_id` returning `WorkDetail` (`work`, `lineage`, `brief`, `memory`, `settings`, `comments`, `spend`) with no local path, Workspace, or Run. |
| `work.attend` | Sets `attended` (`true` or `false`) on the owning Machine for `{ work_id, attended, machine }` and returns `WorkAttendance` (`{ machine_id, execution }`). Records the envelope `idempotency_key` atomically with the attendance write so crash recovery or a late retry cannot undo a newer toggle. Clients fence optimistic state on `(machine_id, Response.revisions)` until that owner's live `MachineState.read_at` covers it. |
| `work.auto` | Sets Auto (`true` or `false`) on the owning Machine for `{ work_id, auto, reason, machine }`. Turning Auto on admits a Run; turning it off on an unreachable owner returns `unavailable` rather than no-oping locally. Auto (run through checkpoints and merge without waiting) is distinct from Attend (route checkpoints to you). |
| `work.{create,update,complete,abandon,reopen,claim,unassign,move}` | ID-only Work planning mutations (`work.create` carries `creation_id` in the body; `work.move` takes `{ work_id, machine }`). |
| `work.link.{ls,add,rm,sync,resolve}` | Lists, attaches, removes, and syncs external tracker links on a `work_id`, or resolves a `loopflow://` address (`work.link.resolve`) through the same Rust resolver as `lf open --link --json` (including `?path=<file>&line=<n>`). |
| `work.changes`, `work.diff`, `work.proof` | `work.changes` (`{ work_id, base, head, machine }`) lists changed files without full diff patches; `work.diff` returns checkout diff hunks for `{ work_id, machine, ... }`. `work.proof` takes `{ work_id, machine }` and returns up to 64 recent verification receipts across up to 24 Sessions (at most 500 tool items or 16 transcript pages per Session), with `outcome` (`passed`, `failed`, `running`, or `unknown`), `stale_after_edits`, and `truncated`. |
| `workspace.*` | `workspace.ls` (`{ work_id, machine }`) lists Workspaces; `workspace.{commit,sync}` commit and sync branch changes; `workspace.files.{ls,watch,find,grep,symbols}` and `workspace.file.{read,save}` browse and edit checkout files (with `max_bytes` truncation support); `workspace.shell.{start,attach,close}` manage server-owned shells keyed by `(workspace_id, shell_id)`. All resolve the checkout path on the hosting Machine from `workspace_id`. |
| `machines.state` | Returns an array of `MachineReading<MachineState>` for this Machine and registered peers with a route. Accepts the same `status` filter as `machine.state` (`waiting`, `working`, `stopped`, `idle`). `lf machine state --json` passes `status: null` and `lf ready --json` passes `status: ["waiting"]`. |
| `machine.{state,ls,doctor}` | `machine.state` returns local `MachineState` with `observed_at`, `read_at` (the `planning` revision read in the snapshot), `works`, `unbound_workspaces`, `unbound_sessions`, `provider_limits`, and `disk` (`null` when healthy, or `{ condition: "warning" | "unknown", sentence }`). A `status` filter retains matching `works`, clears both unbound lists, and passes active provider waits and `disk` through. `machine.ls` lists registered Machines; `machine.doctor` runs the ledger self-audit. |
| `run.{admit,continue,ls,show,pause,answer}` | `run.continue` (`{ work_id, flow, from, agent, machine }`, what `lf run <ID> --from` does) continues the Work's primary Run or starts one; `run.admit` refuses while a primary Run stands. `run.admit` admits a primary Run (`{ creation_id, work_id, machine, flow, from, agent, approve }`) without client `directory`; `run.ls` lists Runs (for a `work_id`, an explicit `machine`, or this Machine); `run.show` (`{ run_id, work_id, machine }`) returns a Run with `status`, its named or frozen ephemeral Flow, and steps carrying `session_id`, `exit_code`, `error`, and typed `stop` (`checkpoint` or `external_wait`); `run.pause` holds or stops a Work's Run (`work_id`); `run.answer` atomically answers a waiting checkpoint (`{ work_id, machine, run_step_id, generation, value, session_id }`, with `generation` optional). |
| `checkpoint.get` | Read-only check for an exact `(run_step_id, generation)` with `work_id` and pinned `machine`. Returns `waiting`, `answered` (with the winning `CheckpointAnswer`), `stale`, or `not_found`. |
| `steer.{send,preview,get,retract}` | `steer.send` (`{ target, body, delivery, work_id, machine }`; `work_id` is a Session target's Work, so the server finds where it runs, and is `null` otherwise) sends an `immediate` or `after_turn` steer to a Work or Session using the same owner resolver as `steer.preview`. Unpinned remote Tasks fall back locally on pre-connect failure (`reached: "shared" \| "here"`, `runs_on`); an unreachable pinned `machine` returns `unavailable`; a post-transmit drop returns `outcome_unknown` for replay under the same `idempotency_key`. `steer.get` (`{ steer_id, work_id, machine }`) reads or subscribes to delivery status; `steer.retract` (`{ steer_id, work_id, machine }`) retracts before any Session claims it. |
| `session.*` | Every Session-addressed operation carries `{ session_id, work_id, machine }` inline (`work_id` and `machine` required-nullable). Includes `session.ls` (bounded, optional `work_id`, `headless`, `finished`), `session.show` (subscribable), `session.open`, `session.attach`, `session.restart` (`{ session_id, work_id, machine, agent, fresh_thread, confirm_restart, creation_id }`), `session.{rename,bind}` (typed IDs, no `directory`), and `session.{transcript,transcript.chunk,live_tail,turn_diffs,turn_fork,continuity,draft.set,draft.claim,reading.handoff,image.save,steers}`. |
| `skill.*`, `flow.*` | `skill.{ls,show,customize,run}` and `flow.{ls,show,customize,run}` inspect, customize, and run Skills and Flows. |
| `memory.*`, `config.*`, `repo.*`, `usage.report` | `memory.{ls,add,edit,retire,promote,budget}`, `config.{catalog,show,get,set,unset,explain,edit,theme,scope,preview,promote}` (`config.explain`, `config.scope`, and `config.promote` scope by `work_id`), `repo.{tracker,ci,path}`, and `usage.report`. |
| `server.{status,diagnostics}`, `server.mobile.{status,configure}`, `creation.get` | Server readiness, local-socket runtime counters, local-socket phone access settings, and creation receipt lookup (`creation_id`, `work_id`, `machine`). |
| `harness.catalog` | Installed harnesses (`claude`, `codex`, `agy`, `opencode`, `pi`), each harness's `model_switch` capability (`live_model_switch` or `restart_required`), discovered models, and any per-harness `models_error`, cached on the owning Machine. Takes nullable `work_id` and `machine` selectors (`refresh: false \| true`). |

### Client envelope, idempotency, and replay

Client frames use two request types with no `select` or `sender` fields:

- **`request`:** `{ type, id, operation, idempotency_key }`
- **`subscribe`:** `{ type, id, operation, resume }`

Sending unknown fields (such as `select` or `sender`) on `request` or
`subscribe` fails strict decode with `invalid`. Dotted-path `--select` filtering
runs at the CLI output edge; a subscribed CLI read with `--select` prints a
reading only when its selected output changes.

SSH peer Machines use dedicated peer frames that separate read scope from write
launch context:

- **`peer_read`:** `{ type, id, operation, repository }` — repository-scoped
  reads over SSH with no `idempotency_key`, `sender`, `selection`, or `secrets`;
  sending a write operation on `peer_read` returns `invalid`.
- **`peer_subscribe`:** `{ type, id, operation, resume, repository }` —
  repository-scoped subscriptions over SSH carrying only `repository`.
- **`peer_request`:** `{ type, id, operation, sender, idempotency_key }` —
  forwarded writes carrying launch context, origin attribution, or `forward.env`
  secrets; sending a read operation on `peer_request` returns `invalid`.
- **Plain `request` / `subscribe` from an SSH peer:** admitted only for resident
  operations (such as terminal, Workspace shell, continuity, and explicit-`machine`
  reads like `run.ls`) that run with the receiving Machine's own store and
  environment; operations requiring `repository` or `sender` return `invalid`.

Any non-SSH or non-`machine` client sending `peer_read`, `peer_subscribe`, or
`peer_request` is refused with `invalid`.

```json
{
  "type": "peer_read",
  "id": "ws-1",
  "operation": {
    "kind": "work.show",
    "work_id": "task_00000000000040008000000000000015"
  },
  "repository": "repo_30115cfb3a8ecb51494082029703a1fa"
}
```

```json
{
  "type": "peer_subscribe",
  "id": "sg-1",
  "operation": {
    "kind": "steer.get",
    "steer_id": "11111111-1111-4111-8111-111111111111",
    "work_id": "task_00000000000040008000000000000015",
    "machine": null
  },
  "resume": null,
  "repository": "repo_30115cfb3a8ecb51494082029703a1fa"
}
```

Every `request` frame carries three distinct identities with separate roles:

- **Frame `id`:** matches one request to its response on the current connection.
- **Envelope `idempotency_key`:** deduplicates retries of writes whose catalog
  entry specifies `x-replay: "idempotency_key"` (for example, `steer.send` and
  `work.attend`). The server rejects a non-null `idempotency_key` with `invalid`
  on every read and on every `body` or `never` write.
- **Body identity (`x-replay: "body"`):** the operation body itself carries the
  deduplication key or precondition — `creation_id` on creation operations
  (`work.create`, `run.admit`, `session.restart`), `(run_step_id, generation)`
  on `run.answer`, expected revision on `session.reading.handoff` /
  `workspace.file.save` / `config.edit`, `request` on `session.open`, and
  `(workspace_id, shell_id)` on `workspace.shell.start`. Resending the exact
  same body recovers the outcome without an envelope `idempotency_key`.

Operations marked `x-replay: "never"` (such as `rental.*`) never accept an
envelope `idempotency_key` and are not safe to retry automatically. When a write
is forwarded to another Machine, the response envelope's `revisions` carries the
owning Machine's revisions so clients can fence against that owner's next
`MachineState.read_at`.

```json
{
  "type": "request",
  "id": "st-1",
  "idempotency_key": "019a0000-0000-7000-8000-000000000001",
  "operation": {
    "kind": "steer.send",
    "target": { "kind": "work", "work_id": "task_00000000000040008000000000000015" },
    "body": "Keep the retry cap at 60s.",
    "delivery": "after_turn",
    "work_id": null,
    "machine": null
  }
}
```

```json
{
  "type": "request",
  "id": "wa-1",
  "idempotency_key": "019a0000-0000-7000-8000-000000000002",
  "operation": {
    "kind": "work.attend",
    "work_id": "task_00000000000040008000000000000015",
    "attended": true,
    "machine": null
  }
}
```

```json
{
  "type": "response",
  "id": "wa-1",
  "trace_id": "4b0e1f2a-9c3d-4e5f-8a6b-7c8d9e0f1a2b",
  "result": {
    "machine_id": "home_00000000000000000000000000000002",
    "execution": {
      "work_id": "task_00000000000040008000000000000015",
      "attended": true,
      "status": "waiting",
      "failed": false,
      "primary_run": null,
      "checkpoints": [],
      "workspaces": [],
      "sessions": [],
      "primary_session_id": null,
      "sentence": "Waiting for your reply at explore."
    }
  },
  "revisions": { "planning": 13 }
}
```

An explicit `machine` pins an operation to that Machine. With `machine: null`,
operations that accept `work_id` follow the Work to its owner. A gateway
Machine does not need a local checkout of the repository to forward pathless
Work-routed reads or writes (such as `work.show`, `work.attend`, `run.admit`,
`run.answer`, `steer.send`, transcripts, files, or steer previews): it routes
from its planning store while the owning Machine resolves checkouts and verifies
repository membership.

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
  `lf ready` and unfiltered `lf machine state` consumers). Disconnected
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
  `lf machine state` and `lf ready`. Cached checkpoints stay visible
  with an “as of” time. Answering while their owner is offline returns
  `unavailable` and names the Machine.

Forwarded terminal attach tickets expire no later than the owning Machine's
ticket or 60 seconds, whichever is earlier. An attachment to a different
terminal is refused. For up to five minutes after expiry, the requesting admission
can receive `conflict` with `reason: "ticket_expired"` and request a fresh attach.
An unknown ticket and a ticket issued to another admission both return
`not_found`.

`WorkExecution.primary_session_id` names the Work's saved primary Session until
it is completed. `sessions` omits a conversation whose terminal stopped, so a
client opens this one even when no row lists it.

Rust derives `WorkExecution.status` and `WorkExecution.failed` in order of
precedence (first match wins):

1. **`stopped` (`failed: false`):** a local hold (`"Held here."`).
2. **`waiting` (`failed: false`):** an unanswered checkpoint addressed to you or
   a blocked PR landing on an active Workspace, including when you are attending
   that Work; `WorkExecution.sentence` states the cause
   (`"Waiting for your reply at <question>."`,
   `"Landing blocked: <landing.sentence>"`, or both joined with `"; "`).
3. **`working` (`failed: false`):** a primary Run in `Running` or non-person
   `Waiting` (waiting on an agent or external step, not you).
4. **`stopped`:** a primary Run in `Failed` or `Interrupted`, or an active
   Workspace with a CI incident. `failed` is `true` for a `Failed` Run or CI
   incident and `false` for `Interrupted`.
5. **`idle` (`failed: false`):** every other live row.

Unreachable or absent Machine reports never synthesize `idle`.

Send `work_id` with every `run.answer`, and set `machine` to the reporting
Machine when pinning the reply to a specific owner (or `null` to follow `work_id`
without pinning). A pinned `machine` that no longer owns the Work returns
`conflict` rather than executing on a different Machine. A null `work_id` answers
locally; a step missing from the local store in that case returns `not_found`
with the `--work` hint. `generation` is optional (`u64 | null`): UI buttons and
fenced CLI calls pass the displayed `generation` to fence against races
(`conflict` if stale), while `generation: null` reads the current waiting
generation and applies the same atomic `(run_step_id, generation)` compare-and-swap.
Send `continue` to take the step's proposal. A checkpoint that closes a loop
also accepts `advance`, `iterate`, or `blocked`. Other values return `invalid`.
Leave the envelope `idempotency_key` `null` (`run.answer` deduplicates by
`(run_step_id, generation)`).

```json
{
  "kind": "run.answer",
  "work_id": "task_00000000000040008000000000000015",
  "machine": "home_00000000000000000000000000000002",
  "run_step_id": "step_00000000000000000000000000000009",
  "generation": 1,
  "value": "continue",
  "session_id": null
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
  "work_id": "task_00000000000040008000000000000015",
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

`session_id: null` answers as the person; a non-null `session_id` records that
Session in `answered_by` as provenance. `addressee` controls checkpoint routing
and Ready notifications rather than locking who may advance the checkpoint, and
`answered_from` records the Machine that first received the reply. Inside an
agent conversation, `lf run` passes its Session ID.

For `session.image.save`, the owning Machine sanitizes the `name` hint, adds
eight random hex digits, and picks the extension from the image bytes. It
returns the checkout-relative path and byte count. The scratch directory is
excluded from Git across the clone.

```json
{
  "kind": "session.image.save",
  "session_id": "session_21fe0000000000000000000000000001",
  "work_id": "task_00000000000040008000000000000015",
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

Completing or abandoning Work closes any waiting stop, ends its live
primary Run, and clears `attended` on its Machine, so its waiting checkpoints
leave `lf ready` (`machines.state` with `status: ["waiting"]`) immediately.
Reopening restores a paused Run by opening a fresh waiting step with a new
`run_step_id`, so a delayed reply naming the pre-completion step returns
`conflict`. A Workspace or Session can still keep it in `machine.state` /
`machines.state`. When `lf work abandon` removes the checkout, it retires the
Workspace at once.

```text
$ lf machine state
Laptop
  LOO-12 (attended): Waiting for your reply at ship-review.
  LOO-14: Checked out at /Users/you/.lf/workspaces/app-30115cfb/loo-14.
mini: as of 14:22
  LOO-15 (attended): Waiting for your reply at explore.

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

`run.show`, `lf run show`, and `lf run ls` report `A later Run replaced <flow>.`
once a newer primary Run supersedes it, and surface each step's stored `session_id`,
`exit_code`, and `error` (plain and `--json`). Named Projects completed only by their
tracker and Tasks canceled only upstream stay open here.

## Updates and disabled background access

`lf install` updates the Machine without ending compatible held conversations
or running Flows. Existing agents keep their build. New conversations use the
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
unfinished Flows or agents, or once its `LF_HOME` directory is removed. Holders
started for that home also close their PTYs and exit when the directory is
removed; holders in an existing home still outlive server restarts and
`lf install`.

## Runtime diagnostics

```bash
lf server status --diagnostics --json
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
`lf page show .lf/scratch/ship-review.html` asks the server over
the local Unix socket to mint a per-page 32-byte random capability URL
(`http://127.0.0.1:<port>/<token>/f/<path>`, held only in memory, up to 256
active grants per server lifetime) and opens it in your browser so `⌘↩` and
declared action buttons speak directly to `lf server` over WebSocket.

- Each page token serves only its minted HTML build over HTTP (`404` for any
  other path or changed file). Run `lf page show` again after rebuilding. The
  token restricts its WebSocket to the page's stamped dock steer
  target and the `data-lf` operations compiled into `#lf-page` (only
  `work.create`, `work.update`, `steer.send`, and `memory.*` are ever granted)
  (pages without `#lf-page` receive zero WebSocket operations).
- `lf server status` never prints tokens, and tokens are never written to disk.
- Restarting or stopping `lf server` (including during `lf install`) invalidates
  all page tokens. Any open browser tab shows a banner
  (`Loopflow server disconnected — run lf page show <path>`) and falls back to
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
