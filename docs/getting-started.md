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
You need `git`, a Git repository, and at least one signed-in coding agent:
Claude Code, Codex, OpenCode, Pi (1.3+), or Antigravity. Pull requests also need `gh` signed
in.

Prefer Cargo? `cargo install --git https://github.com/loopflowstudio/loopflow --bin lf`.
On macOS, [`Loopflow.dmg`](https://github.com/loopflowstudio/loopflow/releases/latest/download/Loopflow.dmg)
bundles `lf` and its local server with Loopflow Desktop.

## 1. Launch an agent

```bash
lf : "fix the typo in README"            # uses your default agent
lf -a codex : "fix the typo in README"   # run the same prompt on Codex
```

If you run `lf` on `main`, it first moves your local commits and uncommitted
files into a managed worktree under `~/.lf/workspaces/` so the conversation
cannot dirty `main`. Bare `lf`
opens a general-purpose conversation with no initial prompt.

If you have more than one harness installed, save a default or an automatic
failover order:

```bash
lf set --global agents claude,codex      # start on Claude; move to Codex on usage limits
```

## 2. Run a Skill

Copy an error message to your clipboard and run one command:

```bash
lf debug -c                     # pastes your clipboard, finds the cause, and fixes it
lf --context debug -c           # preview what the agent would receive without launching
```

Loopflow assembles the operating contract, your working notes, and any extra
context you request:

```bash
lf qa --docs 'docs/*.md'        # include files, globs, or directories
lf qa --diff files              # include paths of files changed on this branch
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

A Task gets its own Git worktree, branch, persistent conversation, workflow,
and pull request. Start one and keep working on something else:

```bash
lf work create --title "add a divide-by-zero error"       # prints the Task ID
lf work run <ID> code                                     # creates worktree, builds, publishes PR, then pauses for review
lf steer <ID> "raise ValueError, not ZeroDivisionError"   # redirects the run before its next step
```

`code` is a built-in Graph: it plans, implements in reviewable commits, runs
`qa`, publishes the PR, pauses for your review, then delivers and merges the
PR. A Task remembers its Graph, so later `lf work run <ID>` calls continue from
where it stopped.

- Set `graph: code` in `.lf/config.yaml` to make it the repo default.
- Run `lf -b work run <ID>` to run straight through interactive stops headless.
- Set `lf --work <area> config set auto on` to take Work in that area from
  request to merged PR autonomously; `lf work auto off <ID>`
  takes one back.

Check progress anytime:

```bash
lf work status <ID>              # current step, PR status, and what it needs
lf session list                  # live conversations, OS-confirmed
```

## 4. Pick up the conversation

When the PR is ready, the Task pauses at `ship-review` in its own conversation.
It builds one comprehension page (`.lf/scratch/ship-review.html`) covering what was
built, how it works on real diffs, the key data structures and APIs, the
trade-offs going forward, and findings to fix here, file as a Task, or drop.

```bash
lf page open .lf/scratch/ship-review.html   # open in your browser or Desktop Files; highlight, choose, and press ⌘↩ to steer
lf resume --work <ID>                   # open the conversation from any terminal, on whichever harness it ran
```

Highlight text on the page to leave notes, pick choices on findings, and press
`⌘↩` to steer the Task directly—or talk in the conversation. Close the terminal
and come back next week: the conversation persists across window closes,
`lf install` updates, crashes, and reboots.

## 5. Land it

```bash
lf work auto on <ID>             # runs remaining steps, then merges; repairs failing CI until it lands
lf work auto off <ID>            # wait at the next interactive step and disarm auto-merge
```

`lf work auto on` turns auto on and runs the Task: an agent stands in at each
remaining interactive step, then `deliver` runs `reflect` (folds your feedback
into skill improvements) and `lf land` (syncs, arms exact-head auto-merge, and
repairs failing CI until the PR merges). It returns once the run starts, like
`lf work run` (`-b` waits until merge). The Task completes when its PR merges,
and `lf wt prune` cleans up finished worktrees later.

The same delivery verbs work on any branch outside a Task:

```bash
lf publish                       # push and create or update a ready PR
lf submit                        # sync and publish the exact head for a person to merge
lf land                          # sync, arm auto-merge, and repair CI until merged
lf land --no-wait                # arm auto-merge and return; nothing watches
```

## Keep Loopflow updated

```bash
lf install                       # update on the recorded stream (stable by default)
lf install --preview             # follow candidates and finals
lf install --dev                 # follow green main builds (needs gh auth)
lf install --stable              # follow stable again
lf schedule weekly               # change auto-update cadence (daily by default; also hourly, 5min)
lf doctor                        # check installation, store, and process health
```

```console
$ lf install --stable
stable v0.16.0 is not newer than the installed 0.17.0; keeping it
stream: stable (recorded in ~/.lf/config.yaml)
```

The stream flag records your choice even when Loopflow keeps the installed
build. `lf install` without a flag follows that choice.

`lf install` also keeps the local client server (used by Loopflow Desktop and
held Task conversations) in sync without interrupting running agents. Check it
with `lf server status`, or see [Connect clients](server.md).

Pass `--cli-only` to `install.sh` or set `LF_INSTALL_CLI_ONLY=1` to skip
first-time Desktop setup. An existing Loopflow.app updates with the CLI.

## Common flags

| Flag | What it does |
|---|---|
| `-c` | Append clipboard contents to the prompt |
| `--docs PATH,…` | Include files, globs, or directories |
| `--diff files` / `--diff patch` | Reference changed file paths / raw diff |
| `--context` | Preview assembled input without launching |
| `-a HARNESS[:MODEL]` | Run on `claude`, `codex`, `opencode`, `pi`, or `agy` (Antigravity) |
| `-i` / `-b` | Interactive / headless (waits until finished) |

Next: [Work](work.md): parallel Tasks, steering, stacked PRs, team trackers,
and Waves.
