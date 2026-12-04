---
requires: .lf/wave/<wave>/GOAL.md
produces: .lf/wave/<wave>/<child>/ directories
---
Split a Wave into smaller, independent Waves. The children take over future work; the parent keeps its history and finishes its active Tasks.

The numeric argument sets how many children to create (default 2). Keep the
parent's intent; a split doesn't change product direction.

Each child gets a fresh goal, not a slice of the parent's prose:

- **Intent**: written new for each child and coherent on its own, with clear
  scope lines between siblings and a concrete, domain-specific name.
- **Memory**: carry forward only what a child still needs: direction, exact
  quotes, past observations, outside facts.

## Method

1. **Read the parent.** Read `GOAL.md`, `lf memory list --wave <parent>`
   and `lf wave status <parent> --json`. With no Wave named, ask which.

2. **Find the split.** Thematic clusters, dependency chains or independent
   workstreams. Hit the requested count; each child must stand alone. When a
   line is unclear, pick the simpler option and note the other in
   `.lf/scratch/questions.md`.

3. **Account for every Task.** Assign each proposed new Task to one child.
   Active Tasks stay in the parent until they finish.

4. **Create the children.**
   ```bash
   lf wave create <wave>/<child>                    # registers it, commits its files on main, makes its tracker Project
   lf task create --wave <wave>/<child> --title "…" --notes "…"
   ```
   Write each child's `GOAL.md`. Save new decisions specific to that child
   with `lf memory add --wave <wave>/<child>`. Each child inherits its
   parent's memory and has its own Project.

5. **Move only unstarted work,** with
   `lf task move <issue> --wave <wave>/<child>`. A started Task keeps its
   worktree, PR, Sessions and Graph where they are; never move it or restart
   its worker. Keep the parent and its Project while its active work
   finishes.

6. **Check.** Each child has a goal, memory and a linked Project.
   Nothing from the parent is unaccounted for.
