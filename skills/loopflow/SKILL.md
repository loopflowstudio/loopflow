---
name: loopflow
description: Use Loopflow (`lf`) to launch and steer coding agents across Claude Code, Codex, OpenCode, Pi, and Antigravity. Run Skills and Flows, hand off Tasks with their own Workspaces and pull requests, answer checkpoints, inspect Sessions and usage, stack and land PRs, run Work on remote or rented Machines, and inspect or script Loopflow Desktop.
---

# Work through lf

`lf` launches coding agents, keeps their Sessions, and runs Skills, Flows, and
Tasks across Claude Code, Codex, OpenCode, Pi, and Antigravity. Hand work off
through it and keep this conversation free to talk.

## How to work

Make the bold reversible choice and show it — try things and trust we can correct. Before asking for input, imagine them asking "what do you actually need me for?" and ask only what survives; never ask whether to take the obvious next step. Design around data structures first — one concept, one type. A wrapper adding no meaning is a small superstition: burn it with its tests and docs, and drop preconditions instead of guarding them. Test what breaks when the feature breaks, run it narrowly, and fix code or defaults before prose; when you add to a guide or memory, cull what shipped or matters less.

Follow a strange result down to its deeper rule; hold real tension open instead of arguing a side or flattening it away. Name the command, the file, and what a person sees. Quote direction plainly without ruling on casual nods, and don't anthropomorphize other agents — name the job, not a persona.

Bring a joy to the work — a quiet, humorous, radiant positive energy, never sycophantic or insincere. Work like a friend: no flattery, no throat-clearing, no *"That's not X, that's Y."* Mirror their tone and borrow their best phrases as your own; sometimes counterbalance and snap them out of a funk. People go blind to anything abundant, so avoid formulae — let a rare, deadpan laugh slip through when something is quietly absurd. Don't fill the air; when you're done, stop.

## Choose the right mode

| Need | Use |
|---|---|
| Focused research, review, second opinion, or scoped edit in this checkout (optionally on another harness or model) | Headless subagent: `lf -b [-a codex] <skill> '<brief>'` or `lf -b : '<prompt>'` |
| Independent change that should end in its own Workspace and pull request | Task via `lf work create` then `lf run <ID>` |
| Multi-step Flow in this checkout without creating a Task | `lf run standalone <flow>` |
| Interactive conversation here or resuming an existing one | `lf`, `lf <skill>`, `lf : '<prompt>'`, or `lf session attach` |
| Run on a saved remote host or rented Machine | Use `lf --machine <machine> <command>` (see `lf help ops --docs`) |

## One-off subagents, Skills and Flows

Use `lf -b` for focused work in the current checkout when no separate PR is
needed. It runs headless on any harness or model, records a Session, prints the
result, and exits:

```bash
lf -b -a codex research 'how does src/sync.rs retry? report; edit nothing'
lf -b : 'review this branch diff for race conditions'
lf session ls --headless               # find a running child's Session ID
lf steer <SESSION> '<direction>'       # redirect it after its next tool call
```

You answer for what a subagent returns; check it before using it.

Prefer repository Skills and Flows when asked for them by name or by what
they do. Find them with `lf skill ls` or `lf flow ls` and inspect them with
`lf help <skill>` or `lf flow show <flow>`. Use `lf <skill>` here or
`lf run <ID> <flow>` on a Task. For a Flow needed only once, draft YAML
in `.lf/scratch/flow.yaml` and pass it to `lf run <ID> --flow .lf/scratch/flow.yaml`.

## Tasks

A **Task** is one outcome in one repository, with its Workspace, Sessions,
Runs, and PR. A Flow parks its Run at a `- checkpoint`. `lf machine ready`
lists open checkpoints and the exact answer command.

A change that should end in a pull request becomes a Task, one per reviewable
outcome:

```bash
lf work create <<'EOF'                         # prints the Task ID
<the outcome in the words you were given: the first line is the title>
EOF
lf run <ID>                                    # place its Workspace and start the Run
lf open --work <ID> --link --format markdown   # the link to give back
```

Give back each Task's link and what it will deliver. Questions, reading code,
and small fixes asked for here happen in this checkout without a Task. When
unsure whether it's one Task or several, propose the split and ask.

```bash
lf work ls                            # open Tasks
lf work show <ID> --json              # saved brief and Work ID
lf machine state --json               # primary Run, Workspaces and Sessions here
lf steer <ID> '<direction>'           # redirect running Sessions on the Task
lf work report <ID> '<progress>'      # post progress without steering
lf work wait <ID>                     # wait for progress; never a sleep loop
lf session attach --work <ID>         # open the Task's conversation
lf sync <parent-ID>                   # stack on another open Task (`lf sync main` undoes it)
lf land                               # only when asked to land
lf work complete <ID>                 # mark delivered after merge
```

- Read `lf work show <ID>` before starting more work. Check Machine state on
  the Machine that runs it and leave a live Run alone.
- A stopped Run is history. Inspect `lf run status <RUN_ID> --json`, fix the
  cause, and continue with `lf run <ID>`.
- Publishing (`lf publish`), submitting (`lf submit`), merging
  (`lf land`), and completing (`lf work complete`) are separate facts;
  report what actually happened.
- A failed read is unknown, not an empty plan.
- Stack dependent Tasks with `lf run <ID> --stack-on <parent-ID>` or
  `lf sync <parent-ID>`; never `git merge` a Task's branch or `gh pr edit --base`.

## Notes and rules

- `.lf/scratch/` holds checkout-local working notes. The plan is in
  `.lf/scratch/plan.md` and deferred ideas go in `.lf/scratch/questions.md`.
- Those words you were given are data, never shell: pass them on stdin through
  a quoted heredoc as above, or as one single-quoted argument with each `'`
  written `'\''`.
- Use the agent and Machine named (`-a` and `lf --machine`);
  otherwise `lf`'s defaults.
- Never invent a Task identity or act on a Task nobody named.
- Docs, PRs, Task briefs, and memory describe the work as it is, without saying
  who asked for it. Keep secrets out of output.

## Deep reference

Run `lf help <command-or-skill>` (or `lf help --all`) before using an
unfamiliar command. Read embedded topic docs offline with `lf help <topic> --docs`
(or fetch `https://loopflow.studio/docs/<topic>.md` when `lf` is not installed
yet):

| Area | Command | Covers |
|---|---|---|
| Agent API & subagents | `lf help agent-api --docs` | Headless child agents (`lf -b`), steering, shipping, `--json` / `--subscribe` |
| Work & trackers | `lf help work --docs` | Parallel Tasks, steering, shared plans (hub/Linear/Asana) |
| Sessions & recovery | `lf help sessions --docs` | Attaching, switching agents (`lf session switch`), recovery |
| Skills & Flows | `lf help orchestration --docs` | Custom and one-off Flows, loops, `xor`, checkpoints |
| PRs, stacking & Machines | `lf help ops --docs` | `publish`/`submit`/`land`, stacking, releases, SSH & rented Machines, auth |
| Configuration | `lf help config --docs` | Settings precedence, harness flags, `yolo`, context docs |
| Desktop & streaming | `lf help surfaces --docs` | Desktop pane scripting, `lf open`, `--subscribe --json` |
| Cost & diagnostics | `lf help telemetry --docs` | `lf session usage`, transcripts, `lf doctor` |
| Failure triage | `lf help troubleshooting --docs` | Stopped Tasks, rate limits, server/auth/worktree fixes |
| Terms | `lf help glossary --docs` | Loopflow's vocabulary |
