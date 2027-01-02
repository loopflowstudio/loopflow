---
layout: default
title: Architecture Reference
---

# Architecture Reference

## Intent flows down, execution facts flow up

Intent means Tasks, Waves, Wave planning, Task graph positions, ownership, pools and
budgets. It has one owner of record: the tracker, or Loopflow's
journal when the plan is local. Execution facts are Processes, Sessions,
GraphProcess rows and checkouts. The Machine that ran them owns them. Upward
copies (worker → controller → laptop) are read-only and keep their origin;
they become the final record only when the origin is gone. Upward copies are
planned, not built. The controller aggregates execution and is not the root.
`lf --machine <machine>` routes commands over SSH to execution destinations. A separate
local server exposes existing operations to Desktop; LOO-718 extends client
access to mobile. Server connectivity does not transfer execution ownership.
The [accepted responsibility split](server.md) separates Machine
routing, client admission and installation.

The Rust application owns Clap, server dispatch and compiled build identity.
[`loopflow-execution`](../../rust/loopflow-execution/README.md) owns the shared
operations, provider conversations, native lifetimes and tracker fetches above
synchronous storage. Model, definitions, storage and terminal state remain
separate private libraries, and so does
[`loopflow-harness`](../../rust/loopflow-harness/README.md): what each native
client writes, beside storage and below execution. Command-only edits leave execution reusable; the
application supplies its running identity and command semantics at their edges.

This page owns the checked current-source inventory and indexes the
execution contract and its cutover status. [Architecture](index.md) introduces the model;
[Execution](execution.md) and [Data](data.md) develop it.

## Contents

The checked inventory below stays on this page. The contract lives by area:

