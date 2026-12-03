# Harnesses

Each provider (`claude.rs`, `codex.rs`, `opencode.rs`, `pi.rs`,
`antigravity.rs`) gets launched,
observed and recorded here. The provider owns the conversation; lf adds context
at turn boundaries, interjects through hooks and records what happened.

What a provider writes is read one crate down: the stream decoders and
transcript readers are [`loopflow-harness`](../../../loopflow-harness/README.md),
which knows nothing of the store or of launching.

## One launch type per harness

```rust
let launch = Launch {
    config: &config,
    harness,            // resolved once from the selected agent
    kind,               // Chat, Batch, WorkSession or Worker
    recording: &recording, // store, Session and attachment; required before opening
    start: Start::Resume { thread: &thread },
    context_file: Some(&context),
};
```

Native and headless launches share `Launch` and the same per-harness `Launcher`.
`native_session::run` opens and waits for a native client; `drive::run` drives
one headless provider turn. Native results retain the provider's OS exit status;
headless results retain answer text and typed turn failures for retry policy.

The four `LaunchKind` variants match the [glossary's launch names](../../../../docs/glossary.md#loopflows-words).

Work sessions and workers require the Machine server. Chats report turn
boundaries when it answers and keep running when it is unavailable. Batches
read steers directly from the store.
Transport selects `LaunchKind` once before `delegate` carries it out. Workers run
`lf task run` steps and the `ci-fix` run landing starts. In-process callers
such as commit messages, PR text and replay are batches. Task attribution never changes this choice. Resume reads the
Session's binding and primary scope before delegation: a chat reopens as a
chat; a bound or primary conversation reopens as a work session.
`admit` creates the capture and claims its attachment before a native launch;
headless admission claims the runtime's attachment before constructing `Launch`.

Each harness file answers the rest:

| method | answers |
|---|---|
| `capabilities()` | who names the thread, empty-thread replay, steer delivery on reopen, native skills, turn limit, output schema, respawn after crash, install hint |
| `reach(endpoints)` | which recorded endpoint can wake an idle conversation |
| `classify_failure(code, message)` | what an error its decoder reported means for the run: next agent, retry, or nothing lf acts on |
| `hook_callback(payload, declared, thread_file)` | what a hook callback from its provider means: the moment, and whether the conversation is one a person's input reached; Antigravity keeps the thread file on the conversation the person is in |
| `hook_reply(event, delivery, moment, steers)` | the reply that puts text in front of the model, in the provider's shape |
| `open(&Launch)` | native interactive client: argv, hook and title flags |
| `driver(&Launch, events, approval)` | headless stream `Driver`: start, input, interrupt, stop |
| `recognizes(&OsProcess)` | whether a running process is this client: Claude checks its executable path, Pi its arguments |

Each harness is one unit struct (`loopflow_harness::Claude`, `Codex`,
`OpenCode`, `Pi`, `Antigravity`) seen two ways, and those are the only harness dispatch:

```rust
kind.harness()            // &dyn loopflow_harness::Harness: what the client writes, and where
harness::launcher(kind)   // &dyn Launcher: the above, plus launching and anything that reads the store or the process table
```

`Launcher` has `Harness` as its supertrait, so `Launch.harness` answers both.
Core launch and transcript code reads capabilities or asks the harness for policy.
That policy includes input recency, live process ownership and saved-turn detail.
A harness whose server may host other conversations validates it before the
shared AgentProcess close path signals its jobs. A headless Task worker leads
its own OS session, so job-control groups still belong to that worker after
the shell that launched them exits.

An interactive client may `exec` into a held terminal.

| harness | interactive client | names the thread |
|---|---|---|
| Claude | native TUI, prompt on stdin | lf (`--session-id`) |
| Pi chat | native TUI | lf (`--session-id`) |
| Pi work session | native TUI with the lf extension | provider |
| Codex chat or work session | `codex --remote` after lf opens the app-server thread | provider |
| OpenCode | `opencode --standalone`, prompt in `--prompt` | lf (`--session ses_…`) |
| Antigravity | `agy`, prompt in `-i`; its command sandbox does not reach `~/.lf`, so under `yolo: false` the first `lf` command stops at "Run this command?" | provider (hook callbacks; follows `/new`, `/fork`, `/resume`) |

`cargo test -p loopflow-execution --lib harness::launch_matrix -- --nocapture`
runs every harness as a chat, work session, batch and worker against stand-in
provider scripts. It checks that interactive providers keep the caller's
[terminal-host context](../../../../docs/dev/environment.md#terminal-host-context)
and that headless providers drop it. The transport fixtures cover held-terminal
exec handoff and environment cleanup.

A headless OpenCode turn is one `opencode run --standalone --format json --auto`
process: the prompt on stdin, one JSON line per finished part, and an exit that
settles the turn. Each later turn is another run on the same `--session`. lf
starts no OpenCode server. The context plugin, loaded through
`OPENCODE_CONFIG_CONTENT`, supplies instructions, context, steers between tools
and, for a work session or worker, turn reports to the Machine server.

A headless Antigravity turn is one `agy --input-format stream-json
--output-format stream-json` process: one message on stdin, one JSON line per
step, and an exit that settles the turn. Each later turn is another run with
`--conversation`. Instructions and hooks ride in a folder of the launch's own
under `.lf/prompts/`, handed over with `--add-dir`; nothing is written to
`~/.gemini`. Its one hook, before every model call, is the start, the prompt
and the after-a-tool boundary. A subagent runs the same hooks under its own
conversation id with an empty `lastUserInput`, and lf answers only a
conversation a person's input reached. `/new`, `/fork` and `/resume` in the
terminal continue the same `agy` under another id: its first model call
rewrites the launch's thread file and is a start. In a
worktree lf created, the terminal is trusted for that session through
`--settings`, so the folder dialog does not stop the launch.

## Steers and worker behavior

Context and steers reach every harness the same way: it runs
`lf __context-block` when the conversation starts and after each tool. Claude
and Codex run it as a declared hook, as does Antigravity (before every model
call, gated by a script so a call with no steer waiting starts no lf);
OpenCode's plugin and Pi's extension start it themselves. In the worker test each stand-in makes those two calls around
one tool (`tests/support/tool_turn.py`) while `lf steer` runs in between, and
reads back the block naming its Session and Task, then the steer. The plugin
and the extension themselves run under Node in `harness::context::tests::`.
On real OpenCode 2.2.1 and Pi 1.3.0 workers, a steer sent mid-step changed
the code each wrote. OpenCode keeps no system text between requests, so its
plugin sends every steer it has heard with each later request.

lf reads usage from each provider's transcript. Pi's session file uses its own
entry ids, so lf joins an unmatched Pi entry to the recorded turn whose
timestamps cover it. Antigravity's turn is named for the step index its stream
and its transcript share. The usage then appears in `lf history usage --task`.

`opencode run --auto` cancels a question itself and tells the model to go on
with assumptions; lf fails the turn at that tool call and stops the run. Pi
opens an extension dialog, and lf fails the turn there. Both record the turn
with the error code `unanswered_question` and the question. `lf task run` stops
on it after one attempt, and it and `lf task status` print the question and the
`lf steer` that answers it; the next run's conversation hears that steer. lf does not read a headless Claude's, Codex's or
Antigravity's question: no decoder fails a turn on one, and none has been recorded.

On all five harnesses, `lf task interrupt` ends the worker with exit 130,
records its turn as interrupted, and leaves the Graph at that step. The next
`lf task run` starts the step in a new conversation.

An idle conversation is woken through its provider's endpoint
([Waking an idle conversation](../../../loopflow/src/server/README.md#waking-an-idle-conversation)):
Claude's inbox, Codex's app-server, OpenCode and Pi's plugin/extension socket,
and Antigravity's holder or chat parent.
An interactive OpenCode launch reports each turn's first request and its end, so the
server knows when it is idle; Pi reports every event. Both name their socket
as they start. A work session reopened on Claude, Codex, OpenCode, or Pi takes
the steers saved while it was closed as a turn; Codex's launch reports the start
its app-server's hook would only report inside a turn.
Antigravity starts an idle wake or a reopen with the steer text in `-i`.
The holder or the chat's own `lf` replaces the child in the same terminal
for an idle wake. The first
`PreInvocation` confirms the opening prompt's claimed steers. A steer that
arrives during a turn goes into a `userMessage` in the hook reply. Context
goes into a separate `systemMessage`.

Each harness's decoder reports a provider failure as an error event, and
`drive::run` asks that harness what it means (`classify_failure`), once, at the
event. The gravest answer of a failed turn (revoked login, spent quota,
unserved model, then transient) is the result's `failure`; the retry policy
reads that and never the error text. Claude and Codex leave transient failures
to lf; OpenCode, Pi and Antigravity retry their own, so theirs answer `None`.

A skill keeps one `LfProcess` across successive provider `AgentProcess` instances.
Its shared `LfProcessRuntime` in [`process/runtime.rs`](../process/runtime.rs)
holds the current attachment, provider, thread and outcome, with no
separate execution ID. Native launch and headless respawn use that private state;
harness input, shutdown and pending operations retain the exact store and
attachment selected at launch. Claude respawn gets a new attachment through the
runtime without changing those earlier snapshots.

The runtime holds a `SessionRecorder` under the same lock. The recorder publishes
input in [`session_record/capture.rs`](../session_record/capture.rs) and writes
history and receipts in [`session_record.rs`](../session_record.rs); it cannot
launch or stop a provider. Provider identity in memory advances before best-effort
history writes, so a recording failure cannot change which provider or thread a
retry continues. Later observations retry unrecorded identity without duplicating
successful writes.

The runtime retains the store that admitted its attachment for launch, retry and
cleanup. Completion settles the attachment before writing the receipt; final
destruction also settles unfinished runtime state, including after a recording
panic. A failed receipt write remains a headless caller error. Retrying that
write can record the same outcome but cannot reopen the runtime or change its
result.

Native clients own authentication. Saved account rows never select or activate
credentials. Headless classified refusals follow configured model/harness order;
interactive refusals leave the thread open without resending input. Once a spawn
is requested, retry needs an observed exit or confirmed shutdown before replacing
it. Passive usage and refusal facts remain provider-authored and write no account
routing state.

Native exit handles attachment cleanup separately and adopts a plain
`SessionRecorder` from `CaptureHandoff` to finish recording. It does not reconstruct
live runtime state. Recording failures there are logged; the provider's exit
result stands. See [execution](../../../../docs/dev/execution.md#runtime-and-recording)
for the ownership model.

## Session identity

The start and compact context blocks name the Loopflow Session and its Task
identifier and title when it has exactly one. Launch captures those in the
existing delivery file; managed start/compact boundaries refresh that file
through the Machine server. Batches read the launch snapshot without
opening a store or connecting to the server. Fixed provider instructions carry no
Session or Task identity.

## lf never breaks the conversation

lf is a session manager, context adder and hook interjector on top of a harness,
never a middleman that can get in the way (Jack Heart, 2026-11-05). It is never in
the byte path between a person and their provider except as a pass-through that
keeps passing when lf's own state is unavailable: a store that is locked, refused
by its reader floor, missing a column or gone; a hook that fails; a lock that
cannot be read.

Every lf invocation at a turn or tool boundary is best-effort. Every launch's
hook reads the Session's unread steers, Task updates among them, from the store, in
its own process, and at a tool boundary only when a steer may be waiting
([Every launch reads its own steers](../../../loopflow/src/server/README.md#every-launch-reads-its-own-steers)).
A chat or batch
([which launches are managed](../../../loopflow/src/server/README.md#turn-and-tool-boundaries))
does nothing else: it reports no boundary and asks no server. A managed launch's
hook first sends one `session.boundary` request to the Machine server at
`machine.sock` with a two-second deadline, and the server records the turn,
acknowledges the native input and, after a turn ends, records Codex turns,
refreshes planning and starts a pending Session move ([Turn and tool boundaries](../../../loopflow/src/server/README.md#turn-and-tool-boundaries)).
When the server does not answer, the hook still reads its steers, exits 0 and
records the gap once per native conversation in
`logs/lf.log`. The turn or tool completes without it. A recording gap is one
concept, `store::RecordingGap`: one log line per changed failure and one when
lf's state answers again, whether the gap lives in the server's
memory or, for hooks that are a fresh process at every boundary, in a
`.store-gap` marker beside the delivery file. The next hook that reaches
the server sends the marker's gap with its request; the server writes it into
the Session's history as one `store-gap` observation (first and last miss) and
the hook clears the marker, so a turn lf never saw reads as unknown rather than
as still running. Native usage refusals remain with the provider; hooks do not switch logins. The Pi extension and OpenCode plugin live inside the provider's
process, so they send the same request on a `machine.sock` connection of their
own, one per boundary, instead of starting `lf` at each boundary
([OpenCode and Pi report from inside the provider](../../../loopflow/src/server/README.md#opencode-and-pi-report-from-inside-the-provider)).
A server they cannot reach, or an lf they cannot run, goes to their own log
(`logs/pi-extension.log`, `opencode.stderr.log` beside the capture), never to
the conversation. The server
delivers typed input to a held terminal even when it cannot record it, and
holds the Session in memory instead. Quitting returns the provider's own exit within a second; exit
records finish in the background or are lost. Nothing about lf's own state ends a
conversation either: a removed, rebuilt or superseded lf executable leaves its
holder serving until the person quits or resumes elsewhere.

Codex (`codex_connection.rs`) has no relay: the Codex TUI connects straight to
its private app-server. lf sends the first turn there before the client starts;
its hooks reach the Machine server, which reads the thread's turns at each turn
end. An app-server the server cannot read is a recording gap; history fills it
at the next turn end or launch.

## Task updates

Keep several Task conversations open while a Graph finishes and a teammate adds
a comment. Each work session hears what changed on its Tasks: a Graph
run that settled, with its error when it failed or blocked, the Task stopping
at an interactive step or the end, a merged PR, the Task closing, or a
comment from anyone else. A comment with direction arrives once as a steer
(source `comment:<id>`).

A Task update is a steer lf writes (source `update:…`), owned by the Task. No
writer sits at each fact: `task_updates::write` compares the Task with its
last reading (`task_update_readings`) and saves what moved, one steer for its
position, runs, merge and close, and one per comment. Whoever looks first writes it for
everyone: a conversation's hook before it claims its steers, or the Machine
server before it wakes an idle conversation
([Waking an idle conversation](../../../loopflow/src/server/README.md#waking-an-idle-conversation)).
A second reader of the same change finds the reading already moved and writes
nothing. So an exit no one recorded is still reported the next time anything
looks.

Only interactive conversations read updates, never the Session whose comment
it is, and only they look: a worker Run rebuilds no Task history. The Task's
first reading is a baseline, and a conversation that just started marks the
updates written before it as read. The steer is rendered as an observation,
not direction. While a Graph runs, the reading keeps its last settled position.
Desktop and `lf task status` show each live step. Comments and steers can still
wake the conversation. A reading saved mid-run stays quiet about that run until
it settles. If the process died before it recorded an exit, the update gives
its outcome as unknown. The server caches the revision at which a Task had
nothing new.

A Task with a parent is conducted by its parent's interactive conversations.
The same reading writes them one notice (source `notice:<Task>:<key>`, owned
by the child) when the child's standing moved: it stopped at an interactive
step, a run ended without succeeding, its PR merged, it was completed or
abandoned. Steps passing inside a run write none. A child starts from nothing,
so its first reading is compared with an empty one and a child nobody read
before it stopped is still news. The audience is one definition,
`task_work::conducted_tasks`: a notice reaches the Sessions whose Task is the
child's parent and never the child's own, and steers saved for a child stay
with the child. A closed child whose reading says so is not read again.

### Step lines

Steps passing inside a run reach the Task's open work sessions as step lines,
never as steers: they claim nothing, wake nothing and stay out of the model's
context. Each launcher says what a person sees of them,
`Launcher::step_display`:

| Harness | `StepDisplay` | What appears |
|---|---|---|
| Pi | `Log(socket)` | a `loopflow-step` entry in the transcript (`appendEntry`, drawn by its entry renderer, never sent to the model) |
| Claude | `Latest` | the newest line in a work session's status bar, after the person's own `statusLine` command |
| Codex, OpenCode, Antigravity | `None` | Desktop and `lf task status` only |

A `StepLine` is `{key, text}`, with `key` = run/step/phase and `text` from the
same position sentence `lf task status` prints (`GraphStepProcess::position()`)
plus started/ended and duration (`step_lines::current_run`); once the run
ends, one more line gives its outcome and span, worded as the settle update
words it (`succeeded`, or `failed at gate · pass 2`; `unknown at gate`, with
no span, for a run whose Graph process died without writing its end). A run
whose written end precedes the conversation's provider process start is not
shown there; a dead run has no written end, so every open conversation shows
its ending until the next run starts. When the run's newest
line changes the server sends the current run's lines to every `Log`
conversation on its extension's wake socket; the
receiver drops keys it already holds, so a restart or a reopened conversation
replays the run without duplicates and no cursor is stored. For `Latest` the
server writes the newest line to the provider process's step file
(`step_lines::file`, `$LF_HOME/steps/<agent process>`, named to the
provider as `LF_STEP_LINE`); after the run it rests on the run's outcome until
the next run starts. Each reading removes every file in `$LF_HOME/steps/`
whose conversation is not open, including those a stopped server left.
Claude's per-launch `statusLine` (`context::claude_args`) runs the person's
own status line command (local project, project, then user settings, read at
launch) and then prints the file; it never opens the store, and a missing file
prints only the person's line. Chats get no step lines. `HarnessKind::ALL` is
tested so a new harness must choose.

OpenCode stays `None`: its TUI draws a `session.synthetic` message only when
it carries a description, and every one reaches the model as a user message on
the next turn (2.0.32), so a log there would be model input.

`Reach`, `Endpoints` and `Launcher::reach` name where a conversation can be
sent to, busy or idle; the wake path filters for idle itself.

The revision's triggers follow Task membership, Graph and step facts, comments,
a PR merging, a Task closing or changing parent, and delivery receipts. Transcript, usage, availability and ordinary tool-process
writes leave it unchanged, so idle conversations cost one revision read per
store change.

### Regression acceptance

Run `cargo test -p loopflow-execution --lib harness::task_updates::tests::` for what an
update reports, `server::boundary::tests::` and `server::wake::tests::` for its
delivery, and `harness::codex_connection::tests::` for the Codex turn start.
Revision upgrades have `store::migrations::tests::task_update_revision_upgrade_preserves_existing_counters`.
`performance_tests::task_wait_reuses_its_store_and_builds_status_only_on_return`
checks the CLI wait loop; `ops::task::tests::task_wait_condition_releases_terminal_tasks`
checks completion, abandonment and missing Tasks.
Use the environment isolation in [verification commands](../../../../scripts/testing.md).
