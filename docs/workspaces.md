# Open conversations and Workspaces

```bash
lf worktree create spike            # create a managed worktree under ~/.lf/workspaces/ (`lf wt create`)
lf worktree create --work ENG-123   # place a local checkout for existing Work
lf worktree ls --json               # inspect managed worktrees on this Machine
lf worktree path spike              # print the worktree's path (e.g. `cd "$(lf wt path spike)"`)
lf open ENG-123                     # attach the Task's conversation in this terminal
lf open ENG-123 --tab               # open it in a sibling tab
lf open ENG-123 --focus             # reveal an existing view
lf run ENG-123 --open               # admit or continue its Flow, then open its conversation
```

`lf worktree` (alias `lf wt`) manages local Git worktrees on this Machine
(`create`, `ls`, `path`, `rm`, `prune`). `lf ws` owns current-checkout delivery
(`commit`, `sync`, `publish`, `submit`, `land`), all five of which elide to top
level. Running `lf worktree` or `lf ws` outside a Git repository prints a
reminder to run `git init`, `cd <repo>`, or use bare `lf`. `lf worktree ls`
covers all live managed worktrees on this Machine. For a raw checkout, use
`git worktree list`.

`lf open [TARGET]` attaches to a conversation — accepting a Work selector, a
Session or provider conversation ID, or a `loopflow://` URL positionally
(defaulting to the current Workspace's ongoing conversation).
Opening creates a first conversation if none exists and continues ended
Sessions from saved history, without advancing a Flow or replaying prompts.

## Choose where it appears

| Mode | Result |
|---|---|
| `--here` | Attach in the current terminal (default for direct CLI calls, including inside Rex) |
| `--tab` | Attach in a sibling tab in the current host (default for agent tool calls) |
| `--focus` | Reveal an existing view on this Machine; creates nothing (reports **Not open** if none) |

Pass at most one mode. Agent tool calls never attach recursively inside their
own output. Multiple views of the same conversation can be open simultaneously
and every view can type; the view you used last sets terminal size and colors.
Desktop shows each conversation once and focuses its existing pane.

```bash
lf open ENG-123 --tab --host rex
lf open ENG-123 --tab --host tmux
```

`--host desktop|rex|cmux|herdr|tmux|terminal` selects the host explicitly (no
silent fallback on failure). Plain terminals support `--here`; when `--tab`
isn't supported by the host, `lf` prints the command to run in a terminal you
open yourself. `--server <endpoint>` targets a specific Rex Unix socket.

## Open a Task that runs on another Machine

```bash
lf open LOO-12 --tab                        # LOO-12 runs on mini; the tab opens here
lf open session_9f2 --work LOO-12 --tab     # one of LOO-12's Sessions, on mini
lf open session_4ab --machine code-1 --tab  # a Session that exists only on code-1
```

`lf open` always presents on the Machine you type it on. With `--tab`, Rex,
cmux, Herdr, and tmux open a local tab that attaches to the conversation through
this Machine's Loopflow server. (Use `lf --machine code-1 …` to run a command on
`code-1` itself rather than opening a view here.)

The Task names its Machine, so a Work target needs no `--machine`. A checkout
of the Task left on this Machine from before it moved is never opened in its
place. Use `lf open <session-id> --machine <machine>` for a Session with no
Task here, such as one started on a rental.

| What happens | You see |
|---|---|
| The Machine doesn't answer | The open fails naming the Machine, with `lf machine ls --check <name>` to check it; retry the same command |
| The Task has no Workspace yet | **Not started**; `lf run LOO-12` or `lf worktree create --work LOO-12` starts it |
| The Task moves while its tab is open | The tab stays on the Session it opened, on the old Machine, until that Session ends; `lf open LOO-12` again opens it where it is now |

## Open a workspace overview

```bash
lf open --host rex --scope all                      # one Rex session (`all`) with a tab per active repo
lf open --host rex --scope loopflow                 # one Rex session (`loopflow`): repo tab, top-level Waves, and wave-less started Tasks
lf open --host rex --scope loopflow/platform        # one Rex session (`loopflow/platform`): Wave tab plus its started Tasks
lf open --workspace                                 # same overview for this repo
lf open platform --workspace                        # same overview for a Wave in this repo
lf open --scope loopflow/platform --explain --json  # preview the tabs without opening anything
lf open --available                                 # open conversations ready for your next turn
lf work diff ENG-123 --base parent --difftool       # inspect one Task's changes in your diff tool
```

`--scope <all|repo|repo/wave>` opens a one-level-down overview from any
directory, and `--workspace` opens the same overview for the current repository
or a positional Wave target. Inside Rex, cmux, or Herdr, `--host` defaults to
that host; pass `--host rex|cmux|herdr` explicitly from another terminal.

| Scope | Container | Tabs opened |
|---|---|---|
| `all` | `all` | One tab per active registered repository on disk (missing directories appear in `unknown`) |
| `<repo>` | `<repo>` | The repository conversation, open top-level Waves, and started unfinished Tasks outside any Wave |
| `<repo>/<wave>` | `<repo>/<wave>` | The Wave conversation and its started unfinished Tasks (nested Waves use `<repo>/<parent>/<child>`) |