- [Shared plan through a hub](planning.md#shared-plan-through-a-hub) describes Work records and their exchange between Machines.
- [Client API server](server.md): Machine routing, client access and installation boundaries and installed-state migration.
- [Cutover status](reference-cutover.md): Which AgentProcess, Session, Graph and launch cutovers remain open.
- [Settings ownership and resolution](settings.md): File-backed declarations, source/scope/target, the catalogue and remote preference authority.
- [Models and vocabulary](reference-models.md): Work, Graph, Process and Session models and their APIs.
- [Code, persistence and public APIs](reference-code.md): Source territories, persistence and process entry points.
- [Schema rewrite inventory](schema-inventory.md) maps current tables to target writers and upgrade dependencies.
- [Launch, Graphs and delivery](reference-runtime.md): Harness launch, Task Graphs, communication and delivery.
- [Locks, processes and Machines](reference-processes.md): OS locks, process control, Machine topology and promotion.

## Complete ownership map

The following inventory describes **current source during the cutover** and is a
checked ownership index. Transitional input projections and wire names below are deletion
dependencies, not additional target product objects.
Every top-level CLI family, live SQLite table, process entrypoint, HTTP route,
provider, and literal subprocess edge must appear exactly once.

`work::wave::bootstrap` reads authored Wave IDs and seeds missing files before
SQL compares saved repository and hierarchy inputs and commits them together.
Prepared files survive a rolled-back write so retries retain IDs and later edits.
Session admission discovers its repository in `store::sessions`; primary-scope
reads decode the saved canonical address even after the checkout is gone.

Canonical Work readers in `store/sqlite/children.rs` serve Task status,
planning selection and Wave/Desktop lists. They read Task/planning
fields independently of graph position and provider inventory, retaining known
provider conflicts. Local state decisions and delivery receipts commit
together; observed Linear conflicts retire losing intentions while preserving
their receipts and local execution. Planning ingestion keeps a Linear Project's
released `## KRs` and `## Metric targets` sections out of its description and in
place when the description is edited. Task creation/edits
and plan creation/edits and membership moves use common transactions and field
receipts. Task deletion ends the primary Run without changing its cursor or
process history. Only a retirement receipt releases its Workspace.
While cleanup is pending, `Workspace.retirement` carries the recorded cause,
whether a person needs to act, and the sentence shared by the CLI and apps.
Reads match the Work ID and checkout path without probing Git.
Field conflicts go to the change sent last: an unsent save rebases onto the observed
provider value and still delivers, and a provider edit observed after an attempted
write is adopted.
Independent foreground loops deliver creation, fields, ordering, state, deletion
and comments; receipt-backed CLI/Desktop projections expose pending and uncertain
effects. The unconditional-update race remains a protocol limit.

<!-- architecture-map:start -->
| Concept | Truth and authority | Data structure | Persistence | Process owner | Public surface | External edge |
| --- | --- | --- | --- | --- | --- | --- |
| **User** — a person or external harness originating work | User-attributed actions author root input and decide effects that require user intervention. User is actor provenance, not a control credential. | [`Author`](../../rust/loopflow-model/src/durable.rs) | Git supplies user.name unless personal Loopflow config overrides it; input records retain source author names. No User row; authored effects persist on the concept they change. | `lf` | `lf :`, `lf open`, `lf config`, `lf config user` | `process:open`, `process:osascript`, `process:pbpaste`, `process:id`, `process:herdr`, `process:rex`, `process:tmux`, `process:osacompile`, `process:plutil`, `process:/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister` |
| **Skill** — one reusable prompt with assembled context | Repository/builtin Skill Markdown is authoritative; discovery selects one source. | [`Skill`](../../rust/loopflow-execution/src/graph/mod.rs), [`SkillSource`](../../rust/loopflow-execution/src/skills/catalog.rs) | `.lf/skills/`, builtin Skill files, installed vendor Skill directories | `lf-prompt` | `lf skill`, `lf self sync-skills`, `lf help` (command/definition discovery and embedded guides) | `process:python3` |
| **Graph** — definition and one execution | The Graph process compiles the GraphDefinition, including Xor paths, and holds the graph and cursor in memory. It records the graph and each step's node in GraphProcess; a step's result is its process exit. | `GraphDefinition`, `GraphComposition`, `GraphProcess`, typed node ID | `.lf/flows/` (legacy `.lf/graphs/` wins until moved); `run_attempts` and `run_steps` carry attempt and step lifecycles; `graph_processes` and `graph_process_steps` are migration sources (leaving, LOO-1274) | One Graph process per attempt. Each step runs in its own child process. `lf __step` carries captured Skill input and output schemas outside the public CLI. | `lf flow` (definitions), `lf run` (execution), `lf ready` (waiting checkpoints) | — |
| **Task graph** — the graph a Task took up and the step it stands at | A Task takes up one graph: the one named on `lf run`, else its Wave's default, repository `graph:`, or builtin `code`. Topology, Skill bindings, and custom Skill text [stay fixed at admission](../orchestration.md#what-a-run-freezes). Builtin instructions and frontmatter follow the installed `lf`. An existing Task checkout supplies Graphs, Skills, and config. Before it exists, a run reads these from its intended commit, including referenced definitions for inline Flows. It stands at `start`, `end`, or a breakpoint. At a breakpoint the primary conversation presents the preceding step’s result. Run follows the saved recommendation, or applies the decision and reason supplied for that arrival. `--from` starts at a named step or breakpoint. The Graph process writes where it left the Task; reaching `end` requests Work completion only for a named primary Flow that includes `land` or ends at a checkpoint (other named Flows and ephemeral Flows leave the Work open). After each step the Graph process saves the next cursor. Retries append steps to the same attempt. Resuming a stopped Run creates a fresh attempt at that cursor. With auto on (`lf work update <WORK> --auto on`) a run takes the proposed continuation at each breakpoint and runs to `end`. Other Graphs in the checkout never move the Task. | [`CapturedGraph`](../../rust/loopflow-execution/src/task_graph.rs), [`TaskGraph`](../../rust/loopflow-execution/src/task_graph.rs) | committed Flow files and builtins; a Wave records only the selected name; `runs` (frozen definition and primary cursor); checkpoints and answers live with Run steps; `task_graphs` (leaving, LOO-1274) | The primary Graph process claims the cursor and drives the Run. With auto on it goes to `end`. | Task status JSON (`work.graph`) | — |
| **Wave** — a named area of Work | The address is derived from the Work's one-segment name and its ancestors. The brief and settings are stored on Work. Legacy files supply the initial values and authored ID through a one-time import. | [`Wave`](../../rust/loopflow-execution/src/work/wave/mod.rs), [`WaveLocator`](../../rust/loopflow-execution/src/work/wave/mod.rs), [`LegacyWaveImport`](../../rust/loopflow-storage/src/sqlite/work_records.rs) | `waves` (released compatibility), `work_local` (this Machine’s open, pause, and pending completion state), `work_pins` (leaving, LOO-1274), `work_settings` (synced Work declarations), `local_work_settings` (pending checkout-local export), `legacy_wave_imports` (local receipts until the read fallback is removed) | Finite Wave-attributed conversations; rename and retirement route through Work (`lf work update --name`, `lf work abandon`, `lf work complete`) | `lf work ls --named`, `lf work show`, `lf --work <name> config explain graph` | — |
| **Review** | Synced merged PRs, follow-up links, and live or retained pages under Work | `WorkReview`, `RetainedReviewPage`, `LandedPr` | Synced `work_follow_ups` and Machine-local [retained HTML](../work.md#review-pages-and-landed-work) | File links with new Work, copy pages with verified captures at merge and before checkout removal | `lf work review` | GitHub via `observe` on demand for missing PR bodies |
| **Tracker Project** — a Linear or Asana container linked to Work | An explicit request creates or attaches a Project. A new issue inherits the closest Work link for that tracker, and a matching remote Project confirms local nesting. The link belongs to the Work after the Project ends. Released Project rows still carry tracker actions during the schema transition. | `Project`, `ProjectStatus` | `projects`, `project_changes`, `work_links` (external objects linked to Work); Linear Project events | one planning write transaction; foreground tracker events | `lf work link` (`ls`, `add`, `rm`, `sync`) | Linear, Asana |
| **Task** — concrete repository work with optional Wave membership | Local Task planning owns directive/status with optional Linear synchronization. The checked-out branch identifies the Task through its checkout placement; the stored worktree path is placement. Git upstream tracking does not select Task identity. Every Graph process for the Task is equally its work; helpers and delivery commands may mutate the worktree without driving a Graph. Git owns commits/branch state; GitHub owns PR/check/merge truth. | [`Task`](../../rust/loopflow-storage/src/work/task/mod.rs), [`TaskPr`](../../rust/loopflow-storage/src/work/task/mod.rs) | `tasks` (shared planning, including repository roots and named Work during the schema transition), `task_completion_requests` (leaving, LOO-1274), `task_primary_sessions` (the Task's primary conversation on this Machine; LOO-877 moves it onto `agent_sessions.primary_scope='task'`), `work_moves` (checked/leaving/sent/arrived moves a retry reads, each named by a move ID; the source keeps the sent packet until the target's arrival receipt names that move), `task_moves` (leaving, LOO-1274), `relocated_task_processes` (leaving, LOO-965), `task_pauses` (leaving, LOO-1274), `task_auto` (auto on or off, who, when; a row per Task that has it set), `task_ship_events` (the released ship log the auto rows were filled from; unread, leaving with LOO-971), `task_summaries` (one row per ended Task, derived at completion or abandonment: Graph, loop passes, last auto setting, wall time, the last reflect line), `task_creation_intents` (what a Task was created with), `tracker_actions` (the outbound tracker queue, shared with Projects and Waves), `task_changes`, `task_state_deliveries` and `task_comment_deliveries` (copied into the tracker queue; unread until their contract migration), `task_events`, `task_linear_observations`, `task_linear_ingested_comments`, `task_retirements` (cleanup for ended Work pinned to its checkout, with a typed cause and retry deadline. Session viewer holds live on `held_terminals.viewer_hold`); Linear Issue; Git worktree | The Run process places the worktree and drives the Graph. Foreground operations record delivery evidence. | `lf work`, `lf publish`, `lf submit`, `lf sync`, `lf commit` | Linear |
| **PR landing** — one recorded intent to merge an exact PR head | GitHub is authoritative for the PR head, required checks, and merge. One landing generation admits one check at a time; an incident without a recorded response admits one repair. | [`PrLanding`](../../rust/loopflow-storage/src/pr_landing.rs), [`CiIncident`](../../rust/loopflow-storage/src/work/task/mod.rs) | `pr_landings`, `ci_incidents` | The process holding the claim: the waiting landing or release | `lf land` | `provider:github`, model provider for `ci-fix`, `process:git`, `process:gh` |
| **Workspace** — one Machine-local checkout | Git owns the branch and files; the store carries the checkout identity, placement and a publication reservation before GitHub is called. The selected repository registration is read through `repo_paths`. | [`Workspace`](../../rust/loopflow-model/src/contract/workspace.rs) | `workspaces`, `pull_requests` | Workspace placement, publication and retirement | `lf ws`, `lf worktree`, `workspace.ls` | GitHub |
| **Linear events** — what Linear last said about each Project and issue | Repository- and tracker-scoped Project and issue events keep Linear's last state. Task and Wave readers use saved planning; ingestion keeps pending saves; the change sent last wins, so an unsent save rebases onto a tracker edit and still sends. Work links identify tracker Projects. Changes can invalidate admission while execution history stays attached to Work. | [Linear events](../../rust/loopflow-storage/src/sqlite/linear_events.rs) | `tracker_projects`, `tracker_items`, `tracker_wave_sync`, `tracker_events`, `project_binding_imports`, `planning_scope_checks` (replaces `linear_team_checks`, leaving in LOO-1084); until LOO-960's contract, mirror triggers keep the released `pm_projects`, `pm_items`, `pm_wave_projects`, `pm_wave_sync`, `pm_issue_changes` equal for released lf, and that contract drops the unused `pm_project_name_cutover` | On-demand team fetches at planning/Graph/write boundaries and native turn-end hooks (`lf __context-block --moment stop`, answered by the Machine server's `session.boundary`); the server and running Graphs share a poll for locally owned open Tasks. Watchers also refresh while open. SQLite shares attempt freshness and the successful watermark; a Home-wide cooldown retains an exhausted hourly allowance's reset, and a per-operation cooldown the reset of a limit Linear keeps on one mutation | `lf work link sync`, `lf work show` | `provider:linear` |
| **Asana planning** — the other tracker | A repository names one team in `tracker: {asana: {team}}`. Asana keeps Tasks in the team project named after the repository and Wave Projects as team projects. It is the second tracker behind `Tracker`: it sends the same queued actions, answers in store words and retires actions it has no form for (Project edits, order, follow-up relations). | [Asana actions](../../rust/loopflow-execution/src/asana/actions.rs), [`Tracker`](../../rust/loopflow-execution/src/ops/tracker.rs) | Shares the tracker event tables and the outbound tracker queue | Same planning/Graph/write boundaries as Linear, with freshness scoped to the repository's Asana project | `lf machine auth login asana` | `provider:asana` |
| **Shared plan** — Work records carried through a hub | The Hub carries the Personal Work tree and each repository’s Work, links, comments, and memory on separate channels. The Work projection sets `repository` when `tasks.id = tasks.sync_channel`. The migration mirrors released writers' `repository_id` into `sync_channel`. Settings sync one leaf key at a time. The Hub orders arriving fields, and each spoke keeps unsent fields in SQLite. | [Work operations](../../rust/loopflow-execution/src/ops/work.rs), [Plan protocol](../../rust/loopflow-model/src/plan.rs), [Hub exchange](../../rust/loopflow/src/server/plan_sync.rs) | `repository_plans` (selected repository ID and locators), `plan_epoch` (stored protocol version), `plan_changes`, `plan_carriers`, `plan_unsent`, `plan_outgoing` (staged upload), `plan_received` (latest upload receipt), `usage_hourly_rollups` (Personal spend by UTC hour), `usage_daily_rollups` (leaving), `plan_stamps` (leaving), `plan_refs` (leaving) | Work operations queue changed fields with the store deriving each local write’s channel from the Work (or parent on creation); Hub ingress retains explicit channel isolation and assigns order when applying edits. | `work.ls` / `lf work ls --all --json`, `sync.status` / `lf work sync-status --json`, `lf repo tracker` | The hub’s server (`plan.changes`, `plan.apply`) over SSH |
| **Steer** — message guiding work | Immutable source/revision UUID; existing associations select Sessions | [`Steer`](../../rust/loopflow-execution/src/steer.rs), [`SessionSteerStatus`](../../rust/loopflow-storage/src/steer.rs) | `steers`; `steer_delivered` holds one claim-then-delivery row per (Session, steer), `task_update_readings` the last Task reading behind Task-update steers, and `steer_wake_reading` the Machine server's cursor over `steers.seq` for starting stopped Sessions; `steer_adapters` binds the callback capability to an AgentProcess. Provider starts and turns from the live process select the native conversation. The resume reference changes only when the provider confirms saved history. Activation fills an empty selection. Idle wakes must match the current selection. `task_comments` retains the separate planning thread; its tracker delivery is a 'comment' row in the tracker queue | Foreground Task connections acquire comments independently of pending writes | `lf steer`, Linear issue comments | SQLite |
| **Creation** — one submitted Task or restarted Session thread | Client-chosen request ID and content fingerprint deduplicate the exact submission on its original Machine. The gateway freezes the destination before forwarding Run admission. Unknown external effects remain unresolved; removed resources do not free the identity. | [`CreationReceipt`](../../rust/loopflow-storage/src/sqlite/creation.rs), [`engine::creation`](../../rust/loopflow-execution/src/engine/creation.rs) | `creation_dispatches` on the gateway and `creation_receipts` on the owner; Desktop keeps only immutable submitted payloads until reconciliation is presented | Shared creation operation; Graph processes and held terminals carry execution | `lf work create --request-id`, `lf session restart --request-id`, `lf server receipt`; served `work.create`, `session.restart`, `creation.get` | — |
| **Command answer** — a served write's first result | A client idempotency key and operation fingerprint retrieve the first answer after a lost reply. Unknown outcomes remain unremembered. | [`CommandAnswer`](../../rust/loopflow-storage/src/sqlite/command_answers.rs) | `command_answers`, retained for one day | Machine server write worker | Served writes with `idempotency_key` | — |
| **Attend receipt** — an idempotency key bound to one attend | Written in the transaction that changes attendance, so a retry whose answer was never remembered cannot undo a newer attend. | [`set_work_attended`](../../rust/loopflow-storage/src/sqlite/work_local.rs) | `work_attend_receipts`, retained for seven days | `work.attend` | `work.attend` retries | — |
| **LfSession** — one conversation | Session row owns name, ancestry, readiness, completion and publication. Its current capture references an immutable `session_inputs` row written at reservation; resume reads inputs, never `history.db`. Earlier events retain caller and Work attribution. Historical feedback remains readable; current Task reviews happen at Graph breakpoints. | `SessionRecord`, `SessionId` | `agent_sessions`, `session_inputs`, `session_threads`, `session_events`; each provider thread has one owning Session; `session_activity` holds attachment stream readings and terminal-reported status; `session_moves` holds a busy Session's pending move to another agent | Native turn observation retains start/usage/completion; Codex protocol replies record native identity, and the Machine server reads a Codex Session's turns from its app-server at each turn end; Claude and OpenCode record the ID lf supplied on the input only once the provider persists a turn; the Pi extension's `session.boundary` events to the Machine server retain Pi native identity, activity and cumulative usage; the extension's `/bin/sh` bash guard admits the existing watchdog into Pi-owned detached tool groups; Session operations own state | `lf session`, interactive `lf` | `process:cmux` projects the Task title onto its workspace and the attached Session name onto its tab (tmux, mapped under User, onto its window) without owning either |
| **Machine** — execution identity and destination | `MachineId` is identity; the SSH route is mutable. Personal Wave/repository Machine defaults place unowned Work and Sessions; they grant no process authority. Connections, pools and rentals select execution capacity. | [`Machine`](../../rust/loopflow-execution/src/durable.rs), [settings placement](../../rust/loopflow-execution/src/config/placement.rs) | `machines` (id, public name, person); personal configuration declarations | Foreground destination commands and the receiving CLI | `lf machine` (destination commands), `lf set machine`, `lf --machine` (execute on a selected Machine) | `process:ssh` |
| **Installation / Promotion** — selected artifacts and their registration | Owns immutable artifact selection, isolated schema proof, app replacement, server registration/update and rollback. Install follows the recorded stream (`stable`, `--preview`, `--dev`) independently of caller Git state. Checkout updates belong to sync. | [`SwitchReceipt`](../../rust/loopflow-execution/src/installation.rs), [`published installation`](../../rust/loopflow/src/lf/commands/install/published.rs), [server registration](../../rust/loopflow-execution/src/installation/server.rs) | Installation selection and switch receipts; install schedule; OS server registration | The promotion command owns its OS-locked switch transaction; registration delegates to the OS supervisor | `lf self`, `lf self install`, `lf self install schedule`; hidden `lf self install server` client-readiness bridge | `process:launchctl`, `process:/bin/launchctl`, `process:crontab`, `process:systemctl`, `process:/usr/bin/open`, `process:/usr/bin/osascript`, `process:brew`, `process:/bin/sh`, `process:tar` (main packages via `gh`), `process:/usr/bin/hdiutil`, `process:/usr/bin/codesign`, `process:/usr/sbin/spctl` (the main package's signed app) |
| **Client API server** — access to Loopflow on one host | Owns admission, compatibility, framing and bounded delivery. Shared reads/commands own Work semantics; holders and Graph processes keep execution ([What runs on a Machine](index.md#what-runs-on-a-machine)). LOO-718 adds remote client admission; `loopback.rs` serves local review pages and same-origin WebSockets over `127.0.0.1` behind an in-memory capability token. | [`server`](../../rust/loopflow/src/server/README.md) and Swift `ServerProtocol`; [ownership](server.md) | No shadow Work store; socket/incarnation/loopback token are ephemeral. Remote access settings and client credentials belong to server admission in LOO-718. | OS-supervised selected CLI executable, independent of Desktop; holders and Graph processes outlive it | `lf server`, `lf page` | Private same-user Unix socket; loopback `127.0.0.1` for browser review pages; authenticated remote endpoint is LOO-718's extension |
| **Held terminal** — one PTY a holder keeps for a viewed conversation or a Desktop shell | The server resolves the Session once and prepares its provider command. The store-free holder runs that command directly on the PTY and keeps a ring of raw output. The server scans terminal modes and OSC metadata over a bounded raw byte ring, filters replayed history for fresh attaches, relays views by PTY byte position and settles exits. A terminal id names one PTY and is never reused. | [`holder`](../../rust/loopflow-execution/src/terminal_holder.rs), [`transport::registry`](../../rust/loopflow-execution/src/transport/registry.rs) | `held_terminals` rows name the holder's build, exit code and viewing; `agent_sessions.held_terminal_id` links the Session; the exit receipt is a file in the terminal's directory | `lf holder run`, one per build, started by the server and outliving it and installs | `lf resume`, Desktop and phone through `session.open` and `session.attach`; `lf holder`, which only the server runs | Private same-user Unix socket under a kernel lock |
| **Rental / Pool** — a machine rented for bounded time and money, or borrowed from an owned pool | The provider's sandbox is the fact; the rental row records admission (price, cap, deadline) and state, and the provider, or the guardian on the machine, deletes it at the deadline. An on-demand is a provider and hardware with a concurrency and hourly-price limit, and may be a Wave's or repository's Tasks capacity; a pool places unfinished Tasks on the least-loaded member with a free slot (one slot by default). A failed launch returns its claim when the destination confirms no Graph started. The renting Machine exchanges the repository plan and collects Session history while the sandbox runs and finishes both at give-back. Machines rented by hand stay rented. | [`Rental`](../../rust/loopflow-storage/src/rental.rs), [`OnDemand`](../../rust/loopflow-storage/src/rental.rs), [`Pool`](../../rust/loopflow-storage/src/rental.rs), [`Sandboxes`](../../rust/loopflow-execution/src/rental/sandbox.rs) | `pool_machines` retains an owned Machine's pool name, cost, expiry and slot capacity; `rentals` and `machine_records` retain execution facts, `rental_repositories` holds plan bindings, and `session_export_changes` tracks Sessions changed since collection; templates, availability, limits and machine.capacity live in personal configuration | The renting command owns admission, boot and give-back; the provider owns the deadline | `lf machine ondemand`, `lf machine pool`, `lf machine ondemand end`, `lf set machine.capacity <capacity>`, `lf run --rent`, `lf run --pool` | `process:uv` runs the Daytona, Modal, RunPod or AWS bridge; `process:ssh-keygen` forgets a reused tunnel's host key; then the Machine row's SSH edge |
| **Session history projections** — captured events and exact provider evidence | LfSession owns provider outcomes and each run's owner record its result; original payload confers no Graph authority. | `SessionCaptureSpec`, `SessionCaptureManifest`, `SessionHistory`, `ProviderHistory`, `SessionUsage` | Projects LfSession-owned input/history; `history.session_history`, `history.turns`, `history.session_export_changes`, `history.history_revision`, `history.history_meta` in history.db; Machine-local `runs/<prefix>/<run-id>/` immutable payload | shared conversation admission and history | `lf session show --history`, `lf session replay`, `lf usage`, `lf session ls --finished`; Work/status history | `process:lf`, provider harnesses |
| **LfProcess** — one actual lf process | An opaque ID (`LF_PROCESS_ID`) identifies the process. Its owner stores the PID, OS start time and exit. Recorded Run liveness counts unended attempts and launched steps. Observed liveness checks those processes against the OS (`os_process::run_evidence`). Agent provenance grants no control authority. A held terminal is not an LfProcess: its holder is recorded on each attachment it holds, and views hold separate revocable input tokens. | [`LfProcessId`](../../rust/loopflow-model/src/id.rs), [`AgentCaller`](../../rust/loopflow-storage/src/process.rs), [`RecordedProcess`](../../rust/loopflow-execution/src/process/os_process.rs), [`transport`](../../rust/loopflow-execution/src/transport.rs) | Graph attempt and step rows (Graph), `agent_sessions.attached_*`; `processes` (`kind='lf'`) holds only what a released lf wrote, leaving with LOO-965; `agent_limit_recoveries` holds a headless step's usage-limit wait and the `-a` its restart keeps | Foreground commands, holders, Graph runs and other detached Work (`os_process::detached`) ([What runs on a Machine](index.md#what-runs-on-a-machine)); the Machine server's liveness pass ends owners whose process died | `lf run ls`, `lf run show`, `lf session ls`, `lf resume`; ordinary parsed CLI commands | — |
| **AgentProcess** — the provider's OS process | One generation of a Session's agent (`agent_process_id`), recorded on the Session row: launcher, pid, OS start, end and exit. A fresh token fences each attachment. | [`AgentProcessId`](../../rust/loopflow-model/src/id.rs), [`AgentProcessState`](../../rust/loopflow-storage/src/process.rs), `SessionAttachment` | `agent_sessions.agent_*`; the bridge keeps an LfProcess-table row of `kind='agent'` for released readers until LOO-965 | Provider launch and observed settlement; typed admission remains open | `lf session ls`, Task execution inventory | Provider OS process; `process:pi` owns its RPC or native conversation, tools and credentials |
| **Local process observation** — recorded processes joined to OS facts | An owner row's pid and OS start establish an observation, not new ownership: alive means the OS still has that pid with that start time. Failed OS sampling never proves absence. Duplicate or unknown identities grant no signal authority. Doctor's stray scan reports OS processes carrying `LF_STEER_SESSION` or `LF_PROCESS_ID` that no live row claims, and kills nothing. | [`OsProcess`](../../rust/loopflow-execution/src/process/os_process.rs), [`RecordedProcess`](../../rust/loopflow-execution/src/process/os_process.rs) | Owner rows (LfProcess, AgentProcess); no provider registry | Foreground observation and the server's recovery pass | `lf session ls`, `lf run ls`, `lf machine doctor` | `process:/bin/ps`, `process:ps`, `process:sysctl`, `process:lsof`, `process:kill`, `process:which` |
| **Retired GitHub identity cache** | Previously resolved claim emails through GitHub. | — | `github_people` (leaving with LOO-1225) | — | — | — |
| **Disk cleanup** | Hourly maintenance and manual `lf doctor --prune` apply `history.retention_days`, remove stale Home files, and prune abandoned worktrees (with their local branches) and eligible idle build output in completed worktrees across registered repositories. The optional cleaner reclaims idle build caches and superseded Cargo generations. | [Pruning rules](../troubleshooting.md#disk-filling-up-stale-worktrees-and-branches), [cleaner policy](../../scripts/disk-cleanup.md), [runner](../../scripts/disk-cleanup.sh), [repository skill](../../.lf/skills/disk-cleanup.md) | Machine-local config, stores and files. Script removals append to `~/.lf/logs/disk.log` | Hourly server maintenance, manual prune, optional hourly macOS LaunchAgent (`com.loopflow.disk-cleanup`) | `lf machine doctor --disk`, `lf machine doctor --prune`, `scripts/disk-cleanup.sh install` | Open-file inspection (`lsof`), `lf worktree prune` |
| **Provider authentication** — native login and service credentials on one Machine | Claude and Codex own native authentication; Claude reaches other Machines as a forwarded token, and `lf machine auth login` runs Codex's own login there, relaying only the approval. Service sign-in and historical account attribution remain. | [Native authentication](../subscriptions.md), [`provider_auth`](../../rust/loopflow-execution/src/provider_auth/mod.rs) | `provider_accounts`, `provider_account_limits`, `provider_account_switches`, `provider_session_accounts` remain historical; `provider_tokens` also supports service auth; `access_profiles` is unread | Native clients own subscription login and refresh; lf owns service authentication | `lf machine auth login`, `lf machine auth ls` | `provider:claude`, `provider:codex`, `provider:doppler`, `provider:opencodezen`; native homes and service flows through `process:claude`, `process:codex`, `process:doppler`, `process:opencode`, `process:security`, `process:sh` |
| **Leaving the store** — tables nothing reads or writes | Nothing reads or writes them; released `lf` may still query some until the contract migration drops them (`-- leaving:` marks in the [store schema](../../rust/loopflow-storage/SCHEMA.md)). | [Store schema](../../rust/loopflow-storage/SCHEMA.md) | `dashboards`, `dashboard_arrangements`, `metric_instruments`, `metric_observations`, `ondemands`, `pools`, `project_events`, `project_transition_items`, `project_transitions`, `tracker_wave_projects`, `session_steers`, `steer_batches`, `steer_deliveries`, `task_deletions`, `task_issue_identities`, `task_checkouts`, `task_orders`, `task_prs`, `task_pr_repair_incidents`, `tool_responses`, `wave_lifecycle_operations`, `work_pane_layouts`, `blob_tokens`, `git_tracker_changes`, `git_tracker_conflicts`, `git_tracker_destinations`, `git_tracker_imports`, `git_tracker_routes`, `git_tracker_seen`, `planning_destinations`, `planning_peer_changes`, `planning_peer_conflicts`, `planning_peer_imports`, `planning_peer_observed`, `planning_peer_routes`, `planning_user` | None | None | None |
| **Conversation context** — refreshed source block and authoring targets | Fixed additions preserve native instructions; skill/request/clipboard form the first turn. Saved source identities reread checkout files at startup and compaction, within 10,000 rendered UTF-8 bytes. Configured budgets measure authored memory/scratch, never gate launch. | [`ContextDelivery`](../../rust/loopflow-execution/src/context_block.rs), [`ContextBudgets`](../../rust/loopflow-execution/src/prompt/context_budget.rs), [`ContextBudgetReport`](../../rust/loopflow-execution/src/prompt/context_budget.rs) | Checkout sources and complete private references under `.lf/prompts/`; no measurement store | `lf __context-block` serves provider startup/compaction hooks from checkout files, with steers each hook claims from SQLite; foreground size reporting. Missing optional capture payload does not erase native resume identity; malformed retained payload still fails | `lf memory budget` | — |
| **Store change revision** — which displayed domain a commit changed | Derived inside the writer's transaction by schema triggers, never authored and never bumped at a call site. Transcript lines move nothing; usage moves only its own revision, which no subscription reads again for; Wave detail shows token totals as of its last reading. Each `--subscribe` reading pins revisions and database-derived joins in one read transaction; nested readers use savepoints. Events only say when to compare revisions. A confirmation request makes a subscription answer with a reading begun after it. OS/Git/file observations are not transactional facts. | [`StoreRevisions`](../../rust/loopflow-storage/src/sqlite/revisions.rs), [`SubscriptionFrame`](../../rust/loopflow-execution/src/read_stream.rs) | `store_revisions` | Store transaction | `--subscribe` on the ordinary reads | — |
| **Schema frontier** — ordered definition of durable control storage | Migrations on `origin/main` are immutable. `build.rs` uses first-parent history when available. Otherwise it reads [the packaged order](../../release/README.md#packaged-migration-order), which release planning verifies at the cut commit. Any build opens a store whose history extends its own; destructive change is staged, so older lf keeps running against the superset. | [`Migration`](../../rust/loopflow-storage/src/migration_catalog.rs), [`MigrationId`](../../rust/loopflow-storage/src/migration_catalog.rs) | `schema_migrations`; migration files | Private-Home opens migrate themselves; only the install switch advances the shared store, with merged migrations | `lf self install` | Build-time merge order from Git or the packaged snapshot; no runtime edge |
| **Task ownership** — (person, Machine) or unowned | An append-only log; the later entry wins in tracker order. Exactly one writer appends, always one of the caller's own Machines: their Machine holding the claim, else their Wave Machine; nothing routes to another person's Machine. Entries travel as marked Task comments. A later claim takes precedence while the local claim stays open. When the later claimant unassigns, the local Machine reclaims the Task. On refresh or hub sync, the owning Machine restores the assignee on open Linear Tasks when it knows the claimant's Linear identity. | [`TaskOwnership`](../../rust/loopflow-model/src/durable.rs), [`TaskOwnershipEntry`](../../rust/loopflow-model/src/durable.rs) | `task_ownership` (append-only by trigger; each entry names its writing Machine), `people` | The writer's IMMEDIATE transaction, reached through the owning Machine | `lf work claim`, `lf work move <work> --to <machine>`, `lf work unassign`, `lf worktree create --work <work>` | Linear assignee; SSH |
| **Repositories** — repository selection, registration standing, and fleet set-aside | Rust owns folder discovery, manual membership, per-Machine registration standing (`MachineState.repositories`), and the fleet-wide `SetAside` fold (`FleetState.set_aside` on `machines.state`): `folder` discovers repositories for Wave registration without setting outside repositories aside, while `manual` selects only listed checkouts. Both modes report missing checkouts. Desktop, Mobile, Chat `#`, and `lf work ls --all` share the server's `SetAside` conclusion (`known` or `unknown`). Removing membership preserves files and retained Work. | [`Repositories`](../../rust/loopflow-execution/src/repository/selection.rs), `RepositoryMode`, `SelectedRepository`, `RepositoryChange`, `RepositoryRegistration`, `RegistrationStanding`, `FleetState`, [`SetAside` fold](../../rust/loopflow-execution/src/set_aside.rs) | Machine-local config.yaml; locked atomic writes | The server and foreground CLI | `lf config set repositories`, `lf repo`, `lf work ls --all` | — |
| **Desktop shell** — retained execution behind a server-managed shell tab | Creates once, reattaches, closes and keeps ended history; the shell is plain (no hooks or steers) and its viewers hold Task retirement and checkout deletion alongside Session viewers. Explicit close and unassign end it immediately; automatic Task cleanup yields while a viewer is attached. Task retirement requests shell settlement before Git deletion. Rex owns its ordinary shells. | [`desktop::shells`](../../rust/loopflow-execution/src/desktop/shells.rs), [held terminal](../../rust/loopflow-execution/src/transport/README.md) | `desktop_shells` receipts name the held terminal (`desktop_shells.terminal_id`) and the launcher LfProcess | The local server, which routes to the Task's Machine and bridges its terminal; that Machine's holder, including headless Linux | `workspace.shell.start`, `workspace.shell.attach`, `workspace.shell.close` (served RPCs for Mobile and Task retirement) | — |
| **Work memory** | Notes follow the Work tree. Project notes move to their Wave during upgrade. A removed Wave’s notes read at its nearest surviving ancestor. | [Work ancestry](../../rust/loopflow-storage/src/work/ancestry.rs), [memory store](../../rust/loopflow-storage/src/sqlite/work_memories.rs) | `work_memories` | The Machine server exchanges notes through the hub | `lf memory`, launch context | `scope:work` |
<!-- architecture-map:end -->

The public API column covers top-level command families, not every subcommand or
Rust function. [`lf` reference](../lf-reference.md) owns argument-level detail. DTOs emitted
by `--json` are required-field projections; Rust/Swift fixture tests own their
wire parity.

## Truth and projections

The map is the ownership index. Truth remains distributed across Machine-local
SQLite, repository files and Git, the command journal, Linear, GitHub, and provider
homes or Doppler; none is a fallback authority for another.

Intentional copies stay read projections:

<!-- architecture-projections:start -->
| Projection | Authority copied | Freshness and consumer |
| --- | --- | --- |
| [Linear events](../../rust/loopflow-storage/src/sqlite/linear_events.rs) / `tracker_projects`, `tracker_items`, `tracker_wave_sync`, `tracker_events` | Linear planning | Shared entity ingestion orders tracker revisions and retains last-good facts when refresh fails. Canonical Task and Wave views read saved Work with its separate tracker state; ownership checks read retained claims directly. List and detail events store concrete Linear fields in one transaction; there is no public snapshot envelope. Event age and invalidation remain explicit. |
| [`TaskTrackerCursor`](../../rust/loopflow-storage/src/work/task/mod.rs) / `task_linear_observations` | Linear Issue title, description and comment revisions | Reconciliation saves comments and appends deduplicated direction. Team refresh also stores issue state and Project membership through the typed Linear owner; the saved comment projection grants no graph or Process authority. |
| [`GithubObservation`](../../rust/loopflow-storage/src/work/task/mod.rs) / `pull_requests`, `ci_incidents` | GitHub PR/check state | Webhook or foreground reads update Task delivery evidence; GitHub remains merge truth. |
| `tests/fixtures/dto/` | Rust `lf --json` DTOs | Rust and Swift fixture tests reject required-field or enum drift. |
| `rust/loopflow-storage/tests/fixtures/migrations/` | Released schemas that upgrade tests seed from | Rust build/runtime tests and `check_migrations.py` reject ordering, body-byte and checksum drift. |
<!-- architecture-projections:end -->

The Work inventory derives Task conditions from Work, Process and
PR facts. LfSession and Process own ancestry; immutable history keeps
earlier attribution. The transitional joins are listed in the cutover status. No projection acquires launch, Work-mutation,
credential or signal authority. UI grouping is cached presentation, not another
attribution store.

`lf ready` reads `machines.state` with `status: ["waiting"]`. Rust
derives `WorkExecution.status` from local holds, checkpoints, PR landings,
failed queued completions, and the primary Run. `run.show` (`lf run show`) reads the
Run's frozen definition and steps. `run.answer` (a fenced
`lf run`) answers the exact step and generation. The existing Desktop and iPhone lists
remain separate compatibility views.

## Extension rules

| Area | Safe extension | Architectural constraint |
| --- | --- | --- |
| Execution queries | Add an index for a measured Process or LfSession query | Filter before payload IO; identity/ancestry come from the owning row, never fallback files |
| Multi-Machine views | Fan out read-only commands through `lf --machine <machine>` | Do not centralize Machine-local execution ownership or silently mix local and remote scope |
| Process control | Publish birth-validated ownership at the launcher spawn seam | No PID/tmux/Work/telemetry inference |
| Planning input | Add a naturally keyed fact or provider observation | Do not create a global input revision protocol |
| Provider support | Add a provider adapter and normalized stream mapping | Provider credentials/finality remain provider-authored |
| Promotion | Add artifact roles or service adapters within the locked switch transaction | Artifact activation does not depend on conversation discovery |

A new writer must have one authoritative model. Avoid backend dispatch between
old and new representations, dual authoritative SQLite/filesystem records, mandatory
collector daemons, or planning capabilities derived from observation data.

## Appendix: compatibility seams

Compatibility survives only when it crosses immutable external history. Each
seam names its translation and deletion boundary; none is a second current
model.

<!-- architecture-shims:start -->
| Seam | Current concept | Source and removal boundary |
| --- | --- | --- |
| `shim:retired-app-replacement` | An install retires the previous `Concerto.app` before settling the switch. | [`settle_legacy_app`](../../rust/loopflow/src/lf/commands/install.rs); remove after the retired bundle name is outside supported installs. |
<!-- architecture-shims:end -->

## Appendix: historical-only vocabulary

The scanner matches exact phrases, not overloaded words. Provider resume
sessions are current. The work binding
`project:<slug>` is also current; it is not the old Linear-label PM
model.

<!-- architecture-vocabulary:start -->
| Retired term | Allowed scopes | Current language |
| --- | --- | --- |
| `Project Session`, `project_sessions`, `task_sessions` | `rust/loopflow-storage/src/migrations/`, `rust/loopflow-storage/src/migration_runner.rs`, `rust/loopflow-storage/src/tests/fixtures/`, `release/` | Stable Project/Task **Work**; LfSession owns the conversation and native history; a Graph is a Graph process and its step processes. |
| `session context`, `LF_SESSION` | — | Typed Work ancestry and Process/LfSession provenance; transitional launch environment names are listed in cutover status. |
| `lf radio`, `agent bus` | `release/` | Typed Work observations, Steer, synchronous questions, and review GraphSteps. |
| `pm.linear_project`, `projects/<slug>.md` | `release/` | A Wave's Project links one Linear Project → its Issues. |
| `machine-local host`, `machine-global command`, `machine-global mutation`, `machine-global reservation` | — | Machine-local keeper, command, mutation, or reservation. |
<!-- architecture-vocabulary:end -->

The following map gives the destination of retired or transitional representations.
Cutover status identifies which runtime consumers remain; the map does not claim
their deletion is finished.

| Historical or transitional representation | Target owner |
| --- | --- |
| Wave-scoped `wave_chapters` rotation, `waves.current_project_id` | A Wave's one Project (`projects.wave_id`) with Linear Project status |
| Recommended Graph / `graphs.recommended` | Wave or repository default graph |
| `GraphPosition`, `PinnedTaskGraph`, `task_graph_positions` | The Graph process's in-memory cursor; GraphProcess records the graph and each step's node |
| `GraphRun`, `graphs/<id>/position.json` | The Graph process and its step processes |
| Subject selector list on a Run | Typed LfSession/Process ancestry and immutable event attribution |
| Four Session projections, Ask files, composite boundary Session IDs | `agent_sessions`, keyed by stable Session ID, with attached LfProcess and native history |
| Session name/resolution and provider attachment sidecars | LfSession attributes, native identity and exact process evidence |
| Step occurrence / path-string node key | Graph process ID, local node key and iteration tuple on the GraphProcess step row |

Canonical migrations, migration fixtures, and release notes retain historical
names because changing shipped evidence would rewrite history. Operational docs
and current runtime source do not. Dated operational archives belong outside
the tracked source tree.

## Authority and failure invariants

- SQLite owns planning with optional Linear synchronization; observed Linear
  conflicts win while losing intentions remain history. Uncertain delivery stays
  visible.
- An agent launch needs no planning parent, but requires writable admission and
  immutable captured input before provider side effects.
- LfProcess is an actual lf process. LfSession history owns native outcomes and
  usage; a Graph is a Graph process and its step processes, whose exits are its results.
- Command outcome, native completion, current liveness and Work disposition are
  separate facts. Missing terminal evidence stays unknown.
- Causal parentage and Task attribution confer neither process control nor Graph
  settlement. Exact process identity and native scope govern signaling.
- An authoritative conversation attachment is singular; its claim token differs
  from provider identity. Passive readers acquire neither claim.
- A Graph consumes its selected successful native completion under version/claim
  fencing. Failed turns cannot donate verdicts or routes to successful retries.
- Complete closes a conversation or returns review feedback. Readiness and provider
  exit never choose an edge; a following decision owns its own navigation.
- Bind is write-once, same-target idempotent and valid for done Tasks. CLI states
  the permanent target and writes; Desktop confirms. Historical attribution and
  the ownership log survive assignment and attachment changes.
- OS locks cover their named critical sections. Sync fences agents only while it
  merges or publishes; causal identity does not bypass Git or PR mutation authority.
- Store copies preserve evidence without acquiring process authority. Promotion
  and historical-writer continuity remain separate proof obligations.
- Reads are Machine-local unless explicitly routed by `lf --machine <machine>`. Indexed summaries
  precede payload IO; retired files are never identity fallback.
- DTO fields are required unless explicitly optional; Rust/Swift consumers and
  fixtures migrate together.

## Drift proof

```bash
uv run python scripts/check_architecture.py
uv run python scripts/check_architecture.py --behavioral
```

CI runs the default check with Python and Git. Use `--json` for the report
retained by the weekly Architecture Drift workflow.

- Every table from the main migrations and the history schema has exactly one
  owner in `Persistence`. A table name must exist in its database, and a
  `table.column` reference must name a live table.
- CLI families, binaries, internal commands, providers, subprocesses, read
  projections and compatibility shims must appear in the map. Source links
  must resolve, shim markers must exist, and every historical vocabulary
  allowance must cover a current match.
- A production SQL reference to a table marked `-- leaving:` must match a
  recorded table/file pair. Remove the entry when its last reference goes away.
  Remove a pinned `contract::` type when production Rust first references it.
- Work operations exclude Git and Linear dependencies. Workspace and Run
  operations exclude Linear. A seam reports `PENDING` until it has a file to
  check. Neither model nor storage may depend on execution or the CLI.
  The model crate also excludes storage.
- The checker verifies the presence of the Hub serialization and Git config
  guards. Add `--behavioral` to run both and the Rust model contract tests.

A Task Session is an LfSession whose `task_id` names the Task: the Task its
launch declared, else the Task whose checkout is its directory's Git worktree
when it was created. A Graph run records its Task by the same rule, then the Task of
the Session that started it; a Task's work is those Sessions and runs, read by
`task_id` and never by path. A Task can have any number; repo and Wave Sessions retain their
explicit scopes. This term does not restore the retired Task Session controller
or a second conversation store. `lf session ls --orphan` selects open Sessions
with [no Work owner](../server.md#session-ownership).
