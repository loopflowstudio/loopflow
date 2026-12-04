---
requires: .lf/wave/<wave>/GOAL.md
produces: .lf/wave/<wave>/<child>/ directories
---
Split a Wave into smaller, independent Waves. The children take over future work; the parent keeps its history and finishes its active Tasks.

The numeric argument sets how many children to create (default 2). Keep the parent's intent; a split doesn't change product direction.

1. **Read the parent:** `GOAL.md`, `lf memory list --wave <parent>`, and `lf wave status <parent> --json` (ask which Wave if omitted).
2. **Find the split:** clean thematic clusters or independent workstreams hitting the requested count. Each child gets a domain-specific name and a freshly written standalone `GOAL.md` with clear scope lines between siblings (not sliced parent prose). Note any ambiguous line in `.lf/scratch/questions.md`.
3. **Create the children:**
   ```bash
   lf wave create <wave>/<child>                    # registers, commits on main, makes tracker Project
   lf task create --wave <wave>/<child> --title "…" --notes "…"
   ```
   Each child inherits parent memory and gets its own Project; save child-specific decisions with `lf memory add --wave <wave>/<child>`.
4. **Move only unstarted work** via `lf task move <issue> --wave <wave>/<child>`. Active Tasks keep their worktree, PR, Sessions, and Graph in the parent until finished — never move or restart them.
5. **Check:** every child has a goal, memory, and linked Project, and nothing from the parent is unaccounted for.
