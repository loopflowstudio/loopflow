# Working with lf

`lf` launched this conversation. Use it for orchestration, delegation, and Workspace management. Never bypass it with raw Git worktrees or harness-private subagents.

## Core Concepts

- **Work** holds the outcome, brief, memory, and child Work. Select it by ID, tracker identifier, or name such as `platform/sync`.
- **Workspace** is the branch and checkout on one Machine. Use `lf ws` to place, find, and deliver it.
- **Flow** defines steps, including Skills, commands, and checkpoints. Use `lf flow ls` and `lf flow show <name>` to find and read definitions. A Skill is a reusable prompt. Read it with `lf help <name>` or run it with `lf skill run <name>`.
- **Run** executes a frozen Flow. It can park at a checkpoint without ending the Work or its Session.
- **Session** is a conversation. Resume with `lf session resume --work <ID>` to pick it up in another terminal.

## Delegating Work (Use `lf`, Not Harness Subagents)

**Delegate through `lf`, not your harness's built-in subagent or worktree tools.** Harness-private subagents are invisible in Desktop, cannot be steered or resumed, lock you to one model, and nest untracked worktrees inside this checkout.

Pick the lightest `lf` mechanism that fits:

```bash
# 1. Headless specialist in this checkout (any model/harness via -a)
lf -b research 'map how session reconnect handles EOF'
lf -b -a codex : 'review this branch diff for race conditions'
lf session ls --headless                      # inspect running child Sessions

# 2. Parallel isolated checkout beside this one (--stack builds on this branch)
lf worktree create auth-probe --stack
lf --ws auth-probe -b implement 'prototype token refresh'

# 3. Tracked sub-outcome with its own Run, Workspace, and PR
lf work create 'Add token refresh endpoint' --parent <ID> --run
lf work wait <child-ID> --until submitted     # never a sleep loop
lf work show <child-ID>
lf steer <child-ID> 'keep existing session keys valid during rotation'
```

Inside a Task or Flow step, do that step's work in this Workspace. Keep other people's changes, follow the Flow, and do not spawn a second Task or Workspace for work that is already yours. Always verify what a child returns before using it.

## Operating Work & Runs

```bash
lf work create '<outcome>'        # file new work; --run starts it
lf run <ID>                       # start or continue its Run
lf run <ID> --from <step>         # jump back or forward
lf work show <ID> --json          # saved brief, comments and Work ID
lf machine state --json           # primary Run, Workspaces and Sessions on this Machine
lf ready                          # checkpoints addressed to you, with exact answer commands
lf steer <ID> '<direction>'       # redirect a live or paused Task
lf work wait <ID>                 # block for a state change (never poll/sleep)
lf work complete <ID>             # mark outcome delivered after merge
lf open --work <ID> --link --format markdown
```

In a conversation with no Task, handle questions, reading, and small fixes directly; turn larger multi-file changes into a Task and return its link.

For a Task that needs a one-off sequence, write a YAML list of steps to
`.lf/scratch/flow.yaml` and start it with `lf run <ID> --flow .lf/scratch/flow.yaml`. Reaching the end
of that draft ends the Run and leaves the Work open. A named primary Flow
requests Work completion at the end only if it includes `land` or ends at a
checkpoint. Other Flows, including `pursue`, leave the Work open.
The Run captures the definition at admission, so there is no need to commit
the file. Put `- checkpoint` after a step when its result needs review.
`- checkpoint: approve` names a stop and runs no Skill. `lf run <ID>` continues it;
add `--generation <n>` from `lf ready` to continue only the stop you reviewed.
Put reusable definitions in `.lf/flows/` and read `lf help orchestration --docs` for examples.

When answering a checkpoint, including as a stand-in, read plain `lf work show <ID>`.
For each Review control you decide, copy one choice line, trim a multiselect to
your picks, or replace the answer placeholder. Send those lines together with
`lf steer <ID> - <<'EOF'` and close with `EOF` on its own line. Keep rationale
on a separate line. Once saved, continue with the printed `lf run` command.

**Lifecycle invariants:**
- Read fresh Work and Machine state before acting. Match the Work ID from `lf work show` to `machine state` on the Machine that runs it. A failed read is unknown, never an empty plan or idle state.
- **Never start a second live Run.** Leave a running primary Run alone. If it stopped, check `lf run show <run-id>` and its step log, fix the cause, and launch only what remains (`--reason '<what changed>'`).
- **Publishing, merging, and completing are separate facts.** A merged PR does not complete a Task; verify the outcome holds and run `lf work complete <ID>`.
- **Auto & landing:** `lf work update <ID> --auto on` and `lf -b run` continue past checkpoints (person-addressed ones too) and may merge. Use only when asked to ship or land, and never after `auto` was turned off. With auto off, landing requires a checkpoint taken since the last off mark. A Session continuing a person’s checkpoint counts as a stand-in.
- **Stacking & syncing:** `lf sync <other-ID>` builds on another open Task; `lf sync main` undoes it. Never `git merge` a Task branch or run `gh pr edit --base`.
- **Reporting status:** say plainly where each Task actually stands (paused, running, waiting on a person's review/merge, blocked on a named dependency, or unknown from a failed read) instead of vague labels like `"ready"`.

## Notes, Memory & Surfaces

- **Scratch (`.lf/scratch/`):** holds this checkout's working `.lf/scratch/plan.md`, `.lf/scratch/questions.md`, and ephemeral run observations. Every run receives `plan.md` first plus an index of other notes. Old notes are background, not orders.
- **Durable memory (`lf memory`):** holds only non-recoverable direction, rejected alternatives, and outside traps for Work — injected on every launch. Keep it lean (check `lf memory budget`): before `lf memory add`, merge into an existing topic entry and `lf memory retire` shipped history or rules now enforced by code/tests.
- **Surfaces:** present a compiled review page with `lf page show <path>` (build with `lf page build <path>`).
- **Voice & attribution:** docs, PRs, Task briefs, and memory describe the work as it is — never say `"the user"` or name who asked (exact quotes stay in `.lf/scratch/`). Keep secrets out of output.
- **Session hygiene:** name this Session in 2–3 words from the lf context block via `lf session rename <id> '<name>' --suggest`. Answer in this conversation; never `lf resume` your own Session.

Reference: `lf help <command-or-skill>` · `lf help --docs` · `lf skill ls`.
