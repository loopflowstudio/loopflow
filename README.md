# Loopflow

```bash
curl -fsSL https://loopflow.studio/install.sh | sh
lf init
npx skills add loopflowstudio/loopflow --skill loopflow -g   # teach your coding agent to use lf
```

`lf` is how your agent orchestra conducts itself. It's a task system for coding
agents: you say what you want, and each Task gets its own conversation, its own
workflow and its own pull request. Organize Tasks into Waves to give each area of
work its own defaults. It works with Claude Code, Codex, OpenCode, Pi and Antigravity, on your
existing subscriptions, inside whatever terminal, multiplexer and tracker you
already use.

**Your agent can drive it.** The last install line teaches your own coding agent
to use `lf`, so you can just ask it: *"Split the auth cleanup into Tasks and run
them with lf."* [What the skill teaches](https://github.com/loopflowstudio/loopflow/blob/main/skills/loopflow/README.md).

Run Tasks in parallel, each in its own worktree and branch. Nothing is hosted:
conversations stay on your machine, and only the plan and work memory travel,
through your own hub Machine over SSH. In a Linear or Asana repository the hub
is also the one Machine that talks to the tracker.

**1. A Task is a conversation with a workflow behind it.**

```bash
lf work create "fix the flaky retry test" --run       # files it, starts its workflow, opens its conversation
lf -b work create "fix the flaky retry test" --run    # straight to a merged PR, no stops
lf resume --work <ID>                                 # pick up its conversation from any terminal
```

Each Task carries:

- **One conversation.** A persistent chat thread with your agent where everything
  about the Task goes: you talk in it, reviews happen in it, results come back to
  it. Open it in several terminals or Desktop at once; it outlives closed
  windows, `lf install` updates, crashes and reboots.
- **A workflow (Graph).** Steps like `design`, `implement`, `qa`, `ship-review`,
  and `deliver`, each running on its configured agent in the Task's worktree.
  At a breakpoint, the Task conversation shows the finished work and the
  proposed next step. Reply to choose a direction, or run `lf task run <ID>`
  to take the recommendation. Batch and Auto take it without stopping.
- **Its own pull request, branch and tracker issue,** kept together, through
  stacked Tasks (`lf sync <parent-ID>`) and CI repair (`lf land`).
- **Its history.** Every conversation, Graph run and step, and what each cost.

```bash
lf steer <ID> "keep the retry budget at 3"   # redirects running work at its next turn or step
lf work status <ID>                          # where it stands and what it needs from you
lf session usage --work <ID>                 # tokens and cost across every run
lf land                                      # merge when CI passes; repair failures if not
```

**2. Write down how work runs.** A Task's workflow is a Graph: a YAML list of
Skills, and a Skill is a Markdown file, both in your repository and reviewed like
code. Each step can name its own agent, and `agents: [claude, codex]` moves
headless work to the next one when a provider hits its usage limit.

```markdown
<!-- .lf/skills/audit.md -->
---
agent: codex
---
Audit auth changes on this branch. Fix missing validation and untested paths.
```

```yaml
# .lf/graphs/ship-api.yaml
- design                # writes a proposed plan in .lf/scratch/plan.md
- breakpoint            # review the plan before implementation starts
- implement             # commits its work on the branch
- audit                 # runs on Codex per its frontmatter
- cmd: land  # syncs and merges when CI passes
```

```bash
lf design                       # work on a design together in this terminal
lf graph ship-api               # review the finished plan at your terminal
lf task run <ID> ship-api       # review the finished plan in the Task conversation
lf -b task run <ID> ship-api    # carry the proposed plan straight into implementation
```

Built-in Graphs (`feature`, `code`, `quick`, `research`, `optimize`) work out of
the box and are templates you can customize (`lf graph customize feature`).
Extend built-in or repository Skills with `extends: lf:<name>` or `extends: <name>` instead of forking them.

**3. Organize Work into named areas.** Group related Work under a durable
brief and share settings and memory through its descendants.

```bash
lf work create --name infrastructure --description "Keep production reliable."
lf --work infrastructure config set graph code
lf --work infrastructure config set agent claude:opus
lf --work infrastructure config set machine.tasks mini
lf work list --work infrastructure
```

**Without a Task,** `lf` still launches any agent or Skill directly:

```bash
lf : "fix the flaky retry test"            # launch your default agent
lf -a codex : "fix the flaky retry test"   # run the same prompt on Codex
lf debug -c                                # paste an error from clipboard, find and fix the cause
lf resume                                  # return to this checkout's conversation
```

## What else it does

| You want to… | Command |
|---|---|
| Run Tasks in parallel, each in its own worktree and branch | `lf work create "…" --run` |
| Mix Claude Code, Codex, OpenCode, Pi, and Antigravity, or fail over on rate limits | `lf set --global agents claude,codex` |
| Stack a dependent Task on an open Task's branch | `lf sync <parent-ID>` |
| Adopt a dirty checkout or existing conversation as a Task | `lf work create --worktree . --title "…"` |
| Open a Task conversation here, or in a sibling tab | `lf open --work <ID>` |
| Merge when checks pass, repairing CI failures automatically | `lf land` |
| Track agent cost and context size by Task, Wave, or week | `lf session usage --weekly` |
| Run Tasks on your own machine over SSH | `lf --machine mini -b task run <ID>` |
| Rent a machine from Daytona, Modal, RunPod, or AWS for one Task | `lf work run <ID> --rent <template>` |
| Keep your Machines' plans the same through your own hub Machine, which also talks to Linear or Asana | `lf machine hub mini` |
| Record lessons on a repository, Wave, or Task and sync across Machines | `lf memory add "…"` |
| Draft release notes and run your repository's release workflow | `lf release-run 'ship <version>'` |
| Sign any Machine in to Codex, GitHub, or Linear, approved in your browser | `lf machine login codex mini` |

## Requirements

| Need | For |
|---|---|
| macOS or Linux, `git` | Everything |
| [Claude Code](https://docs.anthropic.com/en/docs/claude-code), [Codex](https://github.com/openai/codex), [OpenCode](https://github.com/anomalyco/opencode), [Pi](https://github.com/earendil-works/pi) 1.3+, or [Antigravity](https://antigravity.google/docs/cli/reference), signed in | Running agents (uses your own subscriptions/keys) |
| [`gh`](https://cli.github.com), signed in | Pull requests (GitHub today) |
| [Linear](https://linear.app) or Asana | Optional; the hub Machine (`lf machine hub`) sends the plan to it and reads coworkers' edits back |

## What it touches

- `~/.local/bin/lf` and `~/.lf/`: the binary, global config, managed worktrees
  (`~/.lf/workspaces/<repo>/<slot>`, configurable per Machine via `workspaces_dir`),
  and local SQLite stores (`loopflow.db` for active work, `history.db` for turns
  and history). Existing worktrees stay at their current paths.
- `.lf/scratch/` for Git-ignored working notes (carried across Machines, with opt-in remote backup); `.lf/` once
  you add custom Skills, Graphs, or Waves.
- Your native provider logins. Nothing is hosted: conversations stay local, and
  only planning state and work memory sync.

Uninstall by removing any worktrees you no longer need with `lf wt prune` or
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
