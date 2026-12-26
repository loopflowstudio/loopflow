# Get Started

The first hour: install, one prompt, one Skill, one Task that comes back as a
pull request, and the conversation you pick back up to land it.

## Install

```bash
curl -fsSL https://loopflow.studio/install.sh | sh
lf init                          # checks your harnesses and logins, then suggests a first command
npx skills add loopflowstudio/loopflow --skill loopflow -g   # optional: teach your coding agent to drive lf
```

`lf` installs into `~/.local/bin` (override with `LF_INSTALL_DIR=/path`).
You need at least one signed-in coding agent: Claude Code, Codex, OpenCode, Pi
(1.3+), or Antigravity. Bare `lf`, `lf <skill>`, and `lf : <prompt>` work in any
directory — no Git repository required. Managed Work, Workspaces, Flows, and
Runs need `git`, and pull requests need `gh` signed in.

Prefer Cargo? `cargo install --git https://github.com/loopflowstudio/loopflow --bin lf`.
On macOS, [`Loopflow.dmg`](https://github.com/loopflowstudio/loopflow/releases/latest/download/Loopflow.dmg)
bundles `lf` and its local server with Loopflow Desktop.

## 1. Launch an agent

```bash
lf : "fix the typo in README"            # uses your default agent
lf -a codex : "fix the typo in README"   # run the same prompt on Codex
```

If you run `lf` on `main`, it first moves your local commits and uncommitted
files into a managed Workspace under `~/.lf/workspaces/` so the conversation
cannot dirty `main`. Bare `lf` opens a general-purpose conversation with no
initial prompt.

Outside a Git repository, `lf`, `lf <skill>`, and `lf : <prompt>` launch your
harness directly without starting a Machine server or opening Loopflow's SQLite
stores. They create no `.lf/` files in your working directory. The agent
receives instructions to run `git init`, make an initial commit, and step into
managed Work when ready. These chats do not appear in Desktop, Mobile, or
`lf session ls`, cannot be reattached later, and their spend does not enter
usage rollups or `lf config`. `lf work ls` also works outside Git, printing your saved `My Work` tree.
Running `lf ws`, `lf worktree`, or repo-scoped `lf work` commands outside Git prints a short
reminder to run `git init`, `cd` into a repository, or use bare `lf`.

If you have more than one harness installed, save a default or an automatic
failover order, or run bare `lf config` to inspect per-Skill spend and edit
routing interactively:

```bash
lf config set --global agents claude,codex   # start on Claude; move to Codex on usage limits
lf config                                    # interactive Skill→Agent routing & spend matrix
```

## 2. Run a Skill

Copy an error message to your clipboard and run one command:

```bash
lf debug -c                     # pastes your clipboard, finds the cause, and fixes it
lf --explain debug -c           # preview resolved Work, checkout, and agent without launching
```

Loopflow assembles the operating contract, your working notes, and any extra
context you request:

```bash
lf qa --docs 'docs/*.md'        # include files, globs, or directories
```

Try it on the demo repository:

```bash
git clone https://github.com/loopflowstudio/loopflow-demos
cd loopflow-demos/calculator
python -m pytest test_calc.py   # see the bug; copy the error
lf debug -c                     # fix it
```

`debug`, `design`, `implement`, `qa`, and more are built in. Your own
Skill is a plain Markdown file in `.lf/skills/`:

```markdown
<!-- .lf/skills/audit.md -->
Check this branch for security issues.
Focus on input validation and auth boundaries.
```

```bash
lf audit                        # run it by name
lf audit: focus on the login form
```

## 3. Hand off a Task

A Task gets its own managed Workspace (Git worktree and branch), persistent
conversation, Flow, and pull request. Start one and keep working on something
else:

```bash
lf work create --title "add a divide-by-zero error"       # prints the Task ID
lf run <ID> code                                          # places Workspace, runs Flow, parks at checkpoint for review
lf steer <ID> "raise ValueError, not ZeroDivisionError"   # redirects the run before its next step
```

`code` is a built-in Flow: it plans, implements in reviewable commits, runs
`qa`, publishes the PR, parks at a `- checkpoint` for your review, then delivers
and merges the PR. A Task remembers its Flow, so later `lf run <ID>` calls
continue from where it stopped. You can also run a one-off agent-authored Flow
from a scratch file:

```bash
lf run <ID> --flow .lf/scratch/custom-flow.yaml
```

- Run `lf -b run <ID>` to follow recommendations through checkpoints for this Run.
- Check progress anytime:

```bash
lf work show <ID>                # saved brief and live execution on this Machine
lf ready                         # checkpoints waiting for your answer
lf session ls                    # live conversations, OS-confirmed
```

## 4. Pick up the conversation or answer the checkpoint

At the checkpoint after `ship-review`, your Task conversation has the review
ready, even if you closed its window while the build ran. Open
`.lf/scratch/ship-review.html` from the conversation to see what ships, how to
try it, and what the worker recommends doing about anything left out.

```bash
lf page show .lf/scratch/ship-review.html                  # show in your browser; highlight, choose, and press ⌘↩ to steer
lf resume <ID>                                             # open the conversation from any terminal, on whichever harness it ran
lf run <ID>                                                # continue past a checkpoint listed by `lf ready`
```

Highlight text and pick choices on the page, then press `⌘↩` to reply.
Reply “Cover zero divided by zero before merging” to send the build
through another pass with that direction. If the review recommends delivery
and you agree, answer the checkpoint or run `lf run <ID>` to continue to
delivery.

## 5. Land it

```bash
lf work update <ID> --auto on    # allow checkpoints and merge to proceed automatically
lf run <ID>                      # continue the Flow through delivery (add -b to wait until merge)
lf work update <ID> --auto off   # require taking the next checkpoint before merge; disarm auto-merge
```

`lf work update <ID> --auto on` records auto approval on the Work; `lf run <ID>`
then continues the Flow through the remaining checkpoints, runs `reflect` (folds
your feedback into skill improvements), and runs `lf land` (syncs, pushes, and
repairs failing CI until the PR merges). `lf run` returns once the Run starts
(`-b` waits until merge). Setting `--auto off` stops at the next checkpoint for
you to review and disarms any auto-merge Loopflow armed on GitHub: once you take
a checkpoint yourself (`lf run <ID>`, Desktop, or Mobile), the Run proceeds to
`land` while `auto` stays off. If no checkpoint is taken after `--auto off` (for
example, in a checkpoint-free Flow like `quick`, after a stood-in checkpoint, or
when you hold a PR after reviewing), the Run waits before `land` until you turn
Auto on or jump back with `lf run <ID> --from <checkpoint>` and take it
yourself. The Task completes when its PR merges, and `lf worktree prune` cleans
up finished Workspaces later.

The same delivery verbs work on any branch outside a Task:

```bash
lf publish                       # push and create or update a ready PR
lf submit                        # sync and publish the exact head for a person to merge
lf land                          # sync, arm auto-merge, and repair CI until merged
lf land --no-wait                # arm auto-merge without starting a watcher
```

## Keep Loopflow updated

```bash
lf install                       # update on the recorded stream (stable by default)
lf install --preview             # follow candidates and finals
lf install --dev                 # follow green main builds (needs gh auth)
lf install --stable              # follow stable again
lf install --version 0.17.0      # install an exact release or candidate without changing stream
lf install --revision 0c85961b13 # install an exact green main build (needs gh auth)
lf schedule weekly               # change auto-update cadence (daily by default; also hourly, 5min)
lf doctor                        # check installation, store, and process health
```

```console
$ lf install --stable
stable v0.16.0 is not newer than the installed 0.17.0; keeping it
stream: stable (recorded in ~/.lf/config.yaml)
```

`--stable`, `--preview`, and `--dev` record your choice even when Loopflow
keeps the installed build. Plain `lf install` and scheduled updates follow it.

For a one-time install, use `--version` with a release tag such as `v0.17.0-rc.1`
or `--revision` with 7–40 hex digits of a `main` commit whose CI packages are
still available. These flags leave the stream unchanged. To
[update a remote Machine](ops.md#keep-remote-machines-on-the-same-build)
to this build, run `lf machine update <name>`.

`lf install` also keeps the local client server (used by Loopflow Desktop and
held Task conversations) in sync without interrupting running agents. Check it
with `lf server status`, or see [Connect clients](server.md).

Pass `--cli-only` to `install.sh` or set `LF_INSTALL_CLI_ONLY=1` to skip
first-time Desktop setup. An existing Loopflow.app updates with the CLI.

## Common flags

| Flag | What it does |
|---|---|
| `--work SELECTOR` | Select Work by name, path, ID, or tracker identifier |
| `--ws NAME` | Run in a managed Git worktree by name |
| `-c, --clipboard` | Append clipboard contents to the prompt |
| `--docs PATH,…` | Include files, globs, or directories |
| `-a HARNESS[:MODEL]` | Run on `claude`, `codex`, `opencode`, `pi`, or `agy` (Antigravity) |
| `-i` / `-b` | Interactive / headless (waits until finished) |
| `--machine MACHINE` | Run the command on a saved Machine |
| `--explain` | Preview resolved Machine, Work, checkout, and Session without launching |
| `--json` | Emit structured JSON matching the plain output |

Next: [Work](work.md): parallel Tasks, steering, stacked PRs, team trackers,
and Waves.