The first segment of `--scope` is always a repository folder name, whereas a
positional target with `--workspace` (`lf open platform/sync --workspace`) is
relative to the current repository. If two registered repositories share a
folder name, `--scope <repo>` fails and prints `lf --cwd <path> open --workspace`
for each.

Rex, cmux, and Herdr open a fresh named container (Rex session, cmux group, or
Herdr workspace) and leave existing sessions untouched. Overview tabs always
open on this Machine: a started Task owned by another Machine gets a local tab
attached through this Machine's server rather than opening a session on the
peer. Loopflow Desktop opens its backlog for a repository or Wave and rejects
`--scope all`; tmux and plain terminals have no workspace overview. Pass
`--no-focus` to keep your current tab selected.

`--scope` cannot be combined with a positional target, `--work`/`--task`/`--wave`,
`--session`, `--machine`, or another mode (`--here`, `--tab`, `--focus`,
`--workspace`, `--available`).

External hosts own their own layouts: add splits, shells, and editors with
your terminal's normal controls. Desktop remembers your per-Task pane layout on
each Mac independently.

## Live tab titles

```text
LOO-12 Add tab naming · Working · Implement        # Task with an active Run
LOO-12 Add tab naming · Available · Waiting · After-explore  # Task waiting at a breakpoint
LOO-12 Add tab naming · Stopped · Gate             # held, failed, or interrupted Run
loopflow/platform                                  # Wave conversation
loopflow · Available                               # repository conversation ready for input
Resume repair                                      # unbound chat Session
```

Interactive Sessions update their terminal title live as the Session title,
availability, or Run state changes. Task tabs pair the Task identifier and
short Session purpose with `Available` (when the conversation is ready for
input), the Work execution status (`Working`, `Waiting`, `Stopped` — matching
the Work list and Desktop; `Idle` is silent), and the current step or
breakpoint when one is known.

In Rex, cmux, and tmux, Loopflow updates the host's native tab or window label
alongside standard OSC sequences. Inside Rex, `lf` updates the tab's window
label over the local Unix socket without touching the enclosing Rex session
label, and tracks the block if it detaches or moves between sessions. Headless
runs (`lf -b` and Flow workers) never rename the caller's tab.

## Split in the right directory

Use your terminal's normal Split shortcut from an open Conversation tab (or
after `lf resume`): the new shell starts in that Task's worktree. From a shell
tab, splits follow that shell's current `cd` directory. After detaching with
`Ctrl+]`, splits return to the parent shell's directory.

## Failure and worktree cleanup

- **Attachment errors.** Success means the Session attached and its provider
  started. If not, the command fails with lf's own error, and the pane shows the
  same text and waits for Enter. Fix it and retry (for a lost reply where
  attachment may have succeeded, use `--focus` first):

  ```bash
  lf open ENG-123 --tab --host rex --json
  # {"receipts": [{"host": "rex", "status": "failed",
  #   "reason": "'claude' is not installed. Install it with `npm install -g @anthropic-ai/claude-code`, then open `claude` to sign in; retry the same command", ...}]}
  ```
- **Choosing a harness.** If multiple harnesses are installed with no default,
  pass `-a claude` or save `lf set --global default_agent claude`. Without `-a`,
  a pane continues on the harness the conversation last ran on;
  `lf -a codex open ENG-123` moves it
  ([switching agents](sessions.md#restart-on-a-fresh-thread-or-switch-agents-mid-conversation)).
- **Finding the harness.** A pane looks for the harness after the host's own
  `PATH` in `~/.local/bin`, `~/.opencode/bin`, `/opt/homebrew/bin`,
  `/opt/homebrew/sbin`, `/usr/local/bin`, `/usr/local/sbin` and `~/.cargo/bin`.
  It does not inherit your terminal's `PATH`, so a tool reachable only through
  shell startup files (nvm, mise, asdf or pyenv shims) is missing there unless
  it is also in one of those directories.
- **Running Sessions hold their worktree.** Stop the named Session or close
  its held terminal before removing the checkout. Even `--force` respects
  [running Sessions](troubleshooting.md#which-checkouts-stay).

  ```text
  $ lf worktree rm --force spike
  Session session_675c is running in this worktree; stop it before removing
  ```

- **Finished Task worktrees.** About 15 minutes after completion, Loopflow
  deletes the merged worktree and any uncommitted files once no running
  Session or held terminal uses it. Other processes do not delay retirement.
  [Abandoning Work](work.md#end-work) retires the Workspace immediately
  when checkout cleanup succeeds, even if no PR was opened.
  [Unassigning a Task](work.md#unassign-a-task) commits and pushes its branch
  first, then removes the local worktree and local branch while keeping the
  remote branch and any open PR intact.
  If a finished Task's checkout is already missing, the next retirement pass
  releases its Workspace even during the grace period.
  Task and conversation history always remain.

Next: [Surfaces](surfaces.md) · [Connect clients](server.md).
