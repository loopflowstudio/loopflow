# Sessions

You've run `lf resume LOO-12` (`lf session resume LOO-12`) and landed back in a
Task's conversation. Every managed conversation `lf` starts,
interactive or headless, is a Session: it keeps its name, its Task, and its
provider's native history, whichever terminal or agent it ran in. This page
covers finding them, bare `lf` outside Git, steering them, restarting or
switching agents, what keeps running through an update, and what comes back
after a crash.

## Resume or open another view

```bash
lf resume                          # this Workspace's ongoing conversation (Task, area, or repo)
lf resume LOO-12                   # a Task's conversation, from anywhere (positional Work, Session, or loopflow:// URL)
lf resume <session>                # an exact Session or provider conversation ID
lf resume LOO-12 --unfocused       # attach without assuming this terminal has focus
lf open LOO-12 --tab               # attach a second view in a sibling tab
lf open LOO-12 --focus             # reveal an existing view without opening a new one
```

A conversation can be open in multiple terminals (and Desktop) at once, and
every view can type: a draft started in one appears in the others. Size, colors,
and the agent's focus follow the view you are using: the live view you most
recently focused or typed in. Running `lf resume` in a terminal takes the size
right away. Desktop panes start in the background. Views with piped stdin and
terminals opened with `--unfocused` also attach without assuming focus. They take the size when the terminal reports
focus, you type, or the current owner leaves and they are next in line.
Ghostty reports focus on attach if its pane is already focused. A reconnecting
view uses the last focus it observed. See [Workspaces](workspaces.md) for host
support (`desktop`, `rex`, `cmux`, `herdr`, `tmux`, `terminal`).

