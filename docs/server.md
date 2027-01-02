# Connect clients

```bash
lf server status               # check local client server readiness and any connection error
lf server status --diagnostics --json   # live threads, SQLite opens, spawned commands, and held facts
lf server restart              # replace the local server and refresh its login-shell environment snapshot
lf install                     # update Loopflow and keep its server registration in sync
```

Loopflow Desktop and held Task conversations connect through a local client
server on your Machine. `lf install` registers and updates it automatically:
no manual daemon setup or Tailscale configuration needed for local use.
`lf server status` is read-only. Its JSON includes the socket path, the
running build (`executable_sha256`) and [Work readiness](#server-readiness-and-stalled-work).
`ready` requires a compatible protocol and a `work.state` of `ready` or `unknown`.
Older servers that answer only the legacy probe report `unknown`.
A server [held for verification](#hold-a-machine-for-store-verification) can
report `ready`. Run `lf machine doctor` to check for a `verification-hold` warning.

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 82 requires an exact match
(`x-revision: 82`, `x-min-revision: 82`). Older clients receive `incompatible`.

Run `lf server describe --json` to see the request and response schemas.
Each operation lists its permitted callers (`x-callers`), visibility
(`x-audience`), routing (`x-runs`), and behavior (`x-effect`,
`x-subscribable`, `x-replay`).

## Pick the right command

| You want to… | Use |
|---|---|
| Run work on another computer | `lf machine add mini`, then `lf --machine mini …` |
| Update an added remote Machine to this build | `lf machine update mini` |
| Check Desktop's connection to Loopflow | `lf server status` |
| Check server threads, store opens, and spawns | `lf server status --diagnostics --json` |
| Restart the server to pick up shell startup changes | `lf server restart` |
| Install or update Loopflow and its server | `lf install` |
| Hold a Machine for read-only store verification | `lf install --hold`, `lf server hold`, `lf server resume` |

Machine commands choose **where work runs**. The server opens files and
shells on the Machine hosting the Workspace. It keeps idle SSH connections
for a minute. To check reachability before dispatch, `run.admit`, `run.answer`,
`run.continue`, `run.pause`, `work.abandon`, `work.auto`, `work.claim`, and
`work.unassign` each open a fresh connection.

Work trees and the board read this Machine's store (`work.ls`).
`machines.state` (`lf machine state`, and `lf ready` with
`status: ["waiting"]`) combines this Machine with every live registered Machine.
Ordinary CLI commands work without the server; opening a Task or Wave
conversation is the exception because the server starts its held agent.

Connected views share the server's live observations of processes, Git state,
PR/CI status, and repository files, updating automatically as things change on
disk or on GitHub.

## Keep working through a connection loss

- **Live views.** Desktop and Mobile keep cached data visible while they
  reconnect, even if the server was unreachable at launch. If a connection
  delivers no first reading within 15 seconds, Loopflow tries again. The delay
  between attempts grows to 4 seconds. On reconnect, the server confirms the
  current reading even if nothing changed. Backgrounding Mobile pauses retries.
  A server refusal, incompatible protocol, or unreadable response ends that
  subscription with an error.
- **Task edits.** Complete, Claim, and Move show immediately and retry after
  link loss with the same envelope `idempotency_key` so the
  server can return a saved answer. The retry delay starts at 250 ms and doubles
  up to 4 seconds. Desktop Task edits have a 60-second wall-clock retry deadline
  before reporting the change as unconfirmed. Mobile and Desktop's Work memory editor
  retry for up to 24 hours or until the Machine answers or the edit is cancelled.
  Their edit controls disable after about 10 seconds offline
  ([Changes show at once](surfaces.md#changes-show-at-once)). On iPhone, tapping
  **Undo** immediately restores the row. Mobile sends Reopen with its own key
  only after Complete succeeds, even across a reconnect. If the Machine can’t
  confirm completion, Mobile refreshes the Work and leaves Reopen unsent.
- **Checkpoint replies.** After a link loss during `run.answer`, Desktop and
  Mobile mark the reply as unconfirmed and use `checkpoint.get` to check what
  was recorded. Automatic recovery only reads the original checkpoint.
- **Desktop panes.** Agents and shells run in a separate **holder** process.
  When the server restarts, Desktop reconnects to the same terminal and
  catches up on buffered output. It discards keystrokes typed during the
  outage. You can [keep reading and drafting](surfaces.md#keep-reading-through-a-reconnect)
  while you wait.
- **Closing Desktop.** Quitting Desktop leaves the server, holders, and running
  Flows untouched. After a logout or reboot, the server automatically restarts
  active Task work sessions and runs
  ([after a kill or reboot](sessions.md#auto-recovery-after-a-kill-crash-or-reboot)).

## Recover a submitted creation

Loopflow Mobile saves each Work request before sending it. After a lost
reply, Mobile checks `creation.get` on the original Machine at launch, on
reconnect and on pull-to-refresh. It resends with the same ID only if the
Machine reports no receipt or returns `continue`. A failed lookup leaves
the request pending. For `inspect`, [Mobile](surfaces.md#loopflow-mobile)
shows the explanation on the Task or in a Notice if the Task is gone.

The Machine files Work and its receipt in one transaction. If filing fails
and the Machine confirms under the creation lock that the receipt is absent,
it returns a refusal with the cause. The client can stop retrying. If the
receipt exists or the check fails, the outcome may still be unknown.

A pre-filing refusal for `work.create` can signal a
[missing default agent](#missing-default-agent) (when `run: true`) or a
[missing or removed checkout](#missing-or-removed-checkout).

If the Task was saved but its conversation failed to start, `work.create`
and `lf work create --run --json` return the receipt with the cause in
`launch_error`. The CLI exits nonzero and prints `lf resume --work <ID>`.
Use that command after recovery. Replaying the creation ID returns the saved
Task without launching again. `launch_error` is null on replay, on success,
and when no launch was requested.

Before forwarding `run.admit`, the gateway records the destination Machine.
Retries and `creation.get` lookups go to that Machine even if the Work moves.
The gateway preserves `agent_selection` and `checkout_missing` refusals even on
retry. If the original Machine is unreachable, the gateway reports an unknown
outcome.

Run `lf server receipt <request-id> --json` on the gateway to inspect a
[receipt](../tests/fixtures/dto/creation_lookup.json) without retrying.
Use `--origin-machine <id>` to query one Machine directly. If the gateway
has no receipt or dispatch record, `--task <work-id>` follows the Work to
its current owner. This flag requires the full Work ID.

```sh
lf server receipt req-1 --task task_00000000000040008000000000000012 --json
```

- **Task created; start unconfirmed:** the Task exists, but launch confirmation
  was lost. Inspect its status and Run history before starting anything.
- **Conversation change unconfirmed:** a new-thread request was interrupted
  while stopping the previous provider. Check the receipt before trying again.
  Recovery never repeats the stop.

For CLI scripts, pass `--request-id <id>` to `lf work create`. Inspect the
result with `lf server receipt <id> --json`. A Work creation receipt has
`kind: "work.create"`. A missing receipt prints `null`.

## Execution reads and writes

Desktop, iPhone, and browser review pages use the same execution reads and
writes as the CLI. For example, Laptop can show a checkpoint on mini and
forward the reply.

On iPhone, **Waiting** subscribes to `machines.state` with `status: ["waiting"]`
over the paired Machine's existing connection. It keeps the last report from
each offline Machine and enables answers only when that Machine reports live.
The phone sends `run.answer` with `work_id`, the reporting `machine`,
the displayed `run_step_id` and `generation`, `reason: null`, and
`session_id: null`. If the link
drops before confirmation, Mobile keeps the question and calls `checkpoint.get`
with the same Machine, Work, step and generation on reconnect or relaunch,
even after the checkpoint leaves **Waiting**. A `waiting` result can precede
the original write. Mobile keeps the reply unconfirmed and never resends it
automatically. Opening a reported Session's transcript pins the read to the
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
{
  "machines": [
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
              "auto": false,
              "status": "waiting",
              "failed": false,
              "status_word": "Waiting",
              "completion": null,
              "primary_run": { "...": "..." },
              "agent": null,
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
          "disk": null,
          "repositories": [
            {
              "repository_id": "repo_30115cfb3a8ecb51494082029703a1fa",
              "path": "/src/loopflow",
              "standing": "current",
              "launchable": true,
              "found_at": [],
              "sentence": "Checkout at /src/loopflow."
            }
          ]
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
  ],
  "set_aside": {
    "state": "unknown",
    "sentence": "No reading from gpu-box (unreachable: Connection refused)"
  }
}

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

$ lf work diff LOO-12 src/retry.rs --json
{
  "base_commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "head_commit": null,
  "path": "src/retry.rs",
  "patch": "@@ -1 +1 @@\n-const CAP_SECS: u64 = 120;\n+const CAP_SECS: u64 = 60;\n",
  "binary": false,
  "truncated": false
}
```

Every wire Work ID field takes a typed `WorkId` (a UUID with an optional
`repo_`, `proj_`, or `task_` prefix) or `null` where nullable — including
`creation.get` and `harness.catalog` (which require both `work_id` and
`machine`), `tracker.sync` with `target.kind: "claim"`, and `rental.place`.
Passing a tracker identifier such as `LOO-1` or another non-ID string fails
decoding with `invalid` before touching storage:

```json
{"type":"request","id":"ts-1","idempotency_key":null,"operation":{"kind":"tracker.sync","directory":"/src/loopflow","target":{"kind":"claim","work_id":"LOO-1"}}}
```

```json
{"type":"error","id":null,"code":"invalid","sentence":null,"machine":"invalid id: …","data":null,"revisions":null}
```

Every wire `RepositoryId` field takes a `repo_<uuid>` string — including
`repository` on `memory.*`, `repositories.set` (`relocate`), `repo.checkout`,
`plan.tracker`, `rental.place`, and `peer_*` frames, and `id` on `repo.path`.
Passing a path, repository name, or bare UUID fails decoding with `invalid`
before touching storage:

```json
{"type":"request","id":"rp-1","idempotency_key":null,"operation":{"kind":"repo.path","id":"github.com/acme/app"}}
```

```json
{"type":"error","id":null,"code":"invalid","message":"…","data":null,"revisions":null}
```

| Operation | What it returns or changes |
|---|---|
| `work.ls` | Subscribable planning tree (`{ root, depth, include_ended }`) returning `WorkList` (`{ works, routes, revisions }`). Starts at `My Work` when `root` is null. Depth counts levels below the root and is capped at 64. The root stays visible when ended subtrees are pruned (`include_ended: false`). Each `Work` carries a required `kind` (`personal_root`, `repository`, `area`, or `task`), optional typed modalities (`repository`, `tracker`, `doc`, `chat`), and `ended`, `rank`, and `owner`. The required [`routes` map](work.md#work-list-json) gives the default `work.attend` Machine ID for each Work ID with a resolved route. Route changes trigger a new reading even at the same `revisions.planning`. |
| `work.show` | Subscribable detail for one `work_id` returning `WorkDetail` (`work`, `lineage`, `brief`, `memory`, `settings`, `comments`, `spend`, `execution`). `execution` is nullable and carries what the answering Machine observes locally (Workspaces, primary Run, Sessions, checkpoints) for locally owned or unowned repository Work, never a peer reading. |
| `work.attend` | Takes `{ work_id, attended, machine }` and returns `WorkAttendance` (`{ machine_id, execution }`). Sets attendance on the [named Machine](#attend-example). With `machine: null`, the server resolves the default route at write time using the same rule as `work.ls`. |
| `work.auto` | Sets Auto (`true` or `false`) on the owning Machine for `{ work_id, auto, reason, machine }`. Turning Auto on checks [ownership](#task-held-by-a-teammate) and the [checkout](#missing-or-removed-checkout) before writing `auto` or admitting a Run; turning it off needs no checkout and returns `unavailable` on an unreachable owner rather than no-oping locally. Auto (run through checkpoints and merge without waiting) is distinct from Attend (route checkpoints to you). |
| `work.review` | Takes `{ work_id, landed_limit, landed_after, machine }` and returns [Review pages and landed work](work.md#review-pages-and-landed-work). Use `null` for the default limit, first page and local Machine. The selected Machine returns live pages from bound Workspaces and unbound Workspaces hosting Sessions listed in the subtree, alongside synced landings and follow-ups. It includes retained pages from `<lf_home>/review/<work_id>/` once the last bound Workspace closes. Each row in `pages[]` and `landed[].pages[]` carries a required-nullable `title` read from the page’s `<title>` tag (`null` when absent, empty, or equal to the file stem). Each `landed[]` row carries `open` (`true` while the Work is still open) and `landed_at` (using the synced merge time when known). Each published PR in `follow_ups[].pull_request` includes `merged_at` (Unix seconds or `null`). Never calls GitHub. |
| `work.review.page` | Takes `{ work_id, path, machine }` and returns `RetainedReviewPage` (`{ work_id, path, html, modified_at }`) from `<lf_home>/review/<work_id>/<path>` (up to 8 MiB including embedded captures). Returns `not_found` when missing or expired. |
| `work.review.pr` | Takes `{ work_id, machine }` and returns `LandedPr` (`{ title, merge_commit, merged_at, body }`), taking `merged_at` from the synced PR when known, checking local `pull_requests` first, and falling back on demand to cached `gh api` reads for `github.com` PR URLs. [`body.state`](../tests/fixtures/dto/contract_work_review_pr.json) is `available` with `body.text`, `empty`, or `unavailable` with `body.reason`. |
| `work.create` | Takes `creation_id` and `follows` in the body. Send `null` for ordinary Work or `{ work_id, kind }` to link the new Work to landed Work in the same repository (synced across Machines through the hub). The kind is `follow_up` or `revert`. Returns `task`, `graph`, `session_id`, `milestone`, `session`, `parent`, `worktree`, `branch`, and `launch_error`. Every field on the answer and its Tasks must be present, including nulls. Checks the [checkout](#missing-or-removed-checkout) before filing. See [creation recovery](#recover-a-submitted-creation). |
| `work.completion` | [Preview open children](#previewing-and-settling-open-children) for `{ work_ids, ending }` (`"complete"` or `"abandon"`) once on this Machine. |
| `work.abandon` | Takes `{ work_id, children }` and returns [`AbandonOutcome`](#previewing-and-settling-open-children). Runs on the Machine holding your claim (`x-runs: "on_holder"`), or here if none does. Succeeds on [earlier-ID Work](work.md#earlier-tasks-after-rebinding) without rebinding. |
| `work.{update,complete,reopen,claim,unassign,move}` | ID-only Work planning mutations. `work.complete` takes [`{ work_id, children }`](#previewing-and-settling-open-children). `work.move` takes `{ work_id, machine }`. On [earlier-ID Work](work.md#earlier-tasks-after-rebinding), `work.update` returns `conflict` naming `lf repo --bind <earlier-id>`, while `work.complete` and `work.reopen` succeed without rebinding. |
| `work.link.{ls,add,rm,sync,resolve}` | Lists, attaches, removes, and syncs external tracker links on a `work_id`, or resolves a `loopflow://` address (`work.link.resolve`) through the same Rust resolver as `lf open --link --json` (including `?path=<file>&line=<n>`). Every [link target](../tests/fixtures/dto/work_links.json) field must be present, including nulls. `repo_id` and `task_id` each hold a `WorkId` or `null`. |
| `work.proof` | Takes `{ work_id, machine }` and returns up to 64 recent verification receipts across up to 24 Sessions (at most 500 tool items or 16 transcript pages per Session), with `outcome` (`passed`, `failed`, `running`, or `unknown`), `stale_after_edits`, and `truncated`. |
| `workspace.*` | `workspace.ls` lists Workspaces for `{ work_id, machine }`. `workspace.{commit,sync}` commit and sync branch changes. `workspace.shell.{start,attach,close}` manage shells by `(workspace_id, shell_id)`. |
| `workspace.changes` | Lists changed files, commits, and scratch paths for `{ workspace_id, base, head, machine }`. See [Reading Workspace diffs](#reading-workspace-diffs). |
| `workspace.diff` | Returns a patch for `{ workspace_id, path, base, draft, head, machine }`. See [Reading Workspace diffs](#reading-workspace-diffs). |
| `workspace.files.{ls,find,grep,symbols,watch}`, `workspace.file.{read,save}` | The hosting Machine resolves `workspace_id` to its live checkout, bound or unbound. Use `max_bytes` to cap reads and the returned `revision` to save edits. See [Saving Workspace files](#saving-workspace-files). |
| `workspace.files.find` | Returns `WorkspaceFileInventory` (`{ paths, truncated }`). Search includes ignored files under `.lf/scratch/`. Use `work.review` for compiled pages and `workspace.files.watch` for change stamps in `scratch_files`. |
| `workspace.files.watch` | Subscribes to file and scratch changes for `{ workspace_id, machine }`, returning `WorkspaceFilesRevision`. Keeps the subscription open across filesystem watch refusals and absent checkouts. See [Watching Workspace files](#watching-workspace-files). |
| `machines.state` | Returns [`FleetState`](#machine-routing). The `status` filter (`waiting`, `working`, `stopped`, `idle`) applies to execution in `machines` and leaves `set_aside` intact. `lf machine state --json` passes `status: null` and `lf ready --json` passes `status: ["waiting"]`. |
| `machine.{state,ls,doctor}` | `machine.state` returns local `MachineState` with `observed_at`, `read_at` (the `planning` revision read in the snapshot), `works`, `unbound_workspaces`, `unbound_sessions`, `provider_limits`, `disk` (`null` when healthy, or `{ condition: "warning" | "unknown", sentence }`), and `repositories` (each registered checkout's `repository_id`, `path`, `standing` — `current`, `earlier_id`, `not_selected`, `checkout_missing`, or `temporary` — `launchable`, `found_at`, and verbatim `sentence`). See [Session ownership](#session-ownership). A `status` filter retains matching `works`, clears both unbound lists, and passes active provider waits, `disk`, and `repositories` through. `machine.ls` lists registered Machines; `machine.doctor` runs the ledger self-audit. |
| `machine.file_access` | Returns [file access for a new holder](security.md#macos-file-access-tcc) on this Mac (`{ subject, full_disk, sentence, warning, settings_url }`) or `null` off macOS. |
| `run.{admit,continue,ls,show,pause,answer}` | `run.continue` (`{ work_id, flow, from, agent, machine }`, what `lf run <ID> --from` does) continues the Work's primary Run or starts one; `run.admit` refuses while a primary Run stands. `run.admit` admits a primary Run (`{ creation_id, work_id, machine, flow, from, agent, approve }`) without client `directory`. Both check [ownership](#task-held-by-a-teammate), the [checkout](#missing-or-removed-checkout), [selected plan](work.md#earlier-tasks-after-rebinding) (`conflict` on earlier-ID Work), and [agent selection](#missing-default-agent) before admission. `run.ls` lists Runs (for a `work_id`, an explicit `machine`, or this Machine); `run.show` (`{ run_id, work_id, machine }`) returns a Run with `status`, its named or frozen ephemeral Flow, and steps carrying `session_id`, `exit_code`, `error`, and typed `stop` (`checkpoint` or `external_wait`); `run.pause` holds or stops a Work's Run (`work_id`); [`run.answer`](#answering-a-checkpoint) checks for a live checkout and commits a reply to a waiting checkpoint. |
| `checkpoint.get` | Read-only check for an exact `(run_step_id, generation)` with `work_id` and pinned `machine`. Returns `waiting`, `answered` (with the winning `CheckpointAnswer`), `stale`, or `not_found`. |
| `steer.{send,preview,get,retract}` | `steer.send` sends an `immediate` or `after_turn` steer to a Work or Session. Include required-nullable `sender_session_id` (`LfSessionId` or `null`): on a Task steer, a non-null ID omits that Session from delivery, wakes, and receipts; empty or whitespace-only values return `invalid`; non-Task targets ignore it. Set `work_id` to the Session's Work for routing, or `null` for a Work target. A `machine` pin on either `steer.preview` or `steer.send` selects that Machine, including the gateway itself. On the first attempt, an unpinned remote Task can fall back locally if the connection fails to open (`reached: "shared" \| "here"`, `runs_on`). An unreachable pinned Machine returns `unavailable` before dispatch. [Retry a steer after a lost reply](#retry-a-steer-after-a-lost-reply). `steer.get` (`{ steer_id, work_id, machine }`) reads or subscribes to delivery status. `steer.retract` takes the same fields and retracts before any Session claims it. |
| `session.*` | Every Session-addressed operation carries `{ session_id, work_id, machine }` inline (`work_id` and `machine` required-nullable). Includes `session.ls` (bounded, optional `work_id`, `headless`, `finished`), `session.show` (subscribable), `session.open` (`{ session_id, request, rows, cols, work_id, machine, settings, placement, take_over }`), `session.attach`, `session.restart` (`{ session_id, work_id, machine, agent, fresh_thread, confirm_restart, creation_id }`), `session.{rename,bind}` (typed IDs, no `directory`), and `session.{transcript,transcript.chunk,live_tail,turn_diffs,turn_changes,turn_patch,turn_file,turn_fork,continuity,draft.set,draft.claim,reading.handoff,image.save,steers}`. [Turn reads and forks](#reading-turn-changes-patches-and-files) work after checkout removal. `session.turn_fork` returns `work` as a `WorkId`. |
| `skill.*`, `flow.*` | `skill.{ls,show,customize,run}` and `flow.{ls,show,customize,run}` inspect, customize, and run Skills and Flows. Both check [agent selection](#missing-default-agent) before launch. Flow compilation errors return `invalid`. |
| `config.*` | `config.{catalog,show,routes,get,set,prefer,unset,explain,edit,theme,scope,preview,promote}`. See [Skill routing and preferences](#skill-routing-and-preferences) for `config.show`, `config.routes`, and `config.prefer`. Explain, scope, and promote accept `work_id`. Shared `.lf/config.yaml` is read-only, including for previews. `config.scope` reports `editable` per file and `can_promote` per slot. `config.promote` moves a Wave override to the repository section of `.lf/config.local.yaml` and previews a single `path` and `patch`. `config.theme` returns the global `theme` declaration and any matching regular UTF-8 theme files (≤ 256 KiB) for the declared names plus `Loopflow Light` and `Loopflow Dark` from `$LF_HOME/themes` and `$XDG_CONFIG_HOME/ghostty/themes`. |
| `memory.*` | All except `memory.budget` (which takes `directory`) use `repository` (`RepositoryId`). `memory.ls` takes `work_id`, `local`, and `retired`. `memory.add` takes `work_id` and `body`. Edit, retire, and promote take the note's `id`. Edit also requires `body` and promote requires `target` (an ancestor's `WorkId` or `null` for one level up). The registered plan works without a checkout folder. Unknown or removed registrations return `not_found` with reason `checkout_missing`. Unresolved or foreign Work IDs, changed repository selections, and mismatched peer repositories return `invalid`. |
| `repo.*`, `usage.*` | `repo.{tracker,ci,path}`, `usage.report`, and [`usage.repositories`](#repositories-and-usage). |
| `repositories.{get,set}` | Read [repository membership](#repositories-and-usage) on this Machine (`repositories.get`), or change membership and relocate or forget checkouts on this Machine or a connected peer (`repositories.set`). |
| `server.{status,diagnostics}`, `server.mobile.{status,configure}`, `creation.get` | [Server and Work readiness](#server-readiness-and-stalled-work), local-socket runtime counters, local-socket phone access settings, and creation receipt lookup (`creation_id`, `work_id`, `machine`), returning `CreationReceipt` (`kind: "work.create" \| "run.admit" \| "session.new"`, `task_id: WorkId \| null`) or `null` when absent. |
| `harness.catalog` | Installed harnesses (`claude`, `codex`, `agy`, `opencode`, `pi`), each harness's `model_switch` capability (`live_model_switch` or `restart_required`), discovered models (`id`, `monospace`, `is_default`), and any per-harness `models_error`, cached on the owning Machine. Takes `work_id`, `machine`, and `refresh: false \| true`. |

### Client envelope, idempotency, and replay

Every frame below carries `type`, `id`, and `operation`. Send `null` for unused
`resume` and `idempotency_key` fields. Unknown fields such as `select` return
`invalid`. The CLI applies `--select` to the output and prints a subscription
update only when the selected value changes.

| Frame | Additional fields | Purpose |
|---|---|---|
| `request` | `idempotency_key` | One read or write |
| `subscribe` | `resume` | Watch a read |
| `peer_read` | `repository` | Read within a repository over SSH |
| `peer_subscribe` | `repository`, `resume` | Watch a read within a repository over SSH |
| `peer_request` | `sender`, `idempotency_key` | Forward a write with origin or launch context over SSH |

Only SSH clients of kind `machine` can send `peer_*` frames. A write on
`peer_read` or a read on `peer_request` returns `invalid`. A peer can use plain
`request` and `subscribe` for operations that need only the receiving Machine's
store and environment, such as `run.ls` with a named Machine and no Work.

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
  `work.attend`). For generic `idempotency_key` writes, the server records the
  remembered answer after the write finishes (best-effort if the process crashes
  before recording); `work.attend` records its `idempotency_key` atomically
  inside the attendance transaction. The server rejects a non-null
  `idempotency_key` with `invalid` on every read and on every `body` or `never`
  write.
- **Body identity (`x-replay: "body"`):** the operation body itself carries the
  deduplication key or precondition — `creation_id` on creation operations
  (`work.create`, `run.admit`, `session.restart`), `(run_step_id, generation)`
  on `run.answer` (applied atomically by the write itself), expected revision on
  `session.reading.handoff` / `workspace.file.save` / `config.edit`, `request`
  on `session.open`, and `(workspace_id, shell_id)` on `workspace.shell.start`.
  Resend the same body without an envelope key. `workspace.file.save`
  checks the revision again, so a retry can return a stale-revision refusal.

Operations marked `x-replay: "never"` (such as `rental.*`) never accept an
envelope `idempotency_key` and are not safe to retry automatically.

A successful write returns `revisions: { "planning": N }` from the Machine
that applied it, even if the counter stayed put or a gateway forwarded the
request. Desktop keeps the Attend preview until that Machine's live
`MachineState.read_at` reaches `N`. Mobile joins the paired
Machine's live state with `WorkList.revisions` and uses the lower revision.
Changes to `sessions`, `history`, or other domains never delay release.

A refused write also returns `{ "planning": N }` if `planning` advanced while
it ran. Otherwise it returns `revisions: null` and clients roll back immediately.
Reads also return `revisions: null`.

#### Retry a steer after a lost reply

Suppose Laptop forwards this instruction to mini for LOO-15. The reply
gets lost after mini saves it. Reconnect to Laptop and repeat the request
with `id: "st-2"`, keeping the same `idempotency_key` and exact `operation`.
LOO-15 gets one comment and one steer, even if the Task has since moved.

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
    "sender_session_id": null,
    "work_id": null,
    "machine": null
  }
}
```

The retry returns the original `steer_id`, delivery receipt and mini's
`revisions.planning`, even after a server restart or the 24-hour answer cache
expires. If mini stopped after saving but before recording delivery details,
the receipt confirms only the save. For current delivery after a move,
use `steer.get` with the original Machine's ID in `machine`. A Work lookup
alone follows the current owner.

Retry through the same gateway. Both Machines must have been upgraded
before the original send and still have their receipts. Once the Machine has
saved the steer, changing any `steer.send` field under the same key returns
`invalid` with `data.reason` set to `"idempotency_conflict"`. A cached refusal
or pending gateway dispatch alone does not prove a send. Wrapping the same
saved steer in `performance.write` adds work counts to the reply. A fresh
key sends a second instruction, even with identical text.

If Laptop cannot confirm the result with mini, it returns `outcome_unknown`.
Keep the keyed request for explicit retry. Treat an unreadable receipt the
same way. A refusal on a later connection cannot rule out an earlier save.

With `idempotency_key: null`, Laptop reports `outcome_unknown` on a lost
peer reply and stops. Check the Task or Session before sending again.

#### Draft identity and sent-draft fencing

Generate a stable `SessionDraft.id` (1–128 UTF-8 bytes) for each draft.
Include `draft_id` in every `session.draft.set` and `session.reading.handoff`
request. Use `null` when clearing or omitting the draft.

A transfer preserves the ID, assigns a fresh `revision`, and records the ID
in `SessionContinuity.claimed_draft_id`. A manual clear leaves this marker
in place. On reconnect, keep your draft if you still hold that ID. If another
seat holds it or the marker matches, clear confirmed text and keep any
unsaved edits under a new ID.

Send with that ID as the `steer.send` envelope’s `idempotency_key`. The
Machine clears the matching live draft and `claimed_draft_id` and uses the
saved receipt to reject later draft writes, whether or not the server
restarted. For example, saving a sent draft returns the following conflict.

```json
{
  "type": "request",
  "id": "ds-1",
  "idempotency_key": null,
  "operation": {
    "kind": "session.draft.set",
    "session_id": "session_21fe0000000000000000000000000001",
    "work_id": "task_00000000000040008000000000000015",
    "seat": { "id": "seat_mac_1", "device": "Mac" },
    "draft_id": "019a0000-0000-7000-8000-000000000001",
    "text": "Keep the retry cap at 60s.",
    "machine": null
  }
}
```

```json
{
  "type": "error",
  "id": "ds-1",
  "code": "conflict",
  "sentence": "This draft was already sent.",
  "machine": null,
  "data": { "reason": "draft_sent" },
  "revisions": null
}
```

#### Attend example

This request clears attendance on a peer even if the gateway has no local
record of the repository. The peer also accepts `personal_root`,
Org Areas, and Tasks known only to that peer.

```json
{
  "type": "request",
  "id": "wa-1",
  "idempotency_key": "019a0000-0000-7000-8000-000000000002",
  "operation": {
    "kind": "work.attend",
    "work_id": "repo_30115cfb3a8ecb51494082029703a1fa",
    "attended": false,
    "machine": "home_00000000000000000000000000000002"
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
      "work_id": "repo_30115cfb3a8ecb51494082029703a1fa",
      "attended": false,
      "auto": false,
      "status": "idle",
      "failed": false,
      "status_word": null,
      "completion": null,
      "primary_run": null,
      "agent": null,
      "checkpoints": [],
      "workspaces": [],
      "sessions": [],
      "primary_session_id": null,
      "sentence": "Idle here."
    }
  },
  "revisions": { "planning": 13 }
}
```

An unknown or offline `machine` returns `unavailable`. If the target Machine
cannot find the Work, it returns `not_found` without recording a receipt.
Retrying with the same key preserves any newer attendance change. Reusing
the key for a different `(work_id, attended)` returns `invalid`.

### Error frames

Every `error` frame requires both text keys. Either can be null, but at least
one must be a string.

- `sentence` contains Loopflow’s plain-text guidance, including commands to
  run without Markdown backticks. When a Machine reports `outcome_unknown`,
  it ends the guidance with “Inspect the affected work before retrying.”
  Relays preserve the original text, so an older peer may omit this guidance.
- `machine` contains verbatim diagnostics such as Git output, SQLite errors,
  or the echoed command that failed. The Machine ID belongs in `data.machine_id`.

```json
{
  "type": "error",
  "id": "wu-1",
  "code": "outcome_unknown",
  "sentence": "The request may have gone through. Inspect the affected work before retrying.",
  "machine": "database is locked",
  "data": null,
  "revisions": null
}
```

Desktop and Mobile show `sentence` above the monospace diagnostic—selectable in
callouts and on iPhone, and copyable from the context menu in Desktop Notices.
The CLI prints both on stderr, separated by a space if `sentence` ends in
`.`, `!`, or `?` and by a colon and space otherwise.

Branch on `code` and `data` without parsing either text field. For example,
a stale transcript cursor returns `invalid` with `data.reason` set to
`"cursor_expired"`.

### Missing default agent

Without an agent preference, the owning Machine can choose automatically
only when exactly one supported harness is installed. Otherwise, a Skill
that needs an agent causes `skill.run`, `flow.run`, `run.continue`, or
`run.admit` to refuse before creating a Workspace, Run, receipt, or checkout.

```json
{
  "type": "error",
  "id": "run-1",
  "code": "unavailable",
  "sentence": "No agent selected. Use -a <harness> for this command or lf set --global default_agent <harness> to save a preference (claude, codex, opencode, pi, agy). Without a preference, exactly one supported harness must be installed.",
  "machine": null,
  "data": { "reason": "agent_selection" },
  "revisions": null
}
```

Offer the installed harnesses from `harness.catalog`. Pass `agent` on the
request or save `default_agent` with `config.set` (`personal_global`) and
retry. For `work.create`, save the preference first. Use a new `creation_id`
for `work.create` and `run.admit`. If no choices are available, show the
Machine’s refusal.

A Flow checks only Skills reachable from its starting step, including
routers, possible branches, loop targets, and steps beyond checkpoints.
A Skill or occurrence can supply its own agent. Runs that immediately park
or end and replays with an existing receipt skip the check.

### Skill routing and preferences

Read every catalog Skill's resolved launch order for a `Destination` in one
`config.routes` call. For `work` destinations without a local checkout (such as
`My Work`), the server resolves built-in Skills.

```json
{"type":"request","id":"cr-1","idempotency_key":null,"operation":{"kind":"config.routes","destination":{"kind":"work","work_id":"task_00000000000040008000000000000015"}}}
```

```json
{
  "implement": {
    "kind": "resolved",
    "agent_order": { "order": ["pi"], "pinned": true },
    "source": { "kind": "work_setting", "work_id": "task_00000000000040008000000000000015" }
  },
  "kickoff": {
    "kind": "resolved",
    "agent_order": { "order": ["claude:fable", "claude:opus", "claude:sonnet", "claude:haiku"], "pinned": false },
    "source": { "kind": "personal_root" }
  },
  "review": { "kind": "unselected" },
  "broken-skill": { "kind": "invalid", "error": "invalid agent: unknown" }
}
```

A missing Work fails the read. A broken Skill returns `invalid` for that row
alone. Each `resolved` row includes the full launch order, whether an `agent`
pin applies, and the deciding `source` (`null` if the layer has no registered
identity). Every `config.show` inspection includes the same `agent_order`
field, with `null` for an unselected agent.

Use `config.prefer` to save or clear a Skill's preference.

```json
{"type":"request","id":"cp-1","idempotency_key":null,"operation":{"kind":"config.prefer","destination":{"kind":"work","work_id":"task_00000000000040008000000000000015"},"skill":"implement","agent":"codex"}}
```

`agent` is required. Send a plain string to set `skills.<skill>.default_agent`
and remove the same-scope `skills.<skill>.agent` pin in one write. Send `null`
to clear both. The result is the `default_agent` declaration.
`work`, `personal_global`, `personal_repo`, and `personal_wave` are editable.
`shared_repo` is read-only.

### Missing or removed checkout

The owning Machine needs a registered Git main checkout for `run.admit`,
`run.continue`, `work.create`, turning Auto on, and answering a waiting
checkpoint. If the saved path no longer resolves to a main Git checkout,
cannot be read, or the registration was removed, the Machine refuses
before starting a Run process or writing a Workspace, Run, receipt, or Auto mark.
Admission never clones.

The [refusal](../rust/loopflow-execution/tests/fixtures/dto/server/error_checkout_missing.json)
has code `not_found`, `data.reason` set to `checkout_missing`,
`data.repository_id`, and `data.machine_id`. The Machine that refused the
action sends its own ID, or `null` if it cannot read its saved identity.
Older revision-49 peers may omit `machine_id`.

If the Machine cannot resolve the path or inspect `.git` due to an I/O error,
`sentence` begins with `Checkout unreadable at <path>.` and `machine` carries
the OS error verbatim. The Machine skips the `repo_root` scan and omits
**Locate…** and `git clone` guidance.

Display `sentence` (and `machine` when present) for
[recovery instructions](troubleshooting.md#checkout-missing-or-removed).
When the Machine finds a moved checkout under `repo_root`, `sentence` lists
each match and suggests **Reconnect** or `lf repo --relocate` instead of
cloning, with `machine: null`.
Match `data.machine_id` to the `machine` key in `machines.state` and
`data.repository_id` to a registration on that Machine. To reconnect, send
that Machine ID and a live `found_at` path to `repositories.set` with
`change.action: "relocate"`. If `machine_id` is missing or null, show the
guidance without offering Reconnect. A null target selects the gateway.
Use `work.show` for the remote URL.

Fix or reconnect the checkout before retrying the refused action. For `work.create`
and `run.admit`, retry a definite refusal with a new `creation_id`.
If a retry of `run.admit` already has a receipt and the checkout is unusable,
the Machine returns `outcome_unknown`. Inspect the receipt with `creation.get`
before submitting another request.

Explicit arrival with an origin (`work.move` or `session.receive`) can
restore a removed registration. See [moving Work](ops.md#ssh-machines-pools-and-on-demand-rentals).

### Task held by a teammate

`run.admit`, `run.continue`, `work.auto` (`auto: true`), and `session.bind`
return `conflict` when a teammate holds the Task. The refusal’s `sentence`
names the holder and gives the claim command. Clients can identify this case by
`data.reason = "held_by_another"`. `data.owner` carries the Task owner.

Call `work.claim` to take over ownership, then retry. A refused admission
leaves its `creation_id` available for reuse. Replaying a completed
`run.admit` returns the recorded result without starting another Run.

### Unshared live Session

[`session.open`](../rust/loopflow-execution/tests/fixtures/dto/server/session_open.json)
requires a `take_over` boolean. Opening a shared terminal adds a viewer.
For an unshared client that is running or whose status is unknown,
`take_over: false` leaves the client running and returns a
[`conflict`](../rust/loopflow-execution/tests/fixtures/dto/server/error_take_over_required.json).
Offer **Take over…** only when `data.reason` is `take_over_required` and
`data.session_id` matches the requested Session. Show `data.summary` in the
terminal and `data.cost` in the confirmation.

Send `take_over: true` once per explicit confirmation. Desktop sends a
`take_over` action over `LF_SERVER_STATUS` so the waiting pane can repeat
`session.open`. Mobile repeats the request directly. The CLI requires
`lf resume <session> --take-over`. Recovery and wake always use `false`.

After `outcome_unknown`, check for a held terminal before trying again.
The next `session.open` starts with `take_over: false`.

### Previewing and settling open children

Send `work_ids` and `ending` (`"complete"` or `"abandon"`) to
[`work.completion`](../rust/loopflow-execution/tests/fixtures/dto/server/work_completion.json).
The Machine reads one SQLite snapshot without contacting GitHub. It keeps
the first occurrence of each ID in request order and skips unknown IDs,
ended Work, repositories and the personal root.

The [preview](../rust/loopflow-execution/tests/fixtures/dto/server/work_completion_answer.json)
skips parents with a recorded unmerged PR only for `"complete"`. Each parent
with open children outside the selection appears in `parents` with its
`work`, those direct `children` and the nearest open ancestor outside the
selection as `destination` (`null` for top level).

- `descendants` lists open descendants of those parents, stopping at selected Work.
- `all_merged` is true when the list is nonempty and every listed Work has a
  recorded merged PR.
- `open_grandchildren` is true when the list extends beyond direct children.

An absent registry gives the same empty lists and false flags as a selection
without open children.

Send one [`work.complete`](../rust/loopflow-execution/tests/fixtures/dto/server/work_complete_children.json)
or [`work.abandon`](../rust/loopflow-execution/tests/fixtures/dto/server/work_abandon_children.json)
per Work, children first. Send `children: null` for no choice. Otherwise
send `{ policy, seen }` with the preview’s full `descendants` array as `seen`
on every write. The CLI uses `seen: null` to accept whatever is open.

- `rehome` moves direct children with their subtrees. Only direct children
  must appear in `seen`.
- `abandon` completes merged descendants and abandons the rest. Every open
  descendant must appear in `seen`. If any Work to be abandoned below the
  parent has live work, the Machine returns `conflict` (`data: null`).

Before checking `children`, `work.complete` refreshes any published unmerged
PR from GitHub. It returns `conflict` (`data: null`) and queues nothing if
GitHub is unreachable, the PR closed without merging, or a parent with open
children still needs a merge.

A leaf ignores the child choice. If its PR is open or publishing, the Machine
queues completion and leaves the leaf open. The
[`TaskCompleted` result](../tests/fixtures/dto/work_completed.json) includes
the Task fields, `children`, and `pending`. While queued, `children` is empty
and `pending` holds the `<label>: <sentence>` reply (such as
`LOO-12: Completes when PR #1979 merges`) for the one-shot receipt and Notice.
Once completed, `pending` is `null`. The standing queued state on live reads
lives on [`WorkExecution.completion`](#work-and-agent-fields).

If the Machine holding your claim is unreachable, `work.abandon` returns
`unavailable` without writing on either Machine. The executing Machine checks
for stopping Sessions and live work on affected descendants before canceling
the Work and attempting cleanup. On success it returns
an [`AbandonOutcome`](../tests/fixtures/dto/abandon_outcome.json)
for the named Work, excluding descendants. Both keys are required and extra
keys are rejected. For example, `{ "label": "LOO-18", "retained": null }`
means [cleanup](work.md#end-work) finished or there was nothing to retire.
When cleanup is blocked, `retained` holds
`{label} is canceled. {retirement.sentence}` for a [retained checkout](#workspace-retirement)
or a generic warning if only branches or PRs remain.

The Machine checks the choice inside the transaction that settles the
parent and its children. Completion also rechecks the PR. A missing choice
for open children or an affected ID omitted from `seen` returns
[`conflict` with `data.reason = "open_children"`](../rust/loopflow-execution/tests/fixtures/dto/server/error_open_children.json)
without settling any of them.

Repeat `work.completion` with the same `ending` only for Works that returned
`open_children`. For `work.complete`, the updated list can include a parent
whose PR just merged or a selected child that failed to complete.

### Machine routing

An explicit `machine` pins an operation to that Machine. With `machine: null`,
operations that accept `work_id` follow the Work to its owner. A gateway
Machine does not need a local checkout of the repository to forward pathless
Work-routed reads or writes (such as `work.show`, `work.attend`, `run.admit`,
`run.answer`, `steer.send`, transcripts, files, or steer previews): it routes
from its planning store while the owning Machine resolves checkouts and verifies
repository membership. A pinned `work.attend` does not require a local planning
row or repository registration on the gateway.

Every SSH peer connection verifies the peer's saved `MachineId` at the
connection handshake before forwarding any read, write, Run admission, or
terminal bridge, refusing a missing or mismatched identity without dispatching
work. Asking a peer for `machines.state` over SSH returns `invalid`.

The local server returns `FleetState` for `machines.state`. It requests
unfiltered `machine.state` from each peer, computes `set_aside`, then applies
the requested `status` filter. It watches the `planning`, `sessions`, `graphs`,
and `processes` revisions. Moving Work between repositories can change
`set_aside` even when the Machine readings stay the same.

- `machines` lists this Machine first, then peers in Machine ID order, excluding
  ended rentals and peers without a route. Each `MachineReading<MachineState>`
  requires `machine`, `label`, and `reading`. The server uses the configured
  label, then the short hostname for this Machine only, then `null`. The ID
  stays in `machine`. For a null label, `lf machine state` and `lf ready`
  print `this Machine` for the local Machine and `another Machine` for a peer.
- A peer identity mismatch always yields `unreachable`, even with a saved
  reading. This Machine's own reading stays in memory only. A local failure
  yields `cached` while an active subscription holds a prior reading, or
  `unreachable` on a cold start, leaving healthy peer rows visible.
- When all readings are live or cached, `set_aside` is
  `{"state": "known", "repositories": […]}`. The sorted Work IDs identify
  registered repositories with no `current` checkout and no execution in
  their subtrees. Any `unreachable` reading yields
  `{"state": "unknown", "sentence": "No reading from …"}` and keeps every
  repository visible. The sentence lists unread Machines by name and reason,
  then `another Machine (unreachable: <reason>)` for one unnamed peer or
  `<n> other Machines` for several.
- One-shot reads contact peers concurrently with a three-second deadline.
  Both one-shot reads (including offline CLI reads) and subscriptions save
  each peer's unfiltered `MachineState` at
  `~/.lf/machines/<machine_id>/reading.json` (atomic rename, mode `0600`).
  If a peer stops answering, its last reading returns as `cached { at, value }`
  even after a restart. `at` is the peer's original `observed_at`. A missing
  or unreadable file yields `unreachable { last_seen_at, reason }`.
- `--subscribe` watches local store revisions and shares one unfiltered
  `machine.state` stream per peer across all subscribers. It loads saved
  readings and waits up to 500 ms for live answers before the first frame.
  Disconnected streams retry every five seconds. Under steady writes, the feed
  groups changes into one snapshot with a cooldown of up to one second. An
  explicit checkpoint requests a fresh snapshot immediately. A newer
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

#### Session ownership

`machine.state` lists open and parked Sessions in `works[].sessions`.
`work.show` returns the same list in `execution.sessions`. Open `session.ls`
reads with `work_id` and `lf session ls --work` use the same ownership rule.

A Task or Wave binding takes precedence. Otherwise, the repository’s primary
conversation belongs to the checkout’s selected Repository Work. Without a
selection it appears alongside plain unbound chats in `unbound_sessions`
and `lf session ls --orphan`.

`WorkExecution.primary_session_id` names a Task’s saved primary Session
until completion, even when it drops out of `sessions`. Clients can still
open it by ID. Wave and Repository Work return `null` for this field.

Every `SessionStatus` includes `workspace_id` (`WorkspaceId | null`) in
`machine.state`, `machines.state`, `work.show`, `work.attend`, and `work.auto`.
In `session.show`, read `status.workspace_id`. In `session.ls`, each non-null
`workspace` includes the same ID as `workspace.id`. Pair it with
`workspace.machine_id` for diff reads. A display path alone can refer to a Git
checkout outside all live Workspaces, in which case `workspace.id` is `null`.

The closest live Workspace containing the Session’s normalized working
directory wins, including an exact match. An unregistered nested Git
repository still belongs to its enclosing Workspace. Outside all live
Workspaces, the value is `null`.

```bash
lf machine state --json | jq '
  .machines[].reading.value? // empty
  | (.works[], {work_id: null, sessions: .unbound_sessions})
  | .work_id as $work_id
  | .sessions[] | {$work_id, id, workspace_id}'
```

#### Work and agent fields

The server supplies `kind` on every Work in `work.ls` and `work.show`, including
lineage entries. Clients reject missing or unknown kinds.

| `Work.kind` | Meaning |
|---|---|
| `personal_root` | The `My Work` root node (`6a270ff8-8482-5c54-9ba6-23d2786d9769`). |
| `repository` | A repository root. Only these entries carry a non-null `repository`. |
| `area` | Named Work (`short_name` non-null) with no tracker issue link — Org Areas under `My Work` and repository Areas/Waves (local or Project-linked). |
| `task` | Unnamed Work or Work linked as a Linear issue or Asana task (even if named or also linked to a tracker Project). |

Rust formats `agent.label` as `{Harness} · {model}`. With no explicit model,
`model` is `null` and the label is just the harness name, such as `Claude`.
Unknown harnesses keep their trimmed identifier.

`TranscriptSession.agent` (`session.transcript`) and `SessionSwitchResult.agent`
(`session.restart`) are required. Each contains a `HarnessModel` like the one
below, or `null` if the Session has no harness.

```json
{"harness": "codex", "model": "gpt-6.2-sol", "harness_label": "Codex", "label": "Codex · gpt-6.2-sol"}
```

`SessionSwitchResult.receipt` is a display sentence built from `agent.label`,
or `null` when `agent` is `null`. Render it verbatim. Desktop and iPhone
stay silent on `already_active`. See the [CLI examples](sessions.md#restart-on-a-fresh-thread-or-switch-agents-mid-conversation).

The model ID matches the picker row, `HarnessModelOption.id` in
`harness.catalog`, and the model in `-a harness:model`.

`WorkExecution.agent` is required-nullable (`WorkAgent | null`). It identifies
the live agent running the primary Run's current step on that Machine.
Read it at `.execution.agent` in `lf work show <ID> --json` or at
`.machines[].reading.value.works[].agent` in `lf machine state --json` for
Machines with a reading.

```json
{"session_id": "session_…", "harness": "codex", "model": "gpt-6.2-sol", "label": "Codex · gpt-6.2-sol"}
```

Waiting, stopped, between-steps, and idle rows report `agent: null`, even
when the Work's primary conversation is open.

Rust uses the first matching row to set the Run fields on `WorkExecution`.

| Live Machine report | `status` | `failed` | `status_word` |
|---|---|---|---|
| Local hold ("Held here.") | `stopped` | `false` | `"Stopped"` |
| Unanswered checkpoint addressed to you, blocked PR landing on an active Workspace, or failed queued completion with an ended or absent primary Run | `waiting` | `false` | `"Waiting"` |
| Primary Run running or waiting on an agent or external step | `working` | `false` | `"Working"` |
| Failed primary Run or CI incident on an active Workspace | `stopped` | `true` | `"Failed"` |
| Interrupted primary Run | `stopped` | `false` | `"Stopped"` |
| Any other live report | `idle` | `false` | `null` |

Waiting applies even while you attend the Work. `WorkExecution.sentence` gives
the reason (`"Waiting for your reply at <question>."`, `"Landing blocked: <landing.sentence>"`,
both joined with `"; "`, or `completion.sentence` when a failed queued
completion is the only wait). Unreachable or absent reports never imply `idle`.

Desktop, Mobile, terminal tabs, and `lf work ls` use `status_word` for Run
status. The key is required even when `null`, which suppresses the Run label.
Both `Stopped` and `Failed` match the `stopped` filter.

```bash
lf machine state --json | jq '.machines[].reading.value.works[]? | {work_id, status, failed, status_word, completion}'
```

Every `WorkExecution` requires a `completion` key. It holds the Machine’s
`QueuedCompletion` for open Work, or `null` when no request is pending.
Rust uses the Work’s path name, tracker identifier, or shortest unique local
ID as `<label>`, in that order. A blocking PR takes precedence over an
earlier settlement error.

| Recorded state | `status` | `word` | `sentence` |
|---|---|---|---|
| PR publishing | `waiting` | `"Completes on merge"` | `Completes when its pull request opens and merges` |
| PR open, number unknown | `waiting` | `"Completes on merge"` | `Completes when its pull request merges` |
| PR open, number known | `waiting` | `"Completes on merge"` | `Completes when PR #<n> merges` |
| PR closed without merging | `failed` | `"Completion failed"` | `PR #<n> was closed without merging; publish again or abandon the Task` |
| No blocking PR, recorded error | `failed` | `"Completion failed"` | `Could not complete: <error>. Retry: lf work complete <label>` |
| No blocking PR, no error | `waiting` | `"Completion queued"` | `Completion is queued. Finish now: lf work complete <label>` |

With an ended or absent primary Run, the queued sentence replaces the
Run-end, checkout, or idle message. Holds, checkpoints, and blocked
landings still take priority. A failed completion also outranks PR repair.
A pending completion (`completion.status == "waiting"`) leaves Work status
unchanged and yields to PR repair.

The same field appears in `lf work show <ID> --json` at `execution.completion`
and `lf work status <ID> --json` at `runtime.completion` when those objects
are present. At Run end the queued sentence replaces a paused Task’s
completion refusal or a finished Task’s prompt to complete.

#### Workspace retirement

Every `Workspace` in `machine.state`, `workspace.ls`, and `work.show` requires
a `retirement` key. It is `null` unless the Machine has a pending cleanup
record for that Work ID and checkout path. A dirty canceled checkout has
this `WorkspaceRetirement` value.

```json
{
  "cause": "uncommitted_changes",
  "needs_person": true,
  "sentence": "Checkout has uncommitted changes. Discard them: lf work abandon 9c4e12 --force"
}
```

| `cause` | `needs_person` | Meaning |
|---|---|---|
| `null` | `false` | Scheduled for removal after its grace deadline, or queued for the next cleanup pass. |
| `viewed` | `false` | Held open by a Task terminal or Workspace shell viewer. |
| `running` | `false` | Held by a running Session, Flow, or shell job. |
| `persistent` | `false` | Branch is marked persistent and stays on disk. |
| `uncommitted_changes` | `true` | Save the edits or discard them with the printed command. |
| `unsettled_delivery` | `true` | Resolve the PR or review the retained branch before removal. |
| `unreadable_pr` | `true` | Correct the linked PR’s URL or check GitHub access. |
| `other` | `true` after 3 consecutive failures | Cleanup retries with backoff. Inspect the checkout before removing it. |

`WorkExecution.sentence` uses `retirement.sentence` when it would otherwise
show the checkout path. Desktop lists live checkouts with `needs_person: true`
in Machine health. Reads use the last recorded cause without probing Git.
Abandonment and the hourly [cleanup pass](workspaces.md#failure-and-worktree-cleanup)
refresh the cause.

#### Answering a checkpoint

Send `work_id` with every `run.answer`, and set `machine` to the reporting
Machine when pinning the reply to a specific owner (or `null` to follow `work_id`
without pinning). A pinned `machine` that no longer owns the Work returns
`conflict` rather than executing on a different Machine. A null `work_id` answers
locally; a step missing from the local store in that case returns `not_found`
with the `--work` hint. The `generation` key is required and nullable
(`u64 | null`; omitting the key fails deserialization): Desktop, Mobile, and
fenced CLI calls pass the displayed `generation` (`UInt64` on Swift clients) to
fence against races (`conflict` if stale), while `generation: null` reads the
current waiting generation and applies the same atomic
`(run_step_id, generation)` compare-and-swap.
Send `continue` to take the step's proposal. A checkpoint that closes a loop
also accepts `advance`, `iterate`, or `blocked`. Other values return `invalid`.

Always include `reason`. Send `null` to continue without a message, as Desktop
and Mobile do, or pass direction and Review control lines as a string.
Blank strings and NUL bytes are invalid. On `accepted`, the server saves the
reply as a breakpoint comment and handoff in the same transaction as the
answer and cursor advance. An `already_answered` reply writes nothing.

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
  "reason": "`.lf/scratch/ship-review.html` § f1: File Task",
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
Reopening a paused Run creates a waiting step with a new `run_step_id` and
the Work's next `generation`. A reply to an interrupted step returns `conflict`.
A replay of an earlier answer returns `already_answered`. A Workspace or
Session can still keep the Work in `machine.state` or `machines.state`.
When `lf work abandon` removes the checkout, it retires the
Workspace at once. If cleanup is blocked, the Workspace stays in
`machine.state` with its `retirement` sentence until removed.

```text
$ lf machine state
Laptop
  LOO-12 (attended): Waiting for your reply at ship-review.
  LOO-13: Running implement on code. · Codex · gpt-6.2-sol
  LOO-14: Checked out at /Users/you/.lf/workspaces/app-30115cfb/loo-14.
mini: as of 14:22
  LOO-15 (attended): Waiting for your reply at explore.

$ lf work abandon LOO-12
$ lf machine state
Laptop
  LOO-13: Running implement on code. · Codex · gpt-6.2-sol
  LOO-14: Checked out at /Users/you/.lf/workspaces/app-30115cfb/loo-14.
mini: as of 14:22
  LOO-15 (attended): Waiting for your reply at explore.

$ lf run show run_00000000000000000000000000000012
feature ended.
  1. explore (Succeeded) · Session session_9f2a… · exit 0
  2. ship-review (Interrupted) · step_18a2… · generation 1
```

When `agent` is present, plain `lf machine state` and `lf work show` append
` · <agent.label>` to the execution sentence. `lf machine state --ready`
omits the agent.

`run.show`, `lf run show`, and `lf run ls` report `A later Run replaced <flow>.`
once a newer primary Run supersedes it. Run detail also includes each step's
`session_id`, `exit_code`, and `error`. For checkpoints, `lf run show` prints the
step ID, generation, and any recorded answer. Named Projects completed only by their
tracker and Tasks canceled only upstream stay open here.

### Watching Workspace files

`workspace.files.watch` confirms a live Workspace immediately. The subscription
follows its ID through binding, unbinding and checkout moves. Opening a watch
on an unknown or ended Workspace returns `not_found`.

```json
{"type":"subscribe","id":"wf-1","operation":{"kind":"workspace.files.watch","workspace_id":"ws_00000000000000000000000000000001","machine":null},"resume":null}
```

The first live reading waits for watch installation. In its `body`, `revision`
tracks working-tree and Git changes. Scratch pages carry independent stamps.

```json
{"machine_id":"home_peer","checkout":"/peer/checkout","revision":"r1","scratch_files":[{"path":".lf/scratch/notes.md","stamp":"1732500000.0:10"}]}
```

`WorkspaceFilesRevision` and `WorkspaceFileSnapshot` omit Work identity. Every
key is required, even when its value is `null`.

Direct and relayed subscriptions stay open through these interruptions.

| Situation | Reading and recovery |
|---|---|
| Installation takes over 2 seconds | `unavailable: "filesystem watch is still starting"` with `body: null`. Installation continues. |
| Installation fails or a running watch reports an error | `unavailable` gives the reason and `body` is null. Retries start after 1 second and double up to 60 seconds. Identical failures are suppressed. |
| Checkout missing at open or moved aside | The body has `checkout: null`, `revision: null`, and `scratch_files: []`. The server checks `<checkout>/.git` once per second until the checkout returns or the Workspace ends. |

When watching resumes, the same stream delivers a fresh revision with
`unavailable: null`. When the Workspace ends, the server sends the same empty
reading as for a missing checkout and stops polling. Other errors, including
store version mismatches, end the stream.

### Saving Workspace files

Pass the `revision` from `workspace.file.read` to `workspace.file.save` with
`idempotency_key: null`. Keep the draft locally until the save succeeds.

```json
{"type":"request","id":"wfs-1","idempotency_key":null,"operation":{"kind":"workspace.file.save","workspace_id":"ws_00000000000000000000000000000001","machine":null,"path":".lf/scratch/notes.md","revision":"25718360e05d3c2d0963d1381e9dd4dae5fca789244ee4b9f861adcc0cc96218","content":"notes\n"}}
```

Only `WorkspaceFileSave` carries recovery data. Its `file` is the same
`WorkspaceFileSnapshot` a read would return at that point.

```json
{
  "file": {
    "path": ".lf/scratch/notes.md",
    "content": "notes\n",
    "data": null,
    "state": "text",
    "revision": "444e0fffbd825e9610ff5b199485707a0c895339ae80c15cc8a8aee41b106fda",
    "read_only_reason": null,
    "size_bytes": 6
  },
  "published": true,
  "message": "Saved. Previous file retained in recovery.",
  "recovery": {
    "directory": "/repo/.git/loopflow-file-recovery/<path-sha256>/<timestamp>-<uuid>",
    "changed": false
  }
}
```

`recovery` is required. A stale revision or non-text file returns
`published: false`, `recovery: null`, and the current file.

After an exchange, `recovery.directory` holds `receipt.json`, `draft`, and
`displaced`. Check both flags. `published` means the draft was live at readback.
`recovery.changed` means the server could not verify that the displaced file
matched the expected revision. Both can be true if a concurrent edit landed
just before the exchange.

### Reading Workspace diffs

`workspace.changes` and `workspace.diff` serve any live Workspace on its
hosting Machine, whether bound to Work or unbound. Both `base` and `head`
accept `"parent"` (the Workspace’s `base_commit`), `"head"` (`HEAD`), or a
40-hex commit SHA.

Set `head: null` to include staged, unstaged, and untracked changes. Any other
`head` value compares the two commits literally, including tracked `.lf/` paths.
For Chat turns, use
[`session.turn_changes`, `session.turn_patch`, and `session.turn_file`](#reading-turn-changes-patches-and-files).

```json
{"type":"request","id":"wd-1","idempotency_key":null,"operation":{"kind":"workspace.diff","workspace_id":"ws_00000000000000000000000000000001","machine":null,"path":null,"base":"1111111111111111111111111111111111111111","draft":null,"head":"2222222222222222222222222222222222222222"}}
```

```json
{
  "base_commit": "1111111111111111111111111111111111111111",
  "head_commit": "2222222222222222222222222222222222222222",
  "path": null,
  "patch": "diff --git a/src/retry.rs b/src/retry.rs\n@@ -1 +1 @@\n-const CAP_SECS: u64 = 120;\n+const CAP_SECS: u64 = 60;\n",
  "binary": false,
  "truncated": false
}
```

`WorkspaceChangesSnapshot` and `WorkspaceDiffSnapshot` omit `work_id` and
`identifier`. Every key is required, including explicit `null` values for
`files[].old_path` and `files[].lines` in `workspace.changes`, and
`head_commit` and `path` in `workspace.diff`.

- An unknown or ended Workspace returns `not_found` with `data.workspace_id`.
- Setting `draft` requires a file `path` and `head: null`. The server compares
  the unsaved text to the base without touching the worktree or index.
- The server rejects drafts over 1 MB. It returns the first 1 MB of longer
  patches with `truncated: true`.

`lf work diff <ID> [path] [--head <commit>] --json` resolves the Work’s live
Workspace on its owning Machine with `workspace.ls`, then calls
`workspace.diff`. With `--files`, it calls `workspace.changes` instead.
The CLI passes `--head` as `head` or sends `null` when omitted.

### Reading turn changes, patches, and files

Use both OIDs from one `session.turn_diffs` entry to list files with
`session.turn_changes`, read a patch with `session.turn_patch`, or read a
whole file with `session.turn_file`. All three are one-shot reads of the
Session’s retained Git refs (`refs/lf/turns/<session_id>/*`) on its Machine
(`on_machine_or_work`). None needs a live Workspace.
`session.turn_fork` uses only `after_oid`.

```json
{"type":"request","id":"tc-1","idempotency_key":null,"operation":{"kind":"session.turn_changes","session_id":"session_00000000000000000000000000000001","work_id":"task_00000000000040008000000000000015","machine":null,"before_oid":"0123456789012345678901234567890123456789","after_oid":"9876543210987654321098765432109876543210"}}
```

```json
[
  {"path": ".lf/config.yaml", "old_path": null, "lines": {"added": 1, "removed": 1}},
  {"path": "src/retry.rs", "old_path": null, "lines": {"added": 1, "removed": 1}},
  {"path": "assets/icon.png", "old_path": null, "lines": null},
  {"path": "src/backoff.rs", "old_path": "src/delay.rs", "lines": {"added": 4, "removed": 2}}
]
```

The `SessionTurnFile` array matches the card’s file count and line totals
even when the whole patch is truncated. Every key is required. `old_path` is
`null` unless the file was renamed. Binary files have `lines: null`.
Turn snapshots include tracked files and untracked files Git does not ignore.
A rename out of `.lf/` keeps its `old_path`. Edits confined to ignored scratch
files yield an empty list.

`session.turn_patch` requires `path`. Pass `null` for the whole turn or a
`path` from the list for one file.

```json
{"type":"request","id":"tp-1","idempotency_key":null,"operation":{"kind":"session.turn_patch","session_id":"session_00000000000000000000000000000001","work_id":"task_00000000000040008000000000000015","machine":null,"before_oid":"0123456789012345678901234567890123456789","after_oid":"9876543210987654321098765432109876543210","path":"src/retry.rs"}}
```

```json
{
  "patch": "diff --git a/src/retry.rs b/src/retry.rs\n@@ -1 +1 @@\n-const CAP_SECS: u64 = 120;\n+const CAP_SECS: u64 = 60;\n",
  "binary": false,
  "truncated": false
}
```

The `SessionTurnPatch` returns only `patch`, `binary`, and `truncated`. All
three keys are required; unknown fields are rejected, and the request’s OIDs
and `path` are not echoed. Binary edits set `binary: true`. Patches over 1 MB
return the first 1 MB with `truncated: true`. A path absent from the change
list returns an empty patch (`patch: ""`, `binary: false`, `truncated: false`).

`session.turn_file` reads any captured file, including unchanged files. Pass
a repository-relative `path` and set `side` to `"before"` or `"after"`. For a
rename, use `old_path` on the before side. Include `max_bytes` as a byte limit
or `null` for the standard limits.

```json
{"type":"request","id":"tf-1","idempotency_key":null,"operation":{"kind":"session.turn_file","session_id":"session_00000000000000000000000000000001","work_id":"task_00000000000040008000000000000015","machine":null,"before_oid":"0123456789012345678901234567890123456789","after_oid":"9876543210987654321098765432109876543210","side":"after","path":"src/retry.rs","max_bytes":1048576}}
```

```json
{
  "path": "src/retry.rs",
  "content": "const CAP_SECS: u64 = 60;\n",
  "data": null,
  "state": "text",
  "revision": "f83ae8cd72cb5f6a58bedd327081fa4f36000f440da6f6a03be431f84ef472ed",
  "read_only_reason": "A committed version is read-only.",
  "size_bytes": 26
}
```

The [`WorkspaceFileSnapshot`](#saving-workspace-files) has `read_only_reason`
set. A file absent on that side returns `state: "missing"`. Absolute paths,
`..`, and directories return an error. Files over `max_bytes` return
`truncated`. Otherwise, `binary` files carry base64 `data` up to 16 MiB,
text over 1 MB returns `truncated`, and invalid UTF-8 returns `unsupported_encoding`.

All three reads return `not_found` with `data.id` for an unknown Session.
If the Machine lacks the repository or the pair falls outside the Session’s
retained intervals (latest 64 captures, up to 14 days), `not_found` includes
`data.session_id`, `data.before_oid` and `data.after_oid` instead.

### Repositories and usage

Both reads are one-shot operations on this Machine. `usage.repositories` reads
only `loopflow.db`. Pass `as_of` in Unix seconds.

```json
{"kind": "usage.repositories", "as_of": 1796507000}
```

Each window includes the bucket containing `as_of`. The
[response fixture](../rust/loopflow-execution/tests/fixtures/dto/server/usage_repositories_answer.json)
shows one bucket per window for brevity.

| Window | Buckets | End (exclusive, UTC) |
| --- | --- | --- |
| `hours_24` | 24 × 1 hour | Next hour |
| `days_7` | 28 × 6 hours | Next 00:00, 06:00, 12:00 or 18:00 |
| `days_30` | 30 × 1 day | Next midnight |

All three windows aggregate from `usage_hourly_rollups`. Every selected
repository appears, even with zero turns. Personal and unbound turns go under
`unattributed`. `last_activity_at` is the start of the latest nonempty source
hour in these windows, or `null` if all are empty. Cached and uncached input
tokens sum to `TokenUsage.input_tokens`. Buckets and totals report `null` for
tokens without metered turns and cost without priced turns.

For each registered Machine, `status` reports `complete` once hourly rollups
have synced (`hourly_synced_at` set) and `never_reported` when no hourly
rollups have arrived. For wire compatibility, `daily_synced_at` is always
`null`, `missing_hourly_turns` is `0`, and `hourly_missing` is no longer
emitted. Use `machine.ls` for names and local identity. `sync_error` covers
this Machine's Personal Hub connection.

`repositories.get` reads `~/.lf/config.yaml` and checkout layouts on this
Machine without opening SQLite. Both `repositories.get` and `repositories.set`
return the target Machine's
[`Repositories`](../rust/loopflow-execution/tests/fixtures/dto/server/repositories_get_answer.json)
with `explicitly_added` on every checkout.

```json
{"kind": "repositories.get"}
```

`repositories.set` requires `change` and `machine`. Send `"machine": null`
(or this Machine's own ID) for this Machine, or a peer's Machine ID to target
a connected peer over the resident link.
Paths refer to the target Machine. Reuse the envelope `idempotency_key` on
retry. Keep the local repositories cache intact after a peer write and read the
peer's registrations from `machines.state` as its `planning` revision advances.

After the handshake, callers can still use `portfolio.get` and
`portfolio.set` for this release. Both spellings share idempotency keys.

| `change.action` | Other fields in `change` | Effect on the target Machine |
| --- | --- | --- |
| `folder` | `path` (string or explicit `null` to reuse the saved folder) | Switches to folder mode and scans for authored Waves. |
| `manual` | None | Switches to the saved list in `repositories.paths`. |
| `add` | `paths` (array of checkout paths) | Saves each main checkout explicitly. A matching Git locator reconnects a moved checkout and replaces its old entry. |
| `remove` | `path` | Drops explicit membership. If the checkout is missing, also marks its registration as removed, retaining its ID and Work history. |
| `relocate` | `repository` (repository ID), `path` | Reconnects the named repository, even at its original path after removal. Repairs Git worktrees on a move and replaces an explicit path or adds it in manual mode. |

Both `add` and `relocate` resolve linked worktrees to the main checkout and
reject subdirectories and non-repositories. A copy cannot replace a checkout
whose original Git directory still carries that ID or an earlier ID registered
at the same path. Relocation also fails if the ID is unknown on the target
Machine or the destination belongs to another repository.

`machine.state` reports `checkout_missing` when an active registration's
saved path no longer points to a main checkout, even outside the manual list.
This includes empty folders, files, subdirectories of another repository,
bare repositories and linked worktrees. Missing temporary checkouts keep
`temporary`. A symlink to a main checkout counts as that checkout.

If an I/O error prevents resolving the path or checking for `.git`, a selected
row stays `current` with `Checkout unreadable at <path>.` and `remove` returns
the error. An unlisted row in manual mode stays `not_selected`.

A live checkout requires `explicitly_added: true` for `remove`. Folder discovery
can still return it with `explicitly_added: false`. In either mode, removing a
missing checkout leaves files at the saved path and any linked worktree's
main repository untouched. Neither `relocate` nor missing-path `remove` creates
a `repositories:` section if absent.

For `checkout_missing` registrations, `machine.state` checks unregistered main
checkouts directly under `repo_root` (default `~/src`) in both modes.
It skips hidden folders. A Git locator matches if it names the missing ID or
an earlier ID at the same saved path. The Machine lists matching canonical
paths in sorted order in `found_at` and includes them in `sentence`.

```json
{
  "repository_id": "repo_30115cfb3a8ecb51494082029703a1fa",
  "path": "/Users/you/src/payments",
  "standing": "checkout_missing",
  "launchable": false,
  "found_at": ["/Users/you/src/payments-api"],
  "sentence": "Checkout missing at /Users/you/src/payments. Found at /Users/you/src/payments-api."
}
```

`found_at` is `[]` for other standings or when the scan finds no match.
To reconnect, send a matching path to `repositories.set` with
`change.action: "relocate"`. Reading Machine state never moves a registration.

`launchable` reports whether `work.create` and `run.admit` can access the
checkout. An unreadable `current` checkout reports `false`. A live checkout can
report `true` even with `temporary`, `earlier_id`, or `not_selected` standing.
Run admission also requires the [selected plan](work.md#earlier-tasks-after-rebinding).

| Checkout | `standing` | `launchable` | `sentence` |
|---|---|---|---|
| Excluded in manual mode, live on disk | `not_selected` | `true` | `Not in the manual list (<path>).` |
| Excluded in manual mode, unreadable | `not_selected` | `false` | `Not in the manual list (<path>).` |
| Forgotten | `not_selected` | `false` | `Removed from Repositories (<path>).` |
| Deleted temporary checkout (either mode) | `temporary` | `false` | `Temporary checkout at <path> is gone.` |

Starting a Run against a removed or unreadable registration still returns a
[`checkout_missing` error](#missing-or-removed-checkout). The refusal reports
an unreadable path even when the row says `Not in the manual list (<path>).`

See the [peer relocation request](../rust/loopflow-execution/tests/fixtures/dto/server/repositories_set_relocate.json),
[local add request](../rust/loopflow-execution/tests/fixtures/dto/server/repositories_set.json)
and [response](../rust/loopflow-execution/tests/fixtures/dto/server/repositories_set_answer.json),
and [repository selection settings](config.md#repositories).

## Server readiness and stalled Work

A server can answer greetings while Work is stalled. Check `lf server status`
for `listening` (the socket accepted a connection) and `work.state`. The CLI
and served `server.status` share a two-second check of the observation cache
and any existing store. The check leaves an uninitialized home untouched.

| `work.state` | Meaning |
|---|---|
| `ready` | Work answered, even if all control slots or blocking workers are busy. |
| `stalled` | The check timed out. The server reports `listening: true` and `ready: false`. |
| `unavailable` | The check failed. Fix the cause in `work.error`, such as an unreadable store. |
| `unknown` | No Work reading is available. Check `listening`, `revision` and `error`. |

For a matching build, `lf install server` requires two consecutive timeouts
on the same `instance` under the install lock before replacing a stalled server.
It waits for the replacement to report `work.state: "ready"`. Terminal holders
keep their PIDs and attachments. A busy server or a store error alone never
triggers replacement.

Outside a served request, managed launches try `lf install server` once for a
missing listener, incompatible protocol or stall. See
[launch failures](troubleshooting.md#loopflow-server-is-not-running) for each
cause and recovery command.

## Restart the server

Run `lf server restart` after editing shell startup files such as `.zshrc`
or if the server started without held terminals. New work sessions and Desktop
shells use the [refreshed environment](sessions.md#work-session-environment-and-launch-flags). Running agents keep
their environment while [Desktop reconnects](#keep-working-through-a-connection-loss).
Reopen [browser review pages](#browser-review-pages) with `lf page show <path>`.

The command starts a new server even if the same build is running. It respects
disabled background access settings. It waits up to 25 seconds for
readiness and prints status JSON with the new `instance` ID, with or without
`--json`. For a remote Machine, run `lf --machine <machine> server restart`.

## Updates and disabled background access

```text
$ lf install
3 live lf process(es) keep their binary through this install: 2 on Loopflow.app lf (0.17.0+a1b2c3d); 1 on lf-e4f5a6b (0.17.0+e4f5a6b)
this install raises the store reader floor to work_owned_project_actions. Direct agy chats that support handoff switch to the installed lf on their next steer.
```

`lf install` and scheduled updates follow the same steps. Existing agents and
running Flows keep their builds. Updates proceed while older processes run.
New conversations use the updated build.

An additive update restarts the server after migration. If the planning
protocol changes or a migration sets a reader floor, `lf install` stops the
server and blocks supervisor restarts before migration. It prints the new
floor when one is set. Desktop shows **Reconnecting…** while `lf holder run`
keeps held terminals running. If the server was running, promotion waits for
the selected build to answer and read the store. An inactive server stays off
until needed. The supervisor runs `lf server run`.

- If migration fails before commit, promotion restores the prior installation
  and resumes its server if it was running.
- If the update is interrupted, run `lf install` to finish recovery.
- If a running server encounters a reader floor it cannot satisfy, it stops
  and logs a prompt to run `lf install server`. Held agents keep running and
  steers stay queued.
- If replacement startup fails after commit, the new build stays selected.
  Inspect `lf server status`, then run `lf install server` to retry.
- For a stalled server on the selected build, see
  [Work readiness](#server-readiness-and-stalled-work).

If a remote Machine refuses the protocol revision, run `lf machine update <name>`
to install this build there. To match its build here, follow the
[install command in the warning](ops.md#keep-remote-machines-on-the-same-build).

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

### Hold a Machine for store verification

Start from a settled installation and stop older builds. For an exact
candidate, follow [Cutover verification](dev/cutover-verification.md).
For an update on the current stream, use a build that supports `--hold`.

```bash
lf install --hold       # stop the server and place the hold before migration
lf machine doctor       # check the store and hold
lf install server       # start the selected build under the hold
lf server status        # check the protocol revision and executable digest
```

Only `lf install` and `lf install promote` accept `--hold`. To hold the
installed build without updating, run `lf server hold`.
While `<LF_HOME>/verification-hold` exists, every start of a supporting
build serves only local verification reads and diagnostics. This includes
supervisor restarts, agent launches and starts through `lf server connect`.
A held promotion leaves Desktop closed. If promotion fails, keep the hold
in place and older builds stopped.

After verification, `lf server resume` starts recovery, retention, tracker
delivery, Hub sync and peer access immediately.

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

- Each token serves the page and its verified scratch images. Changed files
  and other paths return `404`. Run `lf page show` again after rebuilding.
- The server derives the checkout from the served file's canonical path.
  Without a Git checkout or a `#lf-page` stamp, the token grants no WebSocket
  operations. Within the checkout's repository, the token allows the stamped
  dock target and declared `work.create` (without `run` or an adopted Session),
  `work.update`, `steer.send`, and memory writes. Page steers must set
  `sender_session_id: null`.
- `lf server status` never prints tokens, and tokens are never written to disk.
- Restarting or stopping the server invalidates all page tokens. Any open
  browser tab shows a banner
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

A phone signed into the same Tailscale account can open **Chat** and
**Companion** (**Brief**, **Changes**, **Files**, **Workflow**, **Review**, and
**Shell**) for each Work.
The paired server routes them to the Machine running the Work. **Chat**
streams a reflowed transcript for interactive and headless Sessions and saves
steers while they are active. Reading on the phone preserves a held terminal’s
size; interactive Sessions also offer **Use terminal here** for raw terminal
access. [Loopflow Mobile](surfaces.md#loopflow-mobile)

Before a Work has a Workspace, its Companion shows **No Workspace yet**. If its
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
any read error. Use `lf server mobile --off` to cancel pending setup. Both
`--off` and `--status` return promptly even when stalled Work occupies the
server's blocking workers, because mobile config saves run off that shared
pool.
Without phone access enabled, the server listens only on the private Unix
socket and loopback `127.0.0.1` (never on a non-loopback network interface).

Next: [Surfaces](surfaces.md) · [Connection troubleshooting](troubleshooting.md#desktop-cannot-connect).
