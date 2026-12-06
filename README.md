# Loopflow

```bash
curl -fsSL https://loopflow.studio/install.sh | sh
lf init
npx skills add loopflowstudio/loopflow --skill loopflow -g   # teach your coding agent to use lf
```

Loopflow is **Notion meets Rex** for coding agents: a structured Work tree with
persistent briefs, memory, and settings paired with native terminals and
Flow-driven Runs. Open it in Loopflow Desktop on macOS, check in on your phone
from Ready and reflowed transcripts, stay in Rex/cmux/Herdr/tmux, or run bare
`lf` anywhere — even outside Git. It works with Claude Code, Codex, OpenCode,
Pi, and Antigravity on your existing subscriptions.

**Your agent can drive it.** The last install line teaches your own coding agent
to use `lf`, so you can just ask it: *"Split the auth cleanup into Tasks and run
them with lf."* [What the skill teaches](https://github.com/loopflowstudio/loopflow/blob/main/skills/loopflow/README.md).

Run Tasks in parallel, each in its own Workspace (worktree and branch). Nothing
is hosted: conversations stay on your machine, and only the plan, work memory,
and daily usage rollups travel through your own hub Machine over SSH. In a
Linear or Asana repository the hub is also the one Machine that talks to the
tracker.

**1. A Task is a conversation with a Flow behind it.**

```bash
lf work create "fix the flaky retry test" --run       # files it, admits its Flow, opens its conversation
lf -b run <ID>                                        # follow recommendations through checkpoints
lf session attach --work <ID>                         # pick up its conversation from any terminal
```

Each Task carries:

- **One conversation.** A persistent chat thread with your agent where everything
  about the Task goes: you talk in it, reviews happen in it, results come back to
  it. Open it in several terminals, Desktop, or Mobile at once; it outlives closed
  windows, `lf install` updates, crashes, and reboots.
- **A Flow and its Runs.** Steps like `design`, `implement`, `qa`, `ship-review`,
  and `deliver`, each running on its configured agent in the Task's Workspace.
  At a `- checkpoint`, the Run parks until you answer it (`lf machine ready` →
  `lf run answer`) or reply in the Task conversation.
- **Its own pull request, branch, and tracker issue,** kept together through
  stacked Tasks (`lf sync <parent-ID>`) and CI repair (`lf land`).
- **Its history and spend.** Every conversation, Run, step, and rollup cost
  (`lf work spend <ID>`, `lf config`).

```bash
lf steer <ID> "keep the retry budget at 3"   # redirects running work at its next turn or step
lf work show <ID>                            # where it stands and what it needs from you
lf machine ready                             # checkpoints waiting for your answer
lf land                                      # merge when CI passes; repair failures if not
```

**2. Write down how work runs — or let an agent draft a Flow for one Run.**
A Flow is a YAML list of Skills, commands, loops, and checkpoints in `.lf/flows/`
(or a scratch file for one ephemeral Run), and a Skill is a Markdown file. Each
step can name its own agent, and `agents: [claude, codex]` moves headless work
to the next one when a provider hits its usage limit.

```markdown
<!-- .lf/skills/audit.md -->
---
agent: codex
---
Audit auth changes on this branch. Fix missing validation and untested paths.
```

```yaml
# .lf/flows/ship-api.yaml
- design                # writes a proposed plan in .lf/scratch/plan.md
- checkpoint            # review the plan before implementation starts
- implement             # commits its work on the branch
- audit                 # runs on Codex per its frontmatter
- cmd: land             # syncs and merges when CI passes
```

```bash
lf design                                             # work on a design together in this terminal
lf run <ID> ship-api                                  # run a named Flow on a Task
lf run <ID> --flow .lf/scratch/custom-flow.yaml       # freeze an ephemeral Flow for one Run
lf run answer <step-id> --generation <n> continue     # answer a parked checkpoint
```

Built-in Flows (`feature`, `code`, `quick`, `research`, `optimize`) work out of
the box and are templates you can customize (`lf flow customize feature`).
Extend built-in or repository Skills with `extends: lf:<name>` or `extends: <name>`
instead of forking them.

**3. Organize Work into named areas and tune Skill→Agent routing.** Group
related Work under a durable brief and share settings and memory through its
descendants. Run bare `lf config` to inspect per-Skill spend and fallbacks and
adjust which agent handles each Skill.

```bash
lf work create --name infrastructure --description "Keep production reliable."
lf config set --work infrastructure agent claude:opus
lf config set --work infrastructure machine.tasks mini
lf work ls --work infrastructure
lf config                                             # interactive Skill→Agent routing & spend matrix
```

**Without a Task — or even without Git —** `lf` launches any agent or Skill
directly:

```bash
lf : "fix the flaky retry test"            # launch your default agent (works outside Git too)
lf -a codex : "fix the flaky retry test"   # run the same prompt on Codex
lf debug -c                                # paste an error from clipboard, find and fix the cause
lf session attach                          # return to this Workspace's conversation
```

Outside a Git repository, bare `lf`, `lf <skill>`, and `lf : <prompt>` skip the
server and SQLite store completely, write nothing to your working directory, and
give the agent compact instructions to `git init` and step into managed Work
whenever you want.