| If the conversation is… | `lf resume` does… |
|---|---|
| Missing for this scope | Starts a new one |
| Running in a held terminal (shown or hidden) | Attaches another view here; existing views stay open |
| Ended or crashed | Continues the provider thread it saved (paints last screen while reopening), or starts again from its first request |
| Stopped, in a directory that is gone (a done Task's retired checkout or deleted worktree) | Continues it in the repository's main checkout |
| Running in an unshared terminal (`lf <skill>` elsewhere) | Leaves the client running and asks you to choose `--take-over` or `--fork` |

`lf open`, Desktop, and Mobile also leave unshared clients running by default,
even after you bind the chat to a Task.

In a terminal, including one opened with **Open in…**, choose either command.

```bash
lf resume <session> --take-over    # stop the other client and continue here, losing unsent text
lf resume <session> --fork         # leave it running and start a new Session from its log
```

In Loopflow Desktop, switch to **TUI** on the local or remote Machine.
In Loopflow Mobile, choose **Use terminal here**, then **Start it**.
If the Session is running in another terminal, choose **Take over…** to
review the warning. Confirming **Take over** stops the other client, discards
its unsent text and opens a shared terminal here. Dismiss the confirmation
to leave the other client running.

For a fresh provider thread seeded with what the last one knew, run
`lf restart` (`lf session restart`).

As the server prepares a checkout or starts a provider, `lf resume`,
Desktop, and Mobile show progress and any errors.

```console
$ lf resume LOO-12
Checkout ready  1.2 s
```

If preparation fails, the same error reaches whichever surface opened the
Session, no held terminal is left behind, and the failure is recorded on the
Task.

Managed interactive conversations (Task, Wave, and repository) keep their Work
open, but the Machine server shuts down an unviewed provider process after
30 minutes idle ([Idle shutdown and resident cap](#idle-shutdown-and-resident-cap)).
Unattending a Task (`lf unattend`) or turning on `auto` (`lf work update <WORK> --auto on`) also
shuts down an idle, unviewed Task conversation cleanly once any active turn,
tool call, or unsent draft clears—leaving it dormant until you message it in
Chat, switch to **TUI**, or run `lf resume`.

An attached viewer keeps its Task conversation or Workspace shell and the
checkout open through completion, abandonment, and Mac sleep. Completion
cleanup waits about 15 minutes after the last viewer leaves and for live
work to settle. Abandonment closes unviewed terminals immediately.
Closing a shell tab or unassigning the Task still ends the terminal.
You can resume a saved conversation later without reopening the Task.

Use `lf resume platform/sync` for named Work. A Work with a
checkout opens its checkout conversation. Named Work without one opens
its own ongoing conversation on its configured Session Machine. `lf resume`
always attaches where the Session lives (locally or over SSH) and never
silently moves Work across Machines; move Work explicitly with
`lf work move <WORK> --to <MACHINE>`. Changing
the name keeps that conversation. Session JSON reports the owning Work's
ID in `work`, or `null` when no owner was recorded.

## Four kinds of launch

Loopflow names every launch by two choices: interactive vs. headless, and
managed by the local server vs. bare:

| Kind | Started by | Terminal & lifetime | Server involvement |
|---|---|---|---|
| **Work session** | `lf resume <WORK>`, interactive Flow steps, area/repo sessions, Desktop panes | Runs in a **holder** process; outlives windows and `lf install` | Records turns and wakes idle conversations for direction, breakpoint reviews, and conductor notices |
| **Worker** | Headless steps of `lf run` | Headless; runs in its own process | Records turns; keeps running if server stops |
| **Chat** | `lf`, `lf <skill>`, `lf : <prompt>`, `lf -i` | Runs directly in your terminal (`Ctrl+C`/`Ctrl+Z` go straight to the agent); ends with the terminal | Inside Git: optional (reports turns and wakes on steers and notices while running; reads transcript at exit). Outside Git: none (zero server or SQLite writes). |
| **Batch** | `lf -b <skill>`, `lf -b : <prompt>` | Headless child of its caller; prints output and exits | Inside Git: reads transcript at exit. Outside Git: none. |

### Bare `lf` outside Git

Outside any Git repository, `lf`, `lf <skill>`, and `lf : <prompt>` work across
all supported harnesses (`claude`, `codex`, `opencode`, `pi`, `agy`) without
starting the Machine server, opening Loopflow's SQLite stores, or creating
`.lf/` in your working directory. Prompt files stay in a temporary directory.

```bash
cd ~/scratch-notes
lf : "organize these markdown files by topic"
lf -b debug -c
```

These launches use your native harness login and file-based agent preferences.
Use `-a <harness[:model]>` to pick a provider explicitly. Batch mode prints
the native CLI's output and returns its exit status.

Loopflow tells the agent how to run `git init`, make an initial commit, and
start managed Work with `lf work create --run`. Outside-Git launches do not
appear in Desktop, Mobile, or `lf session ls`. They cannot be reattached by
`lf resume`, and their spend does not enter `lf config`.

A Session can change kind between launches: for example, binding a chat to a
Task reopens it as a work session next time.

Starting a chat from inside an existing Claude Code, Codex, OpenCode, or
Antigravity conversation starts an independent Session. The chat inherits shell
settings such as `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, and API keys, with parent
Session markers removed.

Direct chats (`lf`, `lf -i`) keep your pane's terminal-host variables.
Detached runs, batches, workers and held work sessions drop them.

```bash
# Inside a Rex or tmux pane:
lf -b : 'printf "rex=%s tmux=%s\n" "${REX_BLOCK:-}" "${TMUX_PANE:-}"'
# rex= tmux=
```

Reopen a held work session in another pane and `lf open --focus` follows
you there. [Terminal-host variables and viewer placement](dev/environment.md#terminal-host-context)

### Work session environment and launch flags

A work session runs in its Machine server's environment on every start,
including recovery and idle wake. Before accepting requests, the server waits
for your interactive login shell to report its exports, including variables set
in `.zshrc` and tool directories added to `PATH`. If the shell fails or takes
more than 15 seconds, the server still answers `ready: true`, logs
`Using inherited environment for held terminals` to `~/.lf/logs/lf.log`, and
uses its inherited environment with a repaired `PATH`. Run `lf server restart`
to pick up changes to startup files for future launches. Already-running
providers keep their environment.

Exports made only in the terminal you opened and per-checkout environment
changes do not travel with `lf resume`. A direct chat normally inherits your
shell environment. Under `agy --server`, Antigravity runs commands in the
shared daemon's environment. For agent-run `lf` commands, Loopflow replaces
inherited Session markers with the live conversation's Session and holder
terminal. If you use a custom `LF_HOME`, set it on those commands so they can
find that Machine's store.

Run `doppler run` or `uv run` inside tool commands that need secrets or a
virtual environment. Exports from the launching shell, including `direnv`
settings, may be missing. Stopping the daemon does not opt out. The next
interactive Antigravity launch tries to start it again.

Launch flags (`-a`, `--yolo`, `--docs`, `--clipboard`) apply
when the open starts a provider, and `--docs` and `--clipboard` shape the first
turn if that open prepares one. Joining a running terminal does not change it.
To continue on a different harness, choose it with `-a`. Recovery and idle wake
use the Machine's configuration again. To open the repository's own Session from a Work checkout,
use `lf session resume --repository`.

## Survive updates without interrupting work

```bash
lf resume LOO-12                   # terminal 1: agent is mid-turn
lf install                         # terminal 2: upgrade lf
```

The agent keeps streaming. Your terminal pauses briefly (Desktop **TUI** and
**Shell** panes show **Reconnecting…** over the current screen) while
`lf install` swaps the server, then continues right where it left off with
everything printed in the meantime—preserving scrollback position, selection,
and focus. Nothing is resent.

This works because work sessions run inside a separate `lf holder run` process
beside the server. `lf install` restarts the server and never restarts a
holder: existing conversations stay on the build they started with, new ones
start in a holder on the new build, and each old holder exits a minute after
its last conversation ends. While the server is away, the holder buffers the
newest 2 MiB of output per conversation.

Some updates require a newer build of `lf` to read the database. When an
update sets this reader floor, the [server stops before migration](server.md#updates-and-disabled-background-access).
The holder keeps the agent running and pending steers stay queued.

With `agy --server`, the updated Machine server wakes the open conversation
directly. A standalone Antigravity chat whose `lf` can no longer read the
store hands the terminal and queued steer to the installed `lf` with
`lf session resume <id>`. If it cannot verify a different build, it warns
and leaves `agy` running.

| Event | Running agents | Open views |
|---|---|---|
| `lf install`, `lf server restart`, or server crash | Keep running | Pause, then catch up from buffered output |
| Agent process killed | That agent ends; attended manual Task conversations restart automatically | Report exit, then reconnect |
| Holder killed or reboot | End; attended manual Task conversations and recoverable Runs restart automatically | Close / reconnect |

To move a long-running conversation onto a newer `lf` build immediately, quit
its agent and run `lf resume`.

## Idle shutdown and resident cap

```console
$ lf session ls
session_675c…   closed    LOO-472     CI under five          last turn ended 34m ago · 162.4k in (151.0k cached) · 1.3k out
$ lf steer LOO-472 "also check the macOS timeout"
Saved 0199a410 · Task conversation "CI under five" is set to reopen
```

The Machine server stops a managed Task, Wave, or repository Session’s provider
and closes its held terminal after 30 idle minutes. For Codex it stops both the
terminal client and its app-server. The timer runs from the later of the last
recorded activity and the last terminal viewer’s departure. Time asleep counts.

Both the timer and the optional resident cap keep a Session running while it has
an attached viewer, an unsent terminal draft, a pending harness switch, or
unread direction. After a server restart, idle shutdown and Task cleanup
give viewers 10 seconds to reattach to a previously viewed terminal.
A provider must have yielded with no open tools, background tasks, crons,
pending input, or working Program Status. Bare CLI chats and headless workers
have separate lifetimes.

Set `session.max_resident` to evict eligible Sessions in order of oldest
activity whenever this Machine exceeds the cap. A recent viewer departure
resets the timer but does not change that order. The cap can be exceeded
while all remaining providers are busy or protected.
[Configure the timer and cap](config.md#idle-session-shutdown-and-resident-cap).

A dormant Session keeps its Work open, its transcript readable in Chat, and
its composer draft intact. Desktop and `lf session ls` show it as closed.
Crash recovery leaves it asleep. A Chat message, an explicit steer, a waiting
checkpoint from an unattended child Task, a conductor notice, or a terminal attach
(`lf resume` or Desktop **TUI**) wakes it. Passive Task progress waits for the
next turn.

When a wake starts a fresh thread for cold-cache rollover or a queued harness
switch, the continuation and waiting direction arrive in one opening turn.
If the wake fails, the Session shows the reason and the command to reopen it.

## Auto-recovery after a kill, crash, or reboot

```text
$ lf session show session_675c
session_675c · detached · CI under five
agent: claude:opus  work: LOO-472  ws: loo-472
status: died 12:01 (exit 137) · starting again (attempt 1)
next: lf session transcript session_675c · lf session steers session_675c
```

- **Task work sessions** that die without you quitting them (killed, crashed,
  logout, reboot) are restarted automatically by the server from their saved
  thread on the same provider and login, only while attended (`lf attend`)
  and with `auto` off. Otherwise, reopen the conversation explicitly. Cut-off
  turns are never replayed. Pending steers arrive at the first boundary.
- **Task runs** (`lf run` and its workers) are carried
  again from the step they reached. Checkpoints stay parked, and recovery never
  turns auto on.
- **Work sessions you quit** (`/exit`, `Ctrl+D`, `Ctrl+C` at the prompt) or
  that shut down cleanly on `lf unattend` / `lf work update --auto on` stay dormant
  until you message them in Chat, attach them, steer the Session by ID, or steer
  an attended manual Task with no live Run.
- **Idle-stopped work sessions** stay [dormant until needed](#idle-shutdown-and-resident-cap).
- **Paused Tasks** (`lf run pause <run-id>`) keep an open primary conversation running.
  Attendance and auto mode still govern recovery and Work steers. Runs and
  worker retries wait for [`lf run`](work.md#pause-a-task).
- **Backoff.** After a reboot, the server brings Tasks back one at a time, most
  recently active first. Repeated deaths back off from 1 minute up to 30
  minutes and stop after 5 attempts without a finished turn or step, printing
  the command to restart manually (which resets the counter).
- **Missing transcripts and disposable history.** If a launch ends before
  the provider saves history, `lf session ls`, `lf resume --explain`, and
  Desktop show **Try again**. Reopening or forking the Session starts a
  fresh thread with the original request, if any.
  If a saved Claude or Codex transcript expires or disappears, reopening
  the Session or running `lf -b steer` reports the loss and starts fresh.
  Pi reports an error if its saved conversation file disappears.
  Loopflow creates `~/.lf/history.db` when it first records a turn or Session
  observation. Reading Work leaves the file absent and reports local spend as
  unavailable until then.
  Resumable inputs and authoritative provider-thread ownership (`session_threads`)
  live in the main store separately from `~/.lf/history.db`, so deleting or
  locking `history.db` degrades missing live usage to `null` (never `0`) without
  preventing Session resume, Run admission, checkpoint replies, or steers, and
  recreating `history.db` starts a new generation so prior synced hourly rollups
  stay intact instead of being retracted to zero. A saved conversation with an
  intact transcript always resumes its thread; if the provider refuses, the
  Session stays as it was.

  ```bash
  lf resume 7f3a2c
  # This conversation has no saved claude transcript; starting it again from its first request.
  ```

`lf machine doctor` reports remaining PTYs (each held work session uses one).
In `--json`, each Session carries its `outlook` (`starting`, `coming_back`,
`waiting_for_you`, `quit`, `could_not_start`) and a ready-to-display
`status_line`.

Chats, batches, and Wave/repo conversations do not auto-restart; reopen them
with `lf resume`.

## See what every conversation is doing

```bash
lf session ls                              # open interactive conversations in this repo
lf session ls --available                  # conversations ready for your next turn
lf session ls --headless                   # include running headless workers
lf session ls --finished --since 1d        # newest-first finished conversations and headless runs (`--limit N`)
lf session ls --all                        # across every repository on this Machine
lf session show <session>                  # summary for a live, dormant, finished, or copied Session (--json for SessionCard)
lf session search "retry budget" --since 30d  # search recorded and collected conversations
lf session transcript <session>            # recent bounded turns (local or collected); --subscribe --json streams live
```

```text
$ lf session ls
session_21fe…   active    Repository  Agent platform craft   turn running 2m14s
0199a213-81c0…  active    raw claude  ~/src/app              turn running 41s
session_675c…   detached  LOO-472     CI under five          last turn ended 3m ago · 41.2k in (38.0k cached) · 1.1k out
```

`detached` means a held conversation is running with no terminal currently
showing it; `lf resume` reattaches. If you see `running · checkout missing`,
see [A live Session lost its checkout](troubleshooting.md#a-live-session-lost-its-checkout).

Turn status also covers raw conversations. Loopflow reads the tail of each provider's
own transcript read-only (`~/.claude/projects`, `~/.codex/sessions`,
`~/.pi/agent/sessions`, `~/.local/share/opencode/opencode.db`), so even plain
`claude`, `codex`, `pi`, or `opencode` sessions you started outside `lf` appear
marked `raw` with live turn status. Antigravity conversations lf launched are
read from `~/.gemini/antigravity-cli/brain`; a plain `agy` is not listed,
because its transcript does not say which directory it ran in. Pass `--no-raw` to hide them.

To adopt a raw conversation into Loopflow, pass its provider ID to `lf resume`:

```bash
lf resume 0199a213-81c0-7800…      # becomes a tracked Session you can rename, bind, and resume
```

For open Sessions, `--work <selector>` lists a Work subtree. It includes the
selected Repository Work's primary conversation (`lf session resume --repository`)
even when dormant. `--orphan` lists conversations with [no Work owner](server.md#session-ownership),
including plain unbound chats, raw conversations outside Task checkouts, and
repository primaries without a selected Repository Work.

Filter by `--primary [task|wave|repository]`, `--on claude[:opus]`, or
`--search <text>`. Use `--page --json` and `--after <cursor>` for stable pagination.

Transcripts show whether a turn is running and for how long, when the
last turn ended or was interrupted, and its model and tokens. Transcripts
cannot tell whether an active turn is paused on a permission prompt or question
(providers write that only after you answer), so those read as `turn running`
unless the agent reports status directly.

## Long conversations start a fresh thread when the cache is cold

```console
$ lf resume LOO-12
Earlier claude thread set aside: 210k tokens at its largest, idle 1h10m.
Starting a fresh thread from the conversation log.
```

A provider's prompt cache goes cold once a thread sits idle. After that, the
next turn on a big thread pays to read all of it again. When a Session's last
turn peaked at **150k tokens or more** and ended **30 minutes or more** ago,
`lf resume` and wake start a fresh thread on the same harness instead. The Session keeps its ID, title, Task, skill, and terminal. The new thread
opens with the last messages from `conversation.md`, its full path (the agent
reads more with its own tools), and the usual plan and memory. Opened with no
message, the agent says what it picked up and waits for you.

The same Session five minutes after its turn, or at 60k tokens, continues its
native thread untouched. If Loopflow cannot read the thread's size or end time,
or the log, it continues the native thread; unknown is never treated as cold.

```bash
lf resume LOO-12 --explain         # says when the open would start a fresh thread, and why
lf set --global rollover_tokens 0  # never roll over
lf set --global rollover_idle_seconds 3600   # wait a full hour
```

Opening a running held terminal adds a view. Running clients are not
restarted on a timer. When `lf steer` or a Task update reaches a cold, large
held Session with no unsent draft, its client restarts in the same pane on a
fresh thread with the steer as its first request.
A Session with a draft in its terminal keeps its live client. The steer arrives
in place through an available inbox (or through `agy --server` on Antigravity).
In standalone Antigravity, it waits for the next turn.
A pane or foreground conversation you type into after a long break replays
its full context for that turn. Loopflow checks the idle time when a steer
wakes a held terminal or `lf resume` needs to launch a client.
Reopening a Session whose fresh thread has yet to finish a turn reuses that
thread.

`lf usage --weekly` bands turns by the largest single request in the turn for
`claude`, `codex`, `agy`, `pi`, and `opencode`; a turn without usage reads
`unknown`, never zero.

## Restart on a fresh thread or switch agents mid-conversation

`lf restart` (`lf session restart`) starts a fresh provider thread seeded from
the conversation log and attaches to it. Pass `--prepare` to return the
`SessionRecord` without attaching.

```bash
lf restart -a claude        # current scope
lf restart LOO-12 -a codex  # Task LOO-12
```

Use `--on <harness[:model]>` for background switches. For example,
`lf restart --on claude -a codex` switches every open Claude Session in this
repository to Codex. Add `--all` to include other repositories.
The switch report (`MoveReport`) shows what happened to each Session.

```console
$ lf restart --on pi -a pi:anthropic/claude-sonnet-4-6
session_21fe…  Fix paging: Switched to Pi · anthropic/claude-sonnet-4-6, same process

$ lf restart --on claude -a claude:sonnet
session_4a90…  Auth retry: Restarted on Claude · sonnet, transcript kept
session_675c…  CI under five: Continues on Claude · sonnet after its turn
session_8c12…  Docs cleanup: Already on Claude · sonnet (skipped)
```

A model change keeps the native thread. On OpenCode and Pi, a process with a
live model socket accepts a new `provider/model` even mid-turn. Older processes,
Claude, Codex, and Antigravity restart to apply the model. Switching harnesses
also requires a restart and seeds the new thread from the conversation log
(requests, answers, and one line per tool call). The Session keeps its title,
Task, and history.

When a restart is needed, an idle Session restarts immediately and a busy
Session finishes its turn first. Interrupt the turn to switch sooner. A stopped
Session applies the choice on its next open or wake.

An explicit model recorded on a Session persists across resumes even when
repository or global config names a different default agent. When you open a
stopped Session with an explicit `-a` flag or environment override, that choice
clears a different queued switch. Future `lf resume`, `lf open`, Desktop,
and iPhone open on the new agent until you switch again. For bulk switches,
these rules apply to every matching Session. To keep the current
model, pass its harness name without a model. For the unified picker in Desktop
and iPhone, see
[Switch harness or model](surfaces.md#switch-harness-or-model).

One Session can own a sequence of provider threads over time, including across
harness switches and fresh `lf restart` threads. Each pair of provider and
thread ID has one owner. A bare thread ID shared by two providers is ambiguous.
Resuming an unregistered thread returns `no_conversation`.

## Steer and wake idle conversations

```bash
lf steer <session> "use the existing retry helper"   # one Session
lf --work billing steer "invoices before refunds"    # every Session on a Work area
lf session steers <session>                          # deliveries and what's holding up pending steers
lf session steers <session> --source <steer-id>      # complete JSON for one steer from the store
```

```console
$ lf steer LOO-12 "use the existing retry helper"
Saved 0199a2f1 · Task conversation "LOO-12 retry helper" is set to wake

$ lf steer session_b129… "hold the 0.3.0 tag until tests pass"
Saved 0199a304 · "0.3.0 release" is set to wake in its terminal

$ lf steer LOO-15 "check the empty-list case too"
Saved 0199a318 · Task conversation "LOO-15 empty lists" will read it when you submit your draft

$ lf session steers session_21fe…
1 pending (will read it when you submit your draft)
0199a318 pending

$ lf session steers session_21fe… --source 0199a318
{
  "id": "0199a318",
  "sequence": 42,
  "source": "8c7a3e21-…",
  "revision": "1",
  "author": {
    "kind": "named",
    "id": "alice"
  },
  "text": "check the empty-list case too"
}
```

`lf steer` names each reader by title, falling back to its Session ID when the
title is empty. A direct steer shows just that name. Task
receipts name the run first. A batch appears as `running implement batch`
when its skill is `implement`, or `running batch` when it has no skill.
[Task steer examples](work.md#steer-work-in-flight)

With three or more readers, the receipt groups ordinary Sessions by delivery
state when at least two can be grouped, for example `2 other Sessions: 1
received it, 1 set to wake`. The Run and Task conversation appear by name when they are readers.

Pass `--json` for the same text in `delivery.sentence` and each reader's ID
in `delivery.sessions[].session`. `lf session ls` shows IDs alongside
conversation titles. `lf session ls --headless` includes running workers.
Use the ID with `lf session steers` to see what's holding up pending steers.
Its JSON field `waiting` is `null` when none are pending. A steer stays
pending until delivery is recorded. Steer delivery reads directly from the
store without writing files into the checkout, so a Session whose checkout was
removed still receives steers without recreating its old directory. Hook
deliveries include a bounded excerpt and cite
`lf session steers <session> --source <steer-id>` for the full text.

- **Running Sessions** receive steers according to `delivery_mode`.
  `immediate` (the default) delivers after a tool call or on the next turn.
  `after_turn` waits for the Session to yield. Antigravity shows the steer
  inline in the conversation.
- **Preview, sender exclusion, and retraction.** Each steer targets one Session
  or one Work. A Task steer reaches every eligible Session on the Task
  except the sender. It never wakes the sender or appears in that Session's
  `lf session steers` list. The receipt omits the sender too. A running
  worker can still read the steer, and it stays available to the next Flow
  step until a worker reads it. Outside a Session, no sender is excluded.
  Explicit Session steers (`lf steer <session>`) reach the named Session
  even when it sent the steer itself.
  [Wave and repository steers](#wave-and-repository-direction-across-tasks-and-machines)
  reach descendant Tasks and follow them when they move.
  `steer.preview` runs the same resolver as outside-Session delivery on that
  Machine — for a Task running on another Machine, it asks that Machine
  directly, and an unreachable Machine is an error (`unavailable`), never an
  empty list. An unclaimed steer can be retracted atomically via
  `steer.retract`; once any eligible Session has claimed or received it,
  retraction is refused.
- **Idle work sessions** on Claude, Codex, OpenCode, Pi, and Antigravity wake
  for steers and conductor notices, whether or not a pane or viewer is open.
  A Task steer (`lf steer <task>`) wakes an idle Task conversation only while
  its Task is attended and manual. Otherwise it waits for the next turn or Run
  step. A direct `lf steer <session>` still wakes it.
  Task progress (Flow runs that settle, handed-back PR merge conflicts,
  position changes, and Task comments that are not direction) waits for the
  conversation's next prompt or tool call and never wakes a dormant Session.
  Pending updates can also arrive in a turn opened by a steer or notice.
- **Idle chats** wake while `lf server` is running for direct steers
  (`lf steer <session>`) and child Task notices. An attended manual Task's
  primary chat also wakes for `lf steer <task>`. A Wave or repository's live
  primary wakes for `lf --work <wave-or-repo> steer`. Other chats read that
  direction on the next turn. Passive updates wait for the next turn too.
- **Antigravity** uses [the shared CLI server](config.md#antigravity) for
  interactive launches when available. Once the conversation has an ID,
  steers appear in the open terminal and leave drafts, toggles and timers
  intact. A [cold, large thread](#long-conversations-start-a-fresh-thread-when-the-cache-is-cold)
  can still roll over after you submit your draft. To upgrade an existing
  terminal, quit `agy` and run `lf resume`. Attaching another viewer keeps the
  existing client.

  If the server becomes unreachable, steers stay queued and the Machine
  server retries periodically. The first `lf steer` receipt can precede the
  wake attempt. After a failed wake, `lf session steers`, Desktop, Mobile,
  and later receipts show the reason, such as `Antigravity server unavailable`.
  A successful wake or completed manual turn clears the failure.

  Standalone sessions and sessions without a conversation ID wake by
  restarting `agy` in the same terminal. Active timers delay a restart.
  A held terminal also waits for your next submit after any prompt edit,
  even if you backspace the whole draft. Esc, arrows and focus changes
  don't count. A direct chat loses any draft on restart. Both lose unsaved
  toggles such as `shift+tab` mode or a `/model` pick.
- **Reopened work sessions** (`lf resume <ID>`) run steers saved while
  they were closed as soon as the provider starts, before you type.
- **A Task's conversation** also hears about the
  [follow-ups filed from it](work.md#file-follow-ups-from-a-task) when one
  reaches a breakpoint, fails, merges or closes. A
  steer for a child stays with the child.
- **Flow steps** appear in open Task work sessions without entering model
  context or starting a turn. If recovery retries an interrupted run, Pi
  shows its ending before the retry, even across a server restart.

  ```
  LOO-1145 · build (lfp_3f…) · implement · pass 4 started
  LOO-1145 · build (lfp_3f…) · implement · pass 4 succeeded · 18m
  LOO-1145 · build (lfp_3f…) · loop-or-next · pass 4 started
  LOO-1145 · build (lfp_3f…) · loop-or-next · pass 4 unknown · 2m
  LOO-1145 · build (lfp_3f…) · unknown at loop-or-next · pass 4 · 20m
  LOO-1145 · build (lfp_9a…) · loop-or-next · pass 4 started
  ```

  Pi shows each line once, including earlier steps of a run you join midway.
  Open a conversation after a run ends and you skip that run. Claude shows
  only the newest line in its status bar, under your own `statusLine` if you
  have one. The previous ending stays there until the retry starts a step.
  Codex, OpenCode and Antigravity show steps only in Desktop and
  `lf run show <run-id>`. When a run settles, idle conversations stay idle
  and receive the update at the next prompt.
- **A Task's first open.** `lf run` prepares the conversation without starting
  its provider. Selecting a never-started or dormant Task opens **Chat** with
  its saved transcript or an empty composer. A board prepares a missing Session
  only when you visit the Task. To start the provider, send a Chat message,
  switch to **TUI**, or run `lf resume LOO-12` or `lf open LOO-12`.
  A conversation that has never run reads
  `not started; \`lf resume LOO-12\` opens it`. Its first prompt carries
  current Task context and takes directions and reviews ahead of updates.
  Checkpoint reviews addressed to the Task wait for its first open. An unattended
  child's checkpoint can go directly to its attended ancestor's Session.
- **Stopped interactive Sessions** start in a held terminal when steered by
  Session ID (including a Desktop Chat message). A Task steer (`lf steer <ID>`)
  restarts a stopped primary conversation only when the Task is attended
  (`lf attend`), `auto` is off, and no Run is live; otherwise it reaches each
  running Session on the Task and waits for the next Run step.
  Wave and repository steers wait for the next boundary. Several steers saved
  while the server is down arrive together when it returns. Attach with
  `lf resume <session>` to see the reply.
- **Ended headless Sessions** (finished Flow steps and batches) refuse direct
  steers (`lf steer <session>`) because no agent is reading them. When the Session
  belongs to a Task, the error points to `lf steer <task>` to reach the Task's
  next step. (Steers saved before a batch finished remain in its history with a
  receipt saying there is no reader.)

  ```console
  $ lf steer session_8a4c… "add a test for empty input"
  Session session_8a4c… has ended and reads no more steers; `lf steer LOO-12` reaches its Task's next step
  ```

Run one more turn on a stopped interactive Session in its saved workspace,
and print the reply in the calling terminal:

```bash
lf -b steer <session> "now add the migration test"
lf -b -a codex steer <session> "now add the migration test"  # switch harnesses for this turn
```

`lf -b steer` resumes the saved thread. Switching harnesses with `-a` starts
a new thread from the conversation log. In either case, if the provider
never saved history or the Claude or Codex transcript is missing, the new
thread gets the original request (if any) followed by your message.

On a running Session this saves the steer and returns immediately. Only a
worker’s own Flow can continue its finished step this way.

### Wave and repository direction across Tasks and Machines

Suppose the billing Wave contains two Tasks, invoices (LOO-12) and refunds
(LOO-13). Steer both, then move invoices before its next turn.

```bash
lf --work billing steer "invoices before refunds"
lf work move LOO-12 --to mini
```

The invoices Session reads the steer on `mini` at its next boundary. Refunds
can still read it on the original Machine. To check pending delivery, run
`lf --machine mini session steers <session-id>` with the invoices Session ID.

Each Task already under the Wave or repository gets its own copy. Running
Sessions can each read it. Later workers skip what an earlier worker on the
same Task read. Interactive conversations track their reads separately.

A move carries unread direction from the Task, every ancestor Wave and the
repository. Moved Task steers keep their sending Session so the sender still
receives no echo on the new Machine. A steer stays behind once any Session of
the moving Task reads it. For example, if the conversation read it, the next
worker on `mini` won’t receive it through the move. Retracted steers and
private Session steers (`lf steer <session>`) also stay behind.

- **Scope.** Wave and repository steers reach another Machine only when a
  descendant carries them there. Other descendants there can read them too.
  They wake the Wave or repository's live primary chat and never start
  stopped Sessions.
- **Retries.** Each Machine keeps its own steer IDs and receipts. The original
  source, revision and delivery mode survive the move. Retrying adds no copies,
  but a Task that returns home can still read the original there.
- **Incomplete plans.** If `mini` lacks a Wave or its link to the Task, `lf`
  warns and skips that Wave steer. The move continues. A Task added to
  `mini` after a steer arrived can miss it if another Task already read it.

Upgrade both Machines before moving pending steers. Older senders carry only
direct Task steers. If an older receiver rejects the move, upgrade it and
retry the same move.

## Name, bind, and Desktop reconnect

```bash
lf session rename <session> "Release notes"
lf session bind <session> --work LOO-12              # make it the Task's primary conversation
```

New Sessions take their title from the request, Skill, or Task (a name you set
is never overwritten by `--suggest`). For held Sessions, a rename updates
[local and remote tabs](workspaces.md#live-tab-titles) and the message you see
when you detach or exit.

`lf session bind` assigns an unbound interactive Session to a Work without
moving its directory; `lf resume` from an unowned worktree or `lf resume <TASK>`
from anywhere continues it there ([Adopt work already in progress](work.md#adopt-work-already-in-progress)).
Work binding is permanent (bind-once): once a Session is bound to a Work, it
cannot be rebound to a different Work.

Desktop’s primary window opens Sessions in **Chat**. Choose **TUI** or
press **⌘⇧G** to attach to a live interactive Session. In a repository window,
a Session restores its saved **Chat** or **TUI** mode when a Work pane returns;
a Session with no saved mode and no terminal ready to show opens in **Chat**.
Switching back to **Chat** detaches Desktop's terminal viewer while keeping your
draft intact so an idle provider can shut down on schedule
([Chat and TUI in a Session pane](surfaces.md#chat-and-tui-in-a-session-pane)).

An empty pane shows a spinner after a short delay. An open **TUI** or
**Shell** keeps its screen, selection, and focus through a connection loss or
terminal close. If `lf restart -a codex` replaces the Session terminal or it
ends while your Mac is asleep, you can still
[scroll, find, and copy](surfaces.md#copy-in-terminal-panes) on the last
screen before clicking **Reattach**.
The bar disappears when the terminal is live again.

| Message | What to do |
|---|---|
| **Reconnecting…** | Leave the pane open. Desktop catches up on buffered output automatically. |
| **This Session is running in another terminal.** | Click **Take over…** and confirm **Take over** to stop the other client (losing unsent text there) and attach here, or **Cancel** to leave it running. |
| **Terminal unavailable** | Click **Reattach** to open a fresh Session viewer, or choose **Chat** or **Open in…** in the pane header. |
| **Session unavailable** or **Shell unavailable** | Click **Retry connection** to try the same terminal again. |
| **Session terminal replaced; reattach by Session.** | Click **Reattach** to join the new terminal after a restart, agent switch, or handoff. |
| **Session terminal retired; resume when needed.** | Click **Reattach** to resume the Session after Task completion or unassignment. |
| **Session terminal ended while disconnected; reattach to continue.** or **Session terminal ended; reattach to continue.** | Click **Reattach** to join a replacement terminal or resume the Session. |
| **Session ended.** | The Session finished while connected. Copy what you need from the final screen, then switch to **Chat** or leave the pane. |
| **Shell ended** | **New shell** replaces only the ended tab, even after Task completion or unassignment. |
| **Terminal disconnected.** or **Connection status unavailable** | The process may still be running. Click **Reattach** to open a fresh viewer. If **Reattach** is missing in a Session, switch to **Chat** or use **Open in…**. |
| An error opening the Session | Fix the cause and click **Reattach** to try again. |

Retry and reattach leave running Flows and providers untouched and never replay
keystrokes. See [Keep reading through a reconnect](surfaces.md#keep-reading-through-a-reconnect)
for Chat and Companion panes.

Interactive Sessions keep provider auth or capacity refusals visible and never
auto-retry; resolve the login or switch harnesses with `-a` on `lf resume`.
See [Native authentication](subscriptions.md).

## Reference

- **Selectors.** `rename` and `bind` accept a Session ID or provider
  conversation ID; `resume` and `restart` accept unified `[TARGET]` (Work
  selector, Session ID, provider conversation ID, or `loopflow://` URL).
- **Preparing a terminal.** `lf resume <session> --prepare --json` prints the
  attach command (SSH for remote Machines) without launching a provider.
- **Headless sessions.** `lf resume` refuses headless Sessions and points you
  to `lf resume <ID>`. Read a headless Session's live transcript with
  `lf session transcript <session>` or open it in Chat on Desktop or iPhone
  ([Chat and TUI in a Session pane](surfaces.md#chat-and-tui-in-a-session-pane)).
- **History and transcripts.** `lf session ls --finished [--limit N] [--since D] [--work W]`
  pages newest-first finished Sessions. `lf session show <session>` prints a
  summary for live, dormant, finished, and copied Sessions, and supports
  `--final`, `--input`, `--context`, and `--instructions`.
  `lf session search "retry budget" --work platform/sync` searches
  conversations on that Work and its descendants.
  `lf session transcript <session>` reads bounded recent turns for local and
  collected Sessions (and streams live updates with `--subscribe --json`); see
  [Live bounded transcripts](telemetry.md#live-bounded-transcripts).

Every flag: [`lf session`](lf-reference.md#lf-session).

Next: [Ops](ops.md): pull requests, CI repair, stacked branches, releases,
and remote machines.
