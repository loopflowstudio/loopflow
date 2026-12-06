---
requires: a design or findings that may warrant implementation
produces: an execution decision and any Tasks launched
action_style: procedural
---
Turn the design into an execution decision: what gets built here, what becomes its own Task, and what waits.

Continue the caller's mode. With no Task attached and nobody asking for managed work, keep implementation in this checkout, keep follow-ups in the design, and report the decision — a Graph including this skill is no reason to look up an area or file work.

## Decide & launch

- **Only build what's worth building.** Reuse existing Tasks for the same outcome, never launch a competing Graph into active work, and check open PRs touching the same files (`gh pr list --json number,title,headRefName,files`) so briefs name any overlap.
- **Keep the core here:** the ambitious single-threaded slice that settles interfaces and ships real behavior in this PR (no scaffolding).
- **Spin off independent outcomes** that ship on their own:
  ```bash
  lf work create "<desired experience>" --parent <area> --description - <<'BRIEF'
  <short problem brief; design reference>
  BRIEF
  lf work run <issue>
  ```
  Add `--stack-on <current-task>` when building on this branch. Leave work depending on unsettled decisions as named follow-ups in the design.
- **Write self-contained briefs:** what someone is trying to do, what gets in the way, acceptance bullets with exact numbers and failure cases, possible solutions marked as ideas, architecture in the linked design. Rewrite the description when scope changes; dated progress goes in comments.
- **Pass existing design files explicitly** (another checkout can't read paths here):
  ```bash
  lf checkout <issue> --json     # prepares worktree, launches nothing
  # copy design into the returned worktree's .lf/scratch/, then:
  lf work run <issue>
  ```
  Don't overwrite newer work there or pipe the full design into `work create`. Use `lf work auto on` or `lf -b work run` only when shipping was asked for (they take the proposed continuation at breakpoints and may merge).

Report what stays here (with its design path), any Tasks launched (with what each launch printed), and what is deferred.