## What else it does

| You want to… | Command |
|---|---|
| Run Tasks in parallel, each in its own Workspace and branch | `lf work create "…" --run` |
| Place, list, or clean up managed Workspaces | `lf ws place spike` · `lf ws ls` · `lf ws prune` |
| Mix Claude Code, Codex, OpenCode, Pi, and Antigravity, or fail over on rate limits | `lf config set --global agents claude,codex` |
| Inspect Skill→Agent routing, spend, and fallback counts | `lf config` · `lf config explain agent` |
| Run an agent-authored ephemeral Flow from a scratch file | `lf run <ID> --flow .lf/scratch/flow.yaml` |
| Answer a parked checkpoint from the CLI | `lf machine ready` · `lf run answer <step-id> --generation <n> continue` |
| Stack a dependent Task on an open Task's branch | `lf sync <parent-ID>` |
| Adopt a dirty checkout or existing conversation as a Task | `lf work create --worktree . --title "…"` |
| Open a Task conversation here, or in a sibling tab | `lf open --work <ID>` |
| Merge when checks pass, repairing CI failures automatically | `lf land` |
| Check subtree spend for a Task or area | `lf work spend <ID>` |
| Run Tasks on your own machine over SSH | `lf --machine mini -b run <ID>` |
| Rent a machine from Daytona, Modal, RunPod, or AWS for one Task | `lf run <ID> --rent <template>` |
| Keep your Machines' plans the same through your own hub Machine, which also talks to Linear or Asana | `lf machine hub mini` |
| Record lessons on a repository, area, or Task and sync across Machines | `lf memory add "…"` |
| Draft release notes and run your repository's release workflow | `lf release-run 'ship <version>'` |
| Sign any Machine in to Codex, GitHub, or Linear, approved in your browser | `lf machine login codex mini` |

## Requirements

| Need | For |
|---|---|
| macOS or Linux | Bare `lf` chats and Skills (no Git repo required) |
| `git` | Managed Work, Workspaces, Flows, and Runs |
| [Claude Code](https://docs.anthropic.com/en/docs/claude-code), [Codex](https://github.com/openai/codex), [OpenCode](https://github.com/anomalyco/opencode), [Pi](https://github.com/earendil-works/pi) 1.3+, or [Antigravity](https://antigravity.google/docs/cli/reference), signed in | Running agents (uses your own subscriptions/keys) |
| [`gh`](https://cli.github.com), signed in | Pull requests (GitHub today) |
| [Linear](https://linear.app) or Asana | Optional; the hub Machine (`lf machine hub`) sends the plan to it and reads coworkers' edits back |

## What it touches

- `~/.local/bin/lf` and `~/.lf/`: the binary, global config, managed Workspaces
  (`~/.lf/workspaces/<repo>/<slot>`, configurable per Machine via `workspaces_dir`),
  and local SQLite stores (`loopflow.db` for active work, `history.db` for turns
  and history). Existing worktrees stay at their current paths.
- `.lf/scratch/` for Git-ignored working notes (carried across Machines, with opt-in remote backup); `.lf/` once
  you add custom Skills or Flows (`.lf/flows/`). Outside Git, bare `lf` creates
  nothing in your working directory.
- Your native provider logins. Nothing is hosted: conversations stay local, and
  only planning state, work memory, and daily usage rollups sync.

Uninstall by removing any Workspaces you no longer need with `lf ws prune` or
`git worktree remove` (clearing `~/.lf/workspaces/` deletes managed worktrees
and any uncommitted edits inside them), then `rm ~/.local/bin/lf && rm -rf ~/.lf`
and `git worktree prune` in your repositories.

## Docs

Start at the [Docs overview](docs/index.md), or read in order:
[Get started](docs/getting-started.md) → [Work](docs/work.md) →
[Sessions](docs/sessions.md) → [Ops](docs/ops.md) → [Surfaces](docs/surfaces.md) →
[Telemetry](docs/telemetry.md) → [Orchestration](docs/orchestration.md).
Reference: [Configuration](docs/config.md) · [The Agent API](docs/agent-api.md) ·
[Glossary](docs/glossary.md) · [`lf` reference](docs/lf-reference.md) ·
[Troubleshooting](docs/troubleshooting.md).

Questions or feedback: [Discord](https://discord.gg/j57B5vyXNJ).

Agents can read [llms.txt](https://loopflow.studio/llms.txt),
[llms-full.txt](https://loopflow.studio/llms-full.txt), or any page as raw
Markdown at its `.md` URL.

## Developing Loopflow

`AGENTS.md` is the style guide, `scripts/README.md` covers the test runner, and
[GitHub Releases](https://github.com/loopflowstudio/loopflow/releases) carries
the release history. To cut a Loopflow candidate from the newest dev build or
promote it to stable, see the [release guide](release/README.md).

```bash
uv run python scripts/install.py local       # build under local-bin/
LF_HOME="$(mktemp -d)" local-bin/lf work list --json
```

## License

[MIT](LICENSE)
