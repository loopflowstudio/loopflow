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
| The Machine doesn't answer | The open fails naming the Machine, with `ssh <route> lf server status` to check it; retry the same command |
| The Task has no Workspace yet | **Not started**; `lf run LOO-12` or `lf worktree create --work LOO-12` starts it |
| The Task moves while its tab is open | The tab stays on the Session it opened, on the old Machine, until that Session ends; `lf open LOO-12` again opens it where it is now |

## Open a workspace overview

```bash
lf open product --workspace               # open every started, unfinished Task in `product`
lf open --workspace                       # open every started, unfinished Task in this repo
lf open --available                       # open conversations ready for your next turn
lf work diff ENG-123 --base parent --difftool  # inspect one Task's changes in your diff tool
```

`--workspace` opens an overview of started, unfinished Tasks: Desktop opens its
backlog, while Rex, Herdr, and cmux open native Task tabs (one per Task
conversation, in a new Rex session, Herdr workspace, or cmux group). Pass
`--no-focus` to keep your current tab selected.

External hosts own their own layouts: add splits, shells, and editors with
your terminal's normal controls. Desktop remembers your per-Task pane layout on
each Mac independently.

## Search and read a Task's checkout

Every checkout read runs on the Machine that owns the Task, so local and remote
Tasks answer the same commands:

```bash
lf work find ENG-123 TaskFile                    # fuzzy-find paths across tracked, untracked, and scratch files
lf work grep ENG-123 ReviewSelection             # literal content search (--whole-word for identifier references)
lf work symbols ENG-123 reconcile                # find declarations across the checkout (--path narrows to one file)
lf work file ENG-123 README.md --at parent       # read a file as it was before the Task
```

```text
$ lf work grep ENG-123 ReviewSelection
swift/LoopflowMac/ReviewDiff.swift:14:struct ReviewSelection: Equatable {
swift/LoopflowMac/Views/ReviewStreamView.swift:82:    var selection: ReviewSelection?

$ lf work symbols ENG-123 reconcile
swift/LoopflowMac/TaskFileDocument.swift:318:func reconcile (TaskFileDocument)
```

- `lf work find <ID> [query]` returns tracked, nonignored untracked, and
  paths in the scratch directory (up to 100 ranked matches for a query, or the full inventory
  when no query is given and the checkout fits within 2,000 paths). Add `--json`
  for `scratch` paths, `latest_scratch_page`, and `truncated`. Use `--limit N`
  to set how many paths a reply contains. A query searches the full inventory
  even when the initial list was truncated.
- `lf work grep <ID> <query>` searches the same inventory (literal by default;
  pass `--whole-word` for whole-word references), capping at 100 hits and
  skipping files over 1 MB. `--json` includes 1-based line numbers, UTF-8 byte
  spans, excerpts, and `truncated`. Each occurrence has its own hit.
  `start` is inclusive and `end` is exclusive, measured from the start of the
  line in the file’s reported `revision`. `excerpt_start` gives the byte offset
  of the excerpt’s first character on that line.
- `lf work symbols <ID> <name> [--path <path>]` finds declarations (functions,
  types, methods, and Markdown headings) with their enclosing container, path,
  and 1-based line number. JSON returns up to 100 exact-name matches in `hits`.
  Check `truncated` before treating a single result as unique.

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
- **Finished Task worktrees.** Keeping a Conversation pane open preserves a
  completed Task's worktree. Once the Task is done and no Conversation pane is
  open, Loopflow deletes the merged worktree (and any uncommitted files in it)
  after ~15 minutes.
  When `lf work abandon` removes a checkout, its Workspace retires immediately.
  If a finished Task's checkout is already missing, the next retirement pass
  releases its Workspace even during the grace period.
  Task and conversation history always remain.

Next: [Surfaces](surfaces.md) · [Connect clients](server.md).
